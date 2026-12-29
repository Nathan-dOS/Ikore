//! Pages: Markdown, Wiki and the notes of the Observatory, read as written for people. The
//! blocks of a page form a virtual list; a ```` ```mermaid ```` fence is painted by the app.

use crate::appearance::geometry::{Side, Surface};
use std::ops::Range;
use std::sync::Arc;

use gpui::{
    Animation, AnimationExt, AnyElement, Context, Div, FontStyle, FontWeight, HighlightStyle,
    InteractiveText, ListAlignment, ListState, PathBuilder, Pixels, Point, Rgba, SharedString,
    StrikethroughStyle, StyledText, TextAlign, TextRun, UnderlineStyle, canvas, div, fill, font,
    img, list, point, prelude::*, px, size,
};
use ikore_editor::highlight::{Language, highlight};
use ikore_editor::mermaid::{Diagram, Head, LINE_HEIGHT, ShapeKind};
use ikore_editor::rich::{Align, Block, ListItem, Rich};

use super::pick::Row;
use super::view::{star_ink, star_state};
use super::{FileKey, STAR_FLASHES, files};
use crate::app_model::AppModel;
use crate::coded_text::{CodedText, code_ground};
use crate::icons::Icon;
use crate::motion::{ease_out_cubic, reduced_motion};
use crate::theme;
use crate::widgets::{edged, icon, text_tooltip};

/// The measure of a page: wide enough for a table, narrow enough to read.
const MEASURE: f32 = 780.0;

/// The text of a page with its styles and links; links open what they name.
pub(crate) fn rich_text(
    id: SharedString,
    rich: &Rich,
    from: &FileKey,
    row: Option<&Row<'_>>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let spot = row.map(|row| (row.at, row.next()));
    let mut marks = row
        .zip(spot)
        .map(|(row, (at, piece))| row.marks.over(at, piece, rich.text.len()))
        .unwrap_or_default();
    // What was picked before the file was written again may end inside a letter of the new text.
    marks.retain(|(range, _)| {
        rich.text.is_char_boundary(range.start) && rich.text.is_char_boundary(range.end)
    });
    let mut points: Vec<usize> = vec![0, rich.text.len()];
    for (range, _) in &rich.styles {
        points.extend([range.start, range.end]);
    }
    for link in &rich.links {
        points.extend([link.range.start, link.range.end]);
    }
    points.retain(|&at| at <= rich.text.len() && rich.text.is_char_boundary(at));
    points.sort_unstable();
    points.dedup();
    let mut highlights: Vec<(Range<usize>, HighlightStyle)> = Vec::new();
    for pair in points.windows(2) {
        let (from_at, to) = (pair[0], pair[1]);
        let style = rich
            .styles
            .iter()
            .find(|(range, _)| range.start <= from_at && to <= range.end)
            .map(|(_, style)| *style);
        let link = rich
            .links
            .iter()
            .any(|link| link.range.start <= from_at && to <= link.range.end);
        if style.is_none() && !link {
            continue;
        }
        let style = style.unwrap_or_default();
        let mut highlight = HighlightStyle::default();
        if style.strong {
            highlight.font_weight = Some(theme::strong());
            highlight.color = Some(theme::text().into());
        }
        if style.emphasis {
            highlight.font_style = Some(FontStyle::Italic);
        }
        if style.code {
            highlight.background_color = Some(code_ground());
        }
        if style.strike {
            highlight.strikethrough = Some(StrikethroughStyle {
                thickness: px(1.0),
                color: None,
            });
        }
        if link {
            highlight.color = Some(theme::accent().into());
            highlight.underline = Some(UnderlineStyle {
                thickness: px(1.0),
                color: Some(theme::mix(theme::accent(), theme::surface(), 0.45).into()),
                wavy: false,
            });
        }
        highlights.push((from_at..to, highlight));
    }
    let text = if rich.text.is_empty() {
        " ".to_owned()
    } else {
        rich.text.clone()
    };
    let code: Vec<Range<usize>> = rich
        .styles
        .iter()
        .filter(|(_, style)| style.code)
        .map(|(range, _)| range.clone())
        .collect();
    let length = text.len();
    let styles = super::pick::dressed(highlights, &marks);
    let styled = StyledText::new(text);
    let layout = styled.layout().clone();
    let picking = |element: Div, cx: &mut Context<AppModel>| match spot {
        Some(spot) => {
            super::pick::pickable(element, layout, rich.text.clone(), spot, Vec::new(), cx)
        }
        None => element,
    };
    if rich.links.is_empty() {
        let words = CodedText::new(styled, length, styles, code, |text| text.into_any_element());
        return picking(div().child(words), cx).into_any_element();
    }
    let links = rich.links.clone();
    let ranges: Vec<Range<usize>> = links.iter().map(|link| link.range.clone()).collect();
    let from = from.clone();
    let model = cx.entity().downgrade();
    let selector = id.clone();
    let words = CodedText::new(styled, length, styles, code, move |text| {
        InteractiveText::new(id, text)
            .on_click(ranges, move |at, _, cx| {
                let Some(link) = links.get(at).cloned() else {
                    return;
                };
                let _ = model.update(cx, |model, cx| {
                    model.ws_follow(&from, &link.target, link.wiki, cx)
                });
            })
            .into_any_element()
    });
    picking(div(), cx)
        .debug_selector(move || selector.to_string())
        .child(words)
        .into_any_element()
}

/// What a page says about itself before its first line: a name and a value on each row, as they
/// are written.
fn properties(fields: &[(String, String)]) -> AnyElement {
    let value = |name: &str, value: &str| -> AnyElement {
        let listed = value
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
            .filter(|inner| !inner.starts_with('['));
        let chip = |words: String, ink: Rgba, ground: Rgba| {
            div()
                .h(px(19.0))
                .px(px(7.0))
                .flex()
                .items_center()
                .rounded_full()
                .bg(ground)
                .text_size(px(11.5))
                .text_color(theme::words(ink))
                .child(words)
        };
        match listed {
            Some(items) => div()
                .flex()
                .flex_wrap()
                .gap(px(4.0))
                .children(
                    items
                        .split(',')
                        .map(|item| item.trim().trim_matches(['"', '\'']).to_owned())
                        .filter(|item| !item.is_empty())
                        .map(|item| chip(item, theme::text_muted(), theme::surface_raised())),
                )
                .into_any_element(),
            None if name == "status" => {
                let (ink, ground) = match value.to_lowercase().as_str() {
                    "accepted" | "aceita" | "aceito" | "done" | "active" => {
                        (theme::success(), theme::success_soft())
                    }
                    "proposed" | "proposta" | "draft" => (theme::running(), theme::running_soft()),
                    "rejected" | "deprecated" | "superseded" => {
                        (theme::danger(), theme::danger_soft())
                    }
                    _ => (theme::text_muted(), theme::surface_raised()),
                };
                div()
                    .flex()
                    .child(chip(value.to_owned(), theme::pill_ink(ink), ground))
                    .into_any_element()
            }
            None => value.to_owned().into_any_element(),
        }
    };
    div()
        .debug_selector(|| "ws-properties".into())
        .mb(px(16.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(9.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .flex()
        .flex_col()
        .text_size(px(12.5))
        .line_height(px(19.0))
        .child(
            div()
                .pb(px(4.0))
                .flex()
                .items_center()
                .gap(px(6.0))
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(icon(Icon::Outline, px(13.0), theme::text_subtle()))
                .child("Properties"),
        )
        .children(fields.iter().map(|(name, written)| {
            div()
                .py(px(2.0))
                .flex()
                .gap(px(10.0))
                .child(
                    div()
                        .w(px(150.0))
                        .flex_shrink_0()
                        .truncate()
                        .font_family(theme::code_font())
                        .text_size(px(12.0))
                        .text_color(theme::text_muted())
                        .child(name.clone()),
                )
                .child(div().flex_1().min_w_0().child(value(name, written)))
        }))
        .into_any_element()
}

fn callout_tone(kind: &str) -> (Rgba, Icon, &'static str) {
    match kind {
        "note" => (theme::running(), Icon::BookOpen, "Note"),
        "info" => (theme::running(), Icon::Info, "Info"),
        "tip" => (theme::success(), Icon::Sparkles, "Tip"),
        "important" => (theme::purple(), Icon::Info, "Important"),
        "warning" => (theme::warning(), Icon::TriangleAlert, "Warning"),
        "caution" | "danger" => (theme::danger(), Icon::TriangleAlert, "Caution"),
        "footnote" => (theme::gray(), Icon::Link, "Footnote"),
        _ => (theme::gray(), Icon::Info, "Note"),
    }
}

/// What a block needs to draw.
pub(crate) struct Page<'a> {
    pub(crate) doc: &'a Arc<files::Doc>,
    pub(crate) model: &'a AppModel,
    /// Where the block is, for the words picked and looked for. A cell of a notebook has none.
    pub(crate) row: Option<Row<'a>>,
}

pub(crate) fn block(
    page: &Page<'_>,
    block: &Block,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let row = page.row.as_ref();
    let key = &page.doc.key;
    let id = |suffix: &str| SharedString::from(format!("ws-md:{path}:{suffix}"));
    match block {
        Block::FrontMatter(fields) if fields.is_empty() => div().into_any_element(),
        Block::FrontMatter(fields) => properties(fields),
        Block::Heading { level, text, .. } => {
            let (size_px, top, bottom) = match level {
                1 => (26.0, 4.0, 10.0),
                2 => (19.0, 18.0, 6.0),
                3 => (15.5, 12.0, 7.0),
                _ => (13.5, 8.0, 6.0),
            };
            div()
                .pt(px(top))
                .pb(px(bottom))
                .text_size(px(size_px))
                .line_height(px(size_px * 1.3))
                .font_weight(if *level == 1 {
                    FontWeight::BOLD
                } else {
                    theme::strong()
                })
                .text_color(if *level > 3 {
                    theme::text_muted()
                } else {
                    theme::text()
                })
                .when(*level == 2, |h| h.divider(Side::Bottom).mb(px(10.0)))
                .child(rich_text(id("h"), text, key, row, cx))
                .into_any_element()
        }
        Block::Paragraph { text, .. } => div()
            .pb(px(10.0))
            .text_size(px(14.0))
            .line_height(px(23.0))
            .child(rich_text(id("p"), text, key, row, cx))
            .into_any_element(),
        Block::Quote { blocks, .. } => div()
            .mb(px(10.0))
            .pl(px(12.0))
            .border_l_2()
            .border_color(theme::border_strong())
            .text_color(theme::text_muted())
            .flex()
            .flex_col()
            .children(
                blocks
                    .iter()
                    .enumerate()
                    .map(|(at, inner)| self::block(page, inner, &format!("{path}.{at}"), cx)),
            )
            .into_any_element(),
        Block::Callout {
            kind,
            title,
            blocks,
            ..
        } => {
            let (tone, glyph, name) = callout_tone(kind);
            div()
                .debug_selector({
                    let kind = kind.clone();
                    move || format!("ws-callout:{kind}")
                })
                .mb(px(14.0))
                .relative()
                .rounded(px(8.0))
                .card_corners()
                .bg(theme::mix(tone, theme::surface(), 0.08))
                .pl(px(15.0))
                .pr(px(14.0))
                .pt(px(9.0))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .top_0()
                        .bottom_0()
                        .w(px(3.0))
                        .rounded_l(px(8.0))
                        .bg(tone),
                )
                .child(
                    div()
                        .pb(px(4.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .text_size(px(12.5))
                        .font_weight(theme::strong())
                        .text_color(theme::words(tone))
                        .child(icon(glyph, px(13.0), tone))
                        .child(if title.is_empty() {
                            name.to_owned()
                        } else {
                            title.clone()
                        }),
                )
                .children(
                    blocks
                        .iter()
                        .enumerate()
                        .map(|(at, inner)| self::block(page, inner, &format!("{path}.{at}"), cx)),
                )
                .into_any_element()
        }
        Block::Code { language, code, .. } => code_block(id("code"), language, code, row, cx),
        Block::Diagram { source, line } => match page.doc.diagrams.get(line) {
            Some(diagram) => diagram_view(page.model, key, Arc::clone(diagram), *line, cx),
            None => code_block(id("code"), "mermaid", source, None, cx),
        },
        Block::List { start, items, .. } => div()
            // A list inside an item ends with it.
            .when(!path.contains('.'), |list| list.pb(px(8.0)))
            .flex()
            .flex_col()
            .gap(px(2.0))
            .children(items.iter().enumerate().map(|(at, item)| {
                list_item(
                    page,
                    item,
                    start.map(|s| s + at as u64),
                    &format!("{path}.{at}"),
                    cx,
                )
            }))
            .into_any_element(),
        Block::Table {
            align, head, rows, ..
        } => table(key, (align, head, rows), path, row, cx),
        Block::Image { alt, source, .. } => image(page, alt, source, cx),
        Block::Badges { items, .. } => badges(path, items),
        Block::Rule { .. } => div()
            .my(px(14.0))
            .h(px(1.0))
            .bg(theme::border())
            .into_any_element(),
    }
}

/// The box of a task: a click ticks it in the file, without opening the editor.
fn task_box(page: &Page<'_>, at: usize, done: bool, cx: &mut Context<AppModel>) -> AnyElement {
    let key = page.doc.key.clone();
    let why = super::view_bars::edit_block(page.model, &key, page.doc);
    let free = why.is_none();
    let words = why.unwrap_or_else(|| {
        if done {
            "Mark as not done"
        } else {
            "Mark as done"
        }
        .into()
    });
    div()
        .id(("ws-task", at))
        .debug_selector(move || format!("ws-task:{at}"))
        .group("ws-task")
        .h(px(23.0))
        .w(px(20.0))
        .flex()
        .items_center()
        .tooltip(text_tooltip(words))
        .when(free, |b| {
            b.cursor_pointer()
                .on_click(cx.listener(move |model, _, _, cx| {
                    cx.stop_propagation();
                    model.ws_tick_task(&key, at, cx);
                }))
        })
        .child(
            div()
                .size(px(14.0))
                .rounded(px(3.5))
                .border_1()
                .border_color(if done {
                    theme::success()
                } else {
                    theme::border_strong()
                })
                .when(done, |b| {
                    b.bg(theme::mix(theme::success(), theme::surface(), 0.2))
                })
                .when(free, |b| {
                    b.group_hover("ws-task", |b| b.border_color(theme::accent()))
                })
                .flex()
                .items_center()
                .justify_center()
                .when(done, |b| {
                    b.child(icon(Icon::Check, px(10.0), theme::success()))
                }),
        )
        .into_any_element()
}

fn list_item(
    page: &Page<'_>,
    item: &ListItem,
    number: Option<u64>,
    path: &str,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let marker = match (item.task, number) {
        (Some(done), _) => task_box(page, item.at, done, cx),
        (None, Some(number)) => div()
            .text_color(theme::text_subtle())
            .child(format!("{number}."))
            .into_any_element(),
        (None, None) => div()
            .mt(px(9.0))
            .ml(px(3.0))
            .size(px(5.0))
            .rounded_full()
            .bg(theme::text_subtle())
            .into_any_element(),
    };
    // Only the words of the item are done, not the tasks inside it.
    let ink = item.task.map(|done| {
        if done {
            theme::text_muted()
        } else {
            theme::text()
        }
    });
    div()
        .flex()
        .gap(px(6.0))
        .text_size(px(14.0))
        .line_height(px(23.0))
        .child(div().w(px(20.0)).flex_shrink_0().child(marker))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .when_some(ink, Styled::text_color)
                .children(item.blocks.iter().enumerate().map(|(at, inner)| {
                    match inner {
                        // The words of a tight item sit on the line of its marker.
                        Block::Paragraph { text, .. } => rich_text(
                            SharedString::from(format!("ws-md:{path}.{at}")),
                            text,
                            &page.doc.key,
                            page.row.as_ref(),
                            cx,
                        ),
                        other => block(page, other, &format!("{path}.{at}"), cx),
                    }
                })),
        )
        .into_any_element()
}

type Cells<'a> = (&'a [Align], &'a [Rich], &'a [Vec<Rich>]);

fn table(
    key: &FileKey,
    (align, head, rows): Cells<'_>,
    path: &str,
    page_row: Option<&Row<'_>>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let columns = head.len().max(1);
    let widths: Vec<f32> = (0..columns)
        .map(|column| {
            std::iter::once(head.get(column))
                .chain(rows.iter().map(|row| row.get(column)))
                .flatten()
                .map(|cell| cell.text.chars().count())
                .max()
                .unwrap_or(4)
                .clamp(4, 48) as f32
        })
        .collect();
    let total: f32 = widths.iter().sum();
    let mut lines = Vec::new();
    for (row_at, row) in std::iter::once(head)
        .chain(rows.iter().map(Vec::as_slice))
        .enumerate()
    {
        let cells = row.iter().enumerate().map(|(column, cell)| {
            let align = align.get(column).copied().unwrap_or(Align::Left);
            div()
                .w(gpui::relative(
                    widths.get(column).copied().unwrap_or(4.0) / total,
                ))
                .min_w_0()
                .px(px(10.0))
                .py(px(5.0))
                .when(align == Align::Right, |c| c.text_right())
                .when(align == Align::Center, |c| c.text_center())
                .child(rich_text(
                    SharedString::from(format!("ws-md:{path}:{row_at}:{column}")),
                    cell,
                    key,
                    page_row,
                    cx,
                ))
        });
        lines.push(
            div()
                .flex()
                .divider(Side::Bottom)
                .when(row_at == 0, |r| {
                    r.bg(theme::surface_raised()).font_weight(theme::strong())
                })
                .children(cells),
        );
    }
    div()
        .mb(px(12.0))
        .divider(Side::Top)
        .text_size(px(13.0))
        .line_height(px(20.0))
        .flex()
        .flex_col()
        .children(lines)
        .into_any_element()
}

/// What a page needs of its own words (colors of code, blocks of a cell), made once: a page is
/// drawn every frame it moves.
pub(crate) fn kept<T: 'static>(words: (&str, &str), make: impl FnOnce() -> T) -> std::rc::Rc<T> {
    use std::any::Any;
    use std::cell::RefCell;
    use std::collections::HashMap;
    use std::hash::BuildHasher;
    thread_local! {
        static KEPT: RefCell<HashMap<u64, std::rc::Rc<dyn Any>>> = RefCell::default();
    }
    const MOST: usize = 400;
    let stamp =
        std::hash::BuildHasherDefault::<std::collections::hash_map::DefaultHasher>::default()
            .hash_one(words);
    let found = KEPT.with_borrow(|kept| kept.get(&stamp).cloned());
    if let Some(found) = found.and_then(|value| value.downcast::<T>().ok()) {
        return found;
    }
    let value = std::rc::Rc::new(make());
    KEPT.with_borrow_mut(|kept| {
        if kept.len() >= MOST {
            kept.clear();
        }
        kept.insert(stamp, std::rc::Rc::clone(&value) as std::rc::Rc<dyn Any>);
    });
    value
}

pub(crate) fn code_block(
    id: SharedString,
    language: &str,
    code: &str,
    row: Option<&Row<'_>>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    code_box(id, language, language, code, row, cx)
}

/// Code in a box, with the words over it apart from the language it is coloured in: a notebook is
/// all of one language, which none of its cells repeats.
pub(crate) fn code_box(
    id: SharedString,
    language: &str,
    label: &str,
    code: &str,
    row: Option<&Row<'_>>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let lang = Language::of(language);
    let colors = kept((language, code), || {
        highlight(lang, code.trim_end_matches('\n'))
    });
    let lines: Vec<AnyElement> = code
        .trim_end_matches('\n')
        .split('\n')
        .enumerate()
        .map(|(at, line)| {
            let spot = row.map(|row| (row.at, row.next()));
            let marks = row
                .zip(spot)
                .map(|(row, (at, piece))| row.marks.over(at, piece, line.len()))
                .unwrap_or_default();
            let (styled, tabs) = super::read_code::marked(
                line,
                colors.get(at).map_or(&[][..], Vec::as_slice),
                &marks,
            );
            let layout = styled.layout().clone();
            let element = div()
                .h(px(19.0))
                .min_w_full()
                .flex()
                .items_center()
                .whitespace_nowrap()
                .child(styled);
            match spot {
                Some(spot) => {
                    super::pick::pickable(element, layout, line.to_owned(), spot, tabs, cx)
                }
                None => element,
            }
            .into_any_element()
        })
        .collect();
    let copied = code.trim_end_matches('\n').to_owned();
    let selector = id.clone();
    div()
        .group("ws-code-block")
        .debug_selector(move || selector.to_string())
        .relative()
        .mb(px(12.0))
        .child(
            div()
                .id(id.clone())
                .rounded(px(9.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface())
                .px(px(14.0))
                .py(px(10.0))
                .font_family(theme::code_font())
                .text_size(px(12.0))
                .text_color(theme::text())
                .overflow_x_scroll()
                .when(!label.is_empty(), |block| {
                    block.child(
                        div()
                            .text_size(px(10.5))
                            .text_color(theme::text_subtle())
                            .pb(px(4.0))
                            .child(label.to_owned()),
                    )
                })
                .children(lines),
        )
        .child(
            div()
                .absolute()
                .top(px(5.0))
                .right(px(5.0))
                .rounded(px(6.0))
                .control_corners()
                .bg(theme::surface())
                // Not over a drag of what is under it; it does not cover it either, which would
                // end the hover that shows it.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .invisible()
                .group_hover("ws-code-block", |button| button.visible())
                .child(
                    super::view_bars::action(format!("{id}:copy"), Some(Icon::Copy), "Copy", false)
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(copied.clone()));
                            model.set_status_message("Copied");
                            cx.notify();
                        })),
                ),
        )
        .into_any_element()
}

/// Pictures from the web, shown by their words: the app fetches nothing to read a file.
fn badges(path: &str, items: &[(String, String)]) -> AnyElement {
    div()
        .pb(px(10.0))
        .flex()
        .flex_wrap()
        .gap(px(6.0))
        .children(items.iter().enumerate().map(|(at, (alt, source))| {
            let words = if alt.is_empty() {
                "Web image".to_owned()
            } else {
                alt.clone()
            };
            let address = source.clone();
            div()
                .id(SharedString::from(format!("ws-badge:{path}:{at}")))
                .debug_selector(move || format!("ws-badge:{at}"))
                .flex()
                .items_center()
                .gap(px(5.0))
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .border_1()
                .border_color(theme::border())
                .frame()
                .text_size(px(11.5))
                .text_color(theme::text_muted())
                .child(icon(Icon::Cloud, px(11.0), theme::text_subtle()))
                .child(words)
                .tooltip(text_tooltip(format!("Web image, not loaded: {address}")))
        }))
        .into_any_element()
}

/// A picture of a page, read from the project through the same backend as the files.
fn image(page: &Page<'_>, alt: &str, source: &str, cx: &mut Context<AppModel>) -> AnyElement {
    let key = &page.doc.key;
    let found = page.model.ws_resolve(key, source, false);
    let picture = found.as_ref().and_then(|target| {
        page.model
            .workspace_v4
            .docs
            .get(target)
            .and_then(|doc| doc.image.clone().map(|image| (image, doc.pixels)))
    });
    // A file that reads but does not draw (an SVG that names other files) says so.
    let undrawn = found
        .as_ref()
        .is_some_and(|target| page.model.workspace_v4.docs.contains_key(target))
        && picture.is_none();
    if undrawn {
        return div()
            .mb(px(12.0))
            .text_size(px(12.0))
            .text_color(theme::text_subtle())
            .child(format!("Image not shown: {source}"))
            .into_any_element();
    }
    match (picture, found) {
        (Some((picture, pixels)), Some(target)) => {
            let (w, h) = pixels.unwrap_or((640, 360));
            page.model.workspace_v4.pictures.saw(&picture, (w, h));
            let column = page.model.workspace_v4.page_width.get();
            let room = if column > 0.0 {
                (column - 66.0).max(80.0)
            } else {
                MEASURE
            };
            let width = (w as f32).min(MEASURE).min(room);
            let height = width * h as f32 / (w as f32).max(1.0);
            let stage = super::lens::Stage::Picture(key.clone(), target.clone());
            div()
                .id(SharedString::from(format!("ws-md-image:{}", target.path)))
                .debug_selector(move || format!("ws-md-image:{}", target.path.clone()))
                .group("ws-md-image")
                .relative()
                .mb(px(12.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .overflow_hidden()
                // The picture keeps its shape and shrinks with the column.
                .w(px(width))
                .h(px(height))
                .cursor_pointer()
                .on_click(cx.listener(move |model, _, _, cx| {
                    model.ws_stage(Some(stage.clone()), cx);
                }))
                // The frame does not cut the corners of a picture: it has its own.
                .child(
                    img(picture)
                        .w(px(width - 2.0))
                        .h(px(height - 2.0))
                        .rounded(px(7.0)),
                )
                .child(
                    super::lens::large_hint()
                        .invisible()
                        .group_hover("ws-md-image", |hint| hint.visible()),
                )
                .into_any_element()
        }
        (None, Some(target)) => {
            let model = cx.entity();
            cx.defer(move |cx| {
                model.update(cx, |model, cx| model.ws_prefetch(target, cx));
            });
            div()
                .mb(px(12.0))
                .h(px(120.0))
                .rounded(px(8.0))
                .card_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .flex()
                .items_center()
                .justify_center()
                .text_size(px(12.0))
                .text_color(theme::text_subtle())
                .child(if alt.is_empty() {
                    "Loading the image…".to_owned()
                } else {
                    alt.to_owned()
                })
                .into_any_element()
        }
        _ => div()
            .mb(px(12.0))
            .text_size(px(12.0))
            .text_color(theme::text_subtle())
            .child(format!("Image not in the project: {source}"))
            .into_any_element(),
    }
}

// ------------------------------------------------------------------ Mermaid

struct Placed {
    origin: Point<Pixels>,
    scale: f32,
}

impl Placed {
    fn at(&self, x: f32, y: f32) -> Point<Pixels> {
        point(
            self.origin.x + px(x * self.scale),
            self.origin.y + px(y * self.scale),
        )
    }
}

fn polyline(
    window: &mut gpui::Window,
    points: &[Point<Pixels>],
    ink: Rgba,
    width: f32,
    dashed: bool,
) {
    let mut path = PathBuilder::stroke(px(width));
    if dashed {
        path = path.dash_array(&[px(5.0), px(4.0)]);
    }
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    path.move_to(*first);
    for next in rest {
        path.line_to(*next);
    }
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn polygon(window: &mut gpui::Window, points: &[Point<Pixels>], ink: Rgba) {
    let mut path = PathBuilder::fill();
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    path.move_to(*first);
    for next in rest {
        path.line_to(*next);
    }
    path.close();
    if let Ok(path) = path.build() {
        window.paint_path(path, ink);
    }
}

fn cubic(p: &[(f32, f32); 4], t: f32) -> (f32, f32) {
    let u = 1.0 - t;
    let mix = |a: f32, b: f32, c: f32, d: f32| {
        u * u * u * a + 3.0 * u * u * t * b + 3.0 * u * t * t * c + t * t * t * d
    };
    (
        mix(p[0].0, p[1].0, p[2].0, p[3].0),
        mix(p[0].1, p[1].1, p[2].1, p[3].1),
    )
}

#[allow(clippy::too_many_arguments)]
fn words(
    window: &mut gpui::Window,
    cx: &mut gpui::App,
    text: &str,
    center: Point<Pixels>,
    scale: f32,
    ink: Rgba,
    backed: Option<Rgba>,
) {
    if text.is_empty() {
        return;
    }
    let size_px = px(12.0 * scale);
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        size_px,
        &[TextRun {
            len: text.len(),
            font: font(theme::ui_font()),
            color: ink.into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        }],
        None,
    );
    let width = shaped.width;
    let height = px(LINE_HEIGHT * scale);
    let origin = point(center.x - width / 2.0, center.y - height / 2.0);
    if let Some(ground) = backed {
        window.paint_quad(
            fill(
                gpui::Bounds::new(
                    point(origin.x - px(3.0), origin.y),
                    size(width + px(6.0), height),
                ),
                ground,
            )
            .corner_radii(px(3.0)),
        );
    }
    let _ = shaped.paint(origin, height, window, cx);
    let _ = TextAlign::Center;
}

/// Paints a diagram at an origin and a scale.
pub(crate) fn diagram_painter(diagram: Arc<Diagram>) -> super::lens::Painter {
    std::rc::Rc::new(
        move |origin: Point<Pixels>, scale: f32, window: &mut gpui::Window, cx: &mut gpui::App| {
            let place = Placed { origin, scale };
            let ground = theme::surface();
            let edge = theme::border_strong();
            let ink = theme::text();
            let soft = theme::text_muted();
            for frame in &diagram.frames {
                let a = place.at(frame.x, frame.y);
                let b = place.at(frame.x + frame.w, frame.y + frame.h);
                polyline(
                    window,
                    &[a, point(b.x, a.y), b, point(a.x, b.y), a],
                    edge,
                    1.0,
                    true,
                );
                let label_at = place.at(
                    frame.x + 8.0 + frame.label.len() as f32 * 3.4,
                    frame.y + 10.0,
                );
                words(
                    window,
                    cx,
                    &frame.label,
                    label_at,
                    scale,
                    soft,
                    Some(ground),
                );
                for (y, label) in &frame.splits {
                    let left = place.at(frame.x, *y);
                    let right = place.at(frame.x + frame.w, *y);
                    polyline(window, &[left, right], edge, 1.0, true);
                    let at = place.at(frame.x + 8.0 + label.len() as f32 * 3.4, *y + 10.0);
                    words(window, cx, label, at, scale, soft, None);
                }
            }
            for edge_line in &diagram.edges {
                let points: Vec<Point<Pixels>> = (0..=20)
                    .map(|step| {
                        let (x, y) = cubic(&edge_line.points, step as f32 / 20.0);
                        place.at(x, y)
                    })
                    .collect();
                let width = if edge_line.thick { 2.4 } else { 1.3 } * scale.max(0.7);
                polyline(
                    window,
                    &points,
                    theme::text_subtle(),
                    width,
                    edge_line.dashed,
                );
                let [_, _, control, end] = edge_line.points;
                let (ex, ey) = end;
                let mut dx = ex - control.0;
                let mut dy = ey - control.1;
                if dx.abs() + dy.abs() < 0.1 {
                    dx = ex - edge_line.points[0].0;
                    dy = ey - edge_line.points[0].1;
                }
                let length = (dx * dx + dy * dy).sqrt().max(0.001);
                let (dx, dy) = (dx / length, dy / length);
                let tip = place.at(ex, ey);
                let back = |along: f32, side: f32| {
                    place.at(ex - dx * along - dy * side, ey - dy * along + dx * side)
                };
                match edge_line.head {
                    Head::Arrow => polygon(
                        window,
                        &[tip, back(8.0, 4.2), back(8.0, -4.2)],
                        theme::text_muted(),
                    ),
                    Head::Open => polyline(
                        window,
                        &[back(8.0, 4.5), tip, back(8.0, -4.5)],
                        theme::text_muted(),
                        1.3,
                        false,
                    ),
                    Head::Cross => {
                        polyline(
                            window,
                            &[back(9.0, 4.5), back(1.0, -4.5)],
                            theme::danger(),
                            1.5,
                            false,
                        );
                        polyline(
                            window,
                            &[back(9.0, -4.5), back(1.0, 4.5)],
                            theme::danger(),
                            1.5,
                            false,
                        );
                    }
                    Head::None => {}
                }
                if let Some((label, x, y)) = &edge_line.label {
                    words(
                        window,
                        cx,
                        label,
                        place.at(*x, *y),
                        scale,
                        soft,
                        Some(theme::surface()),
                    );
                }
            }
            for shape in &diagram.shapes {
                let a = place.at(shape.x, shape.y);
                let b = place.at(shape.x + shape.w, shape.y + shape.h);
                let middle = point((a.x + b.x) / 2.0, (a.y + b.y) / 2.0);
                let bounds = gpui::Bounds::new(a, size(b.x - a.x, b.y - a.y));
                let fill_ink = match shape.kind {
                    ShapeKind::Note => theme::mix(theme::warning(), theme::surface(), 0.12),
                    _ => theme::surface_raised(),
                };
                let line_ink = match shape.kind {
                    ShapeKind::Note => theme::mix(theme::warning(), theme::surface(), 0.4),
                    _ => edge,
                };
                match shape.kind {
                    ShapeKind::Diamond => {
                        let corners = [
                            point(middle.x, a.y),
                            point(b.x, middle.y),
                            point(middle.x, b.y),
                            point(a.x, middle.y),
                        ];
                        polygon(window, &corners, fill_ink);
                        let mut closed = corners.to_vec();
                        closed.push(corners[0]);
                        polyline(window, &closed, line_ink, 1.2, false);
                    }
                    ShapeKind::Point => {
                        window.paint_quad(
                            fill(bounds, theme::text_muted()).corner_radii(bounds.size.width / 2.0),
                        );
                    }
                    _ => {
                        let radius = match shape.kind {
                            ShapeKind::Circle | ShapeKind::Stadium => bounds.size.height / 2.0,
                            ShapeKind::Round => px(9.0 * scale),
                            ShapeKind::Cylinder => px(10.0 * scale),
                            _ => px(5.0 * scale),
                        };
                        window.paint_quad(gpui::quad(
                            bounds,
                            radius,
                            fill_ink,
                            px(1.2),
                            line_ink,
                            gpui::BorderStyle::Solid,
                        ));
                        if shape.kind == ShapeKind::Cylinder {
                            let y = a.y + px(8.0 * scale);
                            polyline(
                                window,
                                &[point(a.x, y), point(b.x, y)],
                                line_ink,
                                1.0,
                                false,
                            );
                        }
                        if shape.kind == ShapeKind::Subroutine {
                            for x in [a.x + px(6.0 * scale), b.x - px(6.0 * scale)] {
                                polyline(
                                    window,
                                    &[point(x, a.y), point(x, b.y)],
                                    line_ink,
                                    1.0,
                                    false,
                                );
                            }
                        }
                    }
                }
                let total = shape.lines.len() as f32 * LINE_HEIGHT * scale;
                for (at, label) in shape.lines.iter().enumerate() {
                    let y =
                        middle.y - px(total / 2.0) + px((at as f32 + 0.5) * LINE_HEIGHT * scale);
                    words(window, cx, label, point(middle.x, y), scale, ink, None);
                }
            }
        },
    )
}

/// A diagram as large as it is, shrunk to the measure of the page when wider. It is looked at
/// closely where it is, or opened large.
fn diagram_view(
    model: &AppModel,
    key: &FileKey,
    diagram: Arc<Diagram>,
    line: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let content = (diagram.width, diagram.height);
    let scale = (MEASURE / content.0.max(1.0)).min(1.0);
    let id = SharedString::from(format!("ws-diagram-lens:{}:{line}", key.id()));
    let look = super::lens::Look::Painted(diagram_painter(diagram));
    let stage = super::lens::Stage::Diagram(key.clone(), line);
    let open = stage.clone();
    let frame = div()
        .id(SharedString::from(format!("ws-diagram:{line}")))
        .debug_selector(move || format!("ws-diagram:{line}"))
        .p(px(8.0))
        .h(px(content.1 * scale + 18.0))
        .rounded(px(8.0))
        .card_corners()
        .border_1()
        .border_color(theme::border())
        .frame()
        .bg(theme::surface())
        .on_click(cx.listener(move |model, event: &gpui::ClickEvent, _, cx| {
            if event.click_count() > 1 {
                model.ws_stage(Some(open.clone()), cx);
            }
        }))
        .child(super::lens::lens(model, &id, content, &look, false, cx));
    div()
        .group("ws-diagram")
        .relative()
        .mb(px(14.0))
        // The bar sits on the edge of the frame, and its room is part of what shows it.
        .mt(px(-13.0))
        .pt(px(13.0))
        .child(frame)
        .child(
            div()
                .absolute()
                .top_0()
                .right(px(8.0))
                .flex()
                .items_center()
                .rounded(px(7.0))
                .control_corners()
                .border_1()
                .border_color(theme::border())
                .frame()
                .bg(theme::surface())
                // Not over a drag of what is under it; it does not cover it either, which would
                // end the hover that shows it.
                .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .invisible()
                .group_hover("ws-diagram", |bar| bar.visible())
                .child(super::lens::controls(model, &id, content, cx))
                .child(super::lens::enlarge(&id, stage, cx)),
        )
        .into_any_element()
}

// ------------------------------------------------------------------ pages

/// Measures the reading column, so the pictures of a page fit it.
pub(crate) fn measure_column(model: &AppModel) -> impl IntoElement {
    let width = std::rc::Rc::clone(&model.workspace_v4.page_width);
    canvas(
        move |bounds, window, _| {
            let measured = f32::from(bounds.size.width);
            if (width.get() - measured).abs() > 0.5 {
                width.set(measured);
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_full()
}

/// The virtual list of a page's blocks.
fn page_list(model: &mut AppModel, doc: &Arc<files::Doc>, count: usize) -> ListState {
    match &model.workspace_v4.page_list {
        Some((key, items, state)) if *key == doc.key && *items == count => state.clone(),
        _ => {
            let state = ListState::new(count, ListAlignment::Top, px(600.0));
            model.workspace_v4.page_list = Some((doc.key.clone(), count, state.clone()));
            state
        }
    }
}

fn column(child: AnyElement) -> Div {
    div()
        .w_full()
        .flex()
        .justify_center()
        .px(px(32.0))
        .child(div().w_full().max_w(px(MEASURE)).child(child))
}

/// A block with a pencil beside it, as the pointer comes, that opens the editor on its line.
fn editing_by(
    element: AnyElement,
    doc: &Arc<files::Doc>,
    at: usize,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let line = doc.blocks[at].line();
    if line == 0 {
        return element;
    }
    div()
        .group("ws-block")
        .relative()
        .debug_selector(move || format!("ws-block:{at}"))
        // The room of the pencil is part of the block, or it would go as the pointer comes.
        .ml(px(-28.0))
        .pl(px(28.0))
        .child(element)
        .child(
            div()
                .absolute()
                .left(px(2.0))
                .top(px(1.0))
                .invisible()
                .group_hover("ws-block", |pencil| pencil.visible())
                .child(
                    div()
                        .id(("ws-edit-here", at))
                        .debug_selector(move || format!("ws-edit-here:{at}"))
                        .size(px(20.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.0))
                        .row_corners()
                        .cursor_pointer()
                        .hover(|b| b.bg(theme::surface_hover()))
                        .tooltip(text_tooltip("Edit here"))
                        .on_click(cx.listener(move |model, _, window, cx| {
                            model.ws_edit_at(line - 1, window, cx);
                        }))
                        .child(icon(Icon::Pencil, px(11.0), theme::text_subtle())),
                ),
        )
        .into_any_element()
}

pub(crate) fn page(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let count = doc.blocks.len();
    let state = page_list(model, doc, count);
    let drawn = Arc::clone(doc);
    let marks = model.ws_marks(&doc.key);
    div()
        .id("ws-page")
        .debug_selector(|| "ws-page".into())
        .relative()
        .flex_1()
        .min_h_0()
        .text_color(theme::text())
        .child(measure_column(model))
        .child(
            list(
                state,
                cx.processor(move |model, at: usize, _, cx| {
                    let page = Page {
                        doc: &drawn,
                        model,
                        row: Some(Row {
                            marks: &marks,
                            at,
                            piece: Default::default(),
                        }),
                    };
                    let element = block(&page, &drawn.blocks[at], &at.to_string(), cx);
                    column(editing_by(element, &drawn, at, cx))
                        .when(at == 0, |c| c.pt(px(20.0)))
                        .when(at + 1 == drawn.blocks.len(), |c| c.pb(px(48.0)))
                        .into_any_element()
                }),
            )
            .size_full(),
        )
        .into_any_element()
}

/// A short id of a Star, as the Observatory shows it.
fn short_id(id: &str) -> String {
    // By characters: a note may write anything as an id.
    let id: Vec<char> = id.trim_start_matches("star_").chars().collect();
    if id.len() > 8 {
        let ends = |part: &[char]| part.iter().collect::<String>();
        format!("{}…{}", ends(&id[..4]), ends(&id[id.len() - 4..]))
    } else {
        id.into_iter().collect()
    }
}

fn star_card(
    model: &AppModel,
    doc: &Arc<files::Doc>,
    star: &files::NoteStar,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let state = &model.workspace_v4;
    let note = state.notes.get(&doc.key.path);
    let surveyed = note.and_then(|note| note.stars.get(&star.id));
    let (words_state, tone) = star_state(surveyed);
    let ink = star_ink(surveyed);
    let asks = matches!(words_state, "set aside" | "stale");
    let by_hand = note.is_some_and(|note| note.by_hand.contains(&star.id));
    let id = star.id.clone();
    let selected = state.selected_star.as_deref() == Some(star.id.as_str());
    let pick = id.clone();
    let flashing = state
        .flashed_star
        .as_ref()
        .is_some_and(|(flashed, at)| flashed == &star.id && at.elapsed() < STAR_FLASHES)
        && !reduced_motion();
    let mut card = div()
        .relative()
        .pl(px(13.0))
        .pr(px(14.0))
        .py(px(10.0))
        // What asks for something has its colour in the ground too.
        .bg(if asks || selected {
            theme::mix(ink, theme::surface(), 0.05)
        } else {
            theme::surface()
        })
        .when(flashing, |card| {
            card.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(8.0))
                    .card_corners()
                    .bg(theme::success())
                    .with_animation(
                        SharedString::from(format!("ws-star-flash:{}", star.id)),
                        Animation::new(STAR_FLASHES).with_easing(ease_out_cubic),
                        |glow, part| glow.opacity(0.28 * (1.0 - part)),
                    ),
            )
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.0))
                .child(icon(Icon::Star, px(13.0), ink))
                .child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(12.0))
                        .font_weight(theme::strong())
                        .text_color(theme::words(ink))
                        .child(star.kind.clone()),
                )
                .child(
                    div()
                        .h(px(19.0))
                        .px(px(7.0))
                        .flex()
                        .items_center()
                        .rounded_full()
                        .bg(theme::pill_ground(
                            tone,
                            theme::mix(tone, theme::surface(), 0.16),
                        ))
                        .text_size(px(11.5))
                        .text_color(theme::pill_ink(tone))
                        .child(words_state),
                )
                .when(by_hand, |row| {
                    row.child(
                        div()
                            .text_size(px(11.0))
                            .text_color(theme::text_subtle())
                            .child("by you"),
                    )
                })
                .child(div().flex_1())
                .child(
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(10.5))
                        .text_color(theme::text_subtle())
                        .child(short_id(&star.id)),
                ),
        )
        .child(
            div()
                .pt(px(5.0))
                .pb(px(7.0))
                .text_size(px(14.5))
                .line_height(px(22.0))
                .child(CodedText::quoted(&star.text)),
        );
    let chips = star.coordinates.iter().enumerate().map(|(at, coordinate)| {
        let (path, symbol) = files::split_coordinate(coordinate);
        let name = path.rsplit('/').next().unwrap_or(path).to_owned();
        let target = coordinate.clone();
        let chip = div()
            .id(SharedString::from(format!(
                "ws-coordinate:{}:{at}",
                star.id
            )))
            .debug_selector({
                let id = star.id.clone();
                move || format!("ws-coordinate:{id}:{at}")
            })
            .flex_shrink_0()
            .h(px(24.0))
            .flex()
            .items_center()
            .gap(px(5.0))
            .px(px(9.0))
            .rounded(px(7.0))
            .card_corners()
            .border_1()
            .border_color(theme::border_strong())
            .control_edge(Some(theme::accent()))
            .bg(theme::surface_raised())
            .font_family(theme::code_font())
            .text_size(px(12.0))
            .cursor_pointer()
            .hover(|c| c.border_color(theme::accent()))
            .on_click(cx.listener(move |model, _, _, cx| {
                cx.stop_propagation();
                model.ws_coordinate(&target, cx);
            }))
            .child(icon(Icon::CodeFile, px(11.0), theme::text_muted()))
            .child(
                div()
                    .font_weight(theme::strong())
                    .text_color(theme::text())
                    .child(name),
            )
            .children(symbol.map(|symbol| {
                div()
                    .text_color(theme::text_muted())
                    .child(format!("› {symbol}"))
            }));
        // The literal it must hold sits beside the chip, in the code's own words.
        div()
            .flex()
            .items_center()
            .gap(px(8.0))
            .min_w_0()
            .child(chip)
            .children(files::literal_of(coordinate).map(|literal| {
                div()
                    .min_w_0()
                    .max_w(px(360.0))
                    .truncate()
                    .font_family(theme::code_font())
                    .text_size(px(11.5))
                    .text_color(theme::text_muted())
                    .child(literal.to_owned())
            }))
    });
    let lines = star.lines.iter().enumerate().map(|(at, (kind, target))| {
        let name = target.clone();
        div()
            .id(SharedString::from(format!("ws-line-to:{}:{at}", star.id)))
            .h(px(24.0))
            .px(px(9.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .rounded_full()
            .border_1()
            .border_color(theme::border_strong())
            .control_edge(None)
            .text_size(px(12.0))
            .cursor_pointer()
            .hover(|c| c.bg(theme::surface_hover()))
            .on_click(cx.listener(move |model, _, _, cx| {
                cx.stop_propagation();
                model.ws_note_named(&name, cx);
            }))
            .child(
                div()
                    .font_family(theme::code_font())
                    .text_size(px(11.5))
                    .text_color(theme::words(theme::purple()))
                    .child(kind.clone()),
            )
            .child(icon(Icon::ArrowRight, px(11.0), theme::text_subtle()))
            .child(div().text_color(theme::accent()).child(target.clone()))
    });
    card = card.child(div().flex().flex_wrap().gap(px(6.0)).children(chips));
    if !star.lines.is_empty() {
        card = card.child(
            div()
                .pt(px(7.0))
                .flex()
                .flex_wrap()
                .gap(px(6.0))
                .children(lines),
        );
    }
    if matches!(words_state, "set aside" | "stale" | "planned") {
        let coordinate = star.coordinates.first().cloned();
        let repairing = words_state != "planned";
        card = card.child(
            div()
                .pt(px(8.0))
                .ml(px(-8.0))
                .flex()
                .gap(px(2.0))
                .when_some(coordinate, |row, coordinate| {
                    row.child(
                        super::view_bars::action(
                            SharedString::from(format!("ws-star-code:{}", star.id)),
                            Some(Icon::CodeFile),
                            if repairing {
                                "Open the code"
                            } else {
                                "Point at the code"
                            },
                            false,
                        )
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.ws_coordinate(&coordinate, cx);
                        })),
                    )
                })
                .when(repairing, |row| {
                    row.child(
                        super::view_bars::action(
                            SharedString::from(format!("ws-star-repair:{}", star.id)),
                            Some(Icon::RotateCw),
                            "Run star-repair",
                            false,
                        )
                        .on_click(cx.listener(move |model, _, _, cx| {
                            cx.stop_propagation();
                            model.ws_to_observatory(cx);
                        })),
                    )
                }),
        );
    }
    edged(ink, card)
        .id(SharedString::from(format!("ws-star:{id}")))
        .debug_selector(move || format!("ws-star:{id}"))
        .mb(px(12.0))
        .when(selected, |card| {
            card.child(crate::widgets::ring(
                theme::mix(ink, theme::bg(), 0.55),
                1.5,
                0.0,
                9.0,
            ))
        })
        .cursor_pointer()
        .on_click(cx.listener(move |model, _, _, cx| {
            model.ws_select_star(pick.clone(), cx);
        }))
        .into_any_element()
}

/// The name of a part of a note: a quiet word over what it holds, since its Stars are what is
/// read. What people wrote says so.
fn note_part(name: &str, words: AnyElement) -> AnyElement {
    div()
        .pt(px(16.0))
        .pb(px(9.0))
        .flex()
        .items_center()
        .gap(px(10.0))
        .text_size(px(13.0))
        .font_weight(theme::strong())
        .text_color(theme::text_muted())
        .child(words)
        .when(by_people(name), |part| {
            part.child(
                div()
                    .text_size(px(11.5))
                    .font_weight(FontWeight::NORMAL)
                    .text_color(theme::text_subtle())
                    .child("written by people"),
            )
        })
        .into_any_element()
}

fn by_people(part: &str) -> bool {
    part.trim().eq_ignore_ascii_case("human notes")
}

/// Whether a block of a note is under the part people write.
fn is_human(blocks: &[Block], at: usize) -> bool {
    blocks[..at]
        .iter()
        .rev()
        .find_map(|block| match block {
            Block::Heading { text, .. } => Some(by_people(&text.text)),
            _ => None,
        })
        .unwrap_or(false)
}

/// The header of a note: what it is, where it belongs, and the way to the Sky.
fn note_head(model: &AppModel, doc: &Arc<files::Doc>, cx: &mut Context<AppModel>) -> AnyElement {
    let fields = doc.blocks.iter().find_map(|block| match block {
        Block::FrontMatter(fields) => Some(fields.clone()),
        _ => None,
    });
    let field = |name: &str| {
        fields
            .as_ref()
            .and_then(|fields| fields.iter().find(|(key, _)| key == name))
            .map(|(_, value)| value.clone())
    };
    let note = model.workspace_v4.notes.get(&doc.key.path);
    let mut states: Vec<(&'static str, usize, Rgba)> = Vec::new();
    for star in &doc.stars {
        let (words, tone) = star_state(note.and_then(|note| note.stars.get(&star.id)));
        match states.iter_mut().find(|(known, ..)| *known == words) {
            Some(entry) => entry.1 += 1,
            None => states.push((words, 1, tone)),
        }
    }
    div()
        .pb(px(14.0))
        .divider(Side::Bottom)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .flex()
                .items_center()
                .children(field("type").map(|kind| {
                    div()
                        .h(px(22.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .px(px(9.0))
                        .rounded_full()
                        .bg(theme::accent_soft())
                        .text_size(px(12.0))
                        .font_weight(theme::strong())
                        .text_color(theme::accent())
                        .child(icon(Icon::Vault, px(13.0), theme::accent()))
                        .child(kind)
                }))
                .child(div().flex_1())
                .child(
                    super::view_bars::action(
                        "ws-note-observatory",
                        Some(Icon::Vault),
                        "See in Observatory",
                        false,
                    )
                    .on_click(cx.listener(|model, _, _, cx| model.ws_to_observatory(cx))),
                ),
        )
        .child(
            div()
                .text_size(px(26.0))
                .line_height(px(33.0))
                .font_weight(FontWeight::BOLD)
                .child(field("title").unwrap_or_else(|| doc.key.name().to_owned())),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_x(px(10.0))
                .gap_y(px(6.0))
                .children(field("region").map(|region| {
                    div()
                        .h(px(22.0))
                        .px(px(8.0))
                        .flex()
                        .items_center()
                        .gap(px(5.0))
                        .rounded(px(6.0))
                        .control_corners()
                        .border_1()
                        .border_color(theme::border_strong())
                        .control_edge(None)
                        .font_family(theme::code_font())
                        .text_size(px(11.5))
                        .text_color(theme::text_muted())
                        .child(icon(Icon::Folder, px(12.0), theme::text_muted()))
                        .child(region)
                }))
                .children(field("id").map(|id| {
                    div()
                        .font_family(theme::code_font())
                        .text_size(px(11.0))
                        .text_color(theme::text_subtle())
                        .child(id)
                }))
                .child(div().flex_1())
                .child(div().flex().gap(px(4.0)).children(states.into_iter().map(
                    |(words, count, tone)| {
                        div()
                            .h(px(19.0))
                            .px(px(8.0))
                            .flex()
                            .items_center()
                            .rounded_full()
                            .bg(theme::pill_ground(
                                tone,
                                theme::mix(tone, theme::surface(), 0.16),
                            ))
                            .text_size(px(11.5))
                            .text_color(theme::pill_ink(tone))
                            .child(format!("{count} {words}"))
                    },
                ))),
        )
        .into_any_element()
}

pub(crate) fn note(
    model: &mut AppModel,
    doc: &Arc<files::Doc>,
    cx: &mut Context<AppModel>,
) -> AnyElement {
    let count = doc.blocks.len() + 1;
    let state = page_list(model, doc, count);
    let drawn = Arc::clone(doc);
    let marks = model.ws_marks(&doc.key);
    div()
        .id("ws-note")
        .debug_selector(|| "ws-note".into())
        .relative()
        .flex_1()
        .min_h_0()
        .text_color(theme::text())
        .child(measure_column(model))
        .child(
            list(
                state,
                cx.processor(move |model, at: usize, _, cx| {
                    let element = if at == 0 {
                        note_head(model, &drawn, cx)
                    } else {
                        let each = &drawn.blocks[at - 1];
                        let page = Page {
                            doc: &drawn,
                            model,
                            row: Some(Row {
                                marks: &marks,
                                at: at - 1,
                                piece: Default::default(),
                            }),
                        };
                        match each {
                            Block::FrontMatter(_) => div().into_any_element(),
                            Block::Heading { level: 1, .. } => div().into_any_element(),
                            Block::Heading { level: 2, text, .. } => {
                                let id = SharedString::from(format!("ws-md:{at}:part"));
                                let row = page.row.as_ref();
                                let words = rich_text(id, text, &drawn.key, row, cx);
                                editing_by(note_part(&text.text, words), &drawn, at - 1, cx)
                            }
                            Block::Paragraph { .. } if is_human(&drawn.blocks, at - 1) => {
                                let ink = theme::warning();
                                let element = div()
                                    .mb(px(10.0))
                                    .px(px(14.0))
                                    .pt(px(10.0))
                                    .rounded(px(9.0))
                                    .card_corners()
                                    .border_1()
                                    .border_color(theme::mix(ink, theme::border(), 0.22))
                                    .bg(theme::mix(ink, theme::surface(), 0.07))
                                    .child(block(&page, each, &at.to_string(), cx));
                                editing_by(element.into_any_element(), &drawn, at - 1, cx)
                            }
                            Block::Callout { kind, line, .. } if kind == "star" => {
                                match drawn.stars.iter().find(|star| star.line == *line) {
                                    Some(star) => star_card(model, &drawn, star, cx),
                                    None => block(&page, each, &at.to_string(), cx),
                                }
                            }
                            other => {
                                let element = block(&page, other, &at.to_string(), cx);
                                editing_by(element, &drawn, at - 1, cx)
                            }
                        }
                    };
                    column(element)
                        .when(at == 0, |c| c.pt(px(18.0)))
                        .when(at == drawn.blocks.len(), |c| c.pb(px(48.0)))
                        .into_any_element()
                }),
            )
            .size_full(),
        )
        .into_any_element()
}
