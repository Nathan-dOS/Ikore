//! Words picked with the pointer and words looked for, in code and in pages alike. A reading is
//! rows (a line, a block) made of pieces (a paragraph, a cell, a line of a code block), counted
//! in the order they are drawn, so what is picked is copied whole even where it scrolled away.

use crate::appearance::geometry::{Side, Surface};
use std::cell::Cell;
use std::ops::Range;
use std::rc::Rc;

use gpui::{
    AnyElement, ClipboardItem, Context, Entity, HighlightStyle, InteractiveElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, Pixels, Point, Rgba, ScrollStrategy, TextLayout, Window, div,
    prelude::*, px,
};
use ikore_editor::rich::{Block, ListItem};

use super::files::{Doc, Kind};
use super::view_bars::action;
use super::{FileKey, Mode, nav::reads_by_line};
use crate::app_model::AppModel;
use crate::icons::Icon;
use crate::text_input::NativeTextInput;
use crate::theme;
use crate::widgets::text_tooltip;

/// Places found at most.
const MOST_FOUND: usize = 5_000;

/// Where a letter is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) struct Spot {
    pub(crate) row: usize,
    pub(crate) piece: usize,
    /// In bytes of the piece.
    pub(crate) at: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Picked {
    pub(crate) key: FileKey,
    pub(crate) from: Spot,
    pub(crate) to: Spot,
    /// The button that began it is still down.
    pub(crate) dragging: bool,
}

impl Picked {
    fn ends(&self) -> (Spot, Spot) {
        (self.from.min(self.to), self.from.max(self.to))
    }
}

/// The words looked for in the file that is open.
pub(crate) struct Seek {
    pub(crate) input: Entity<NativeTextInput>,
    pub(crate) words: String,
    pub(crate) found: Rc<Vec<(Spot, usize)>>,
    pub(crate) at: usize,
    of: Option<(FileKey, String, bool)>,
}

/// What is drawn over the letters of the reading in view.
#[derive(Clone, Default)]
pub(crate) struct Marks {
    picked: Option<(Spot, Spot)>,
    found: Rc<Vec<(Spot, usize)>>,
    at: usize,
}

impl Marks {
    /// The stretches of a piece `length` bytes long that are found or picked.
    pub(crate) fn over(
        &self,
        row: usize,
        piece: usize,
        length: usize,
    ) -> Vec<(Range<usize>, Rgba)> {
        let mut out = Vec::new();
        let start = self
            .found
            .partition_point(|(spot, _)| (spot.row, spot.piece) < (row, piece));
        for (index, (spot, long)) in self.found.iter().enumerate().skip(start) {
            if (spot.row, spot.piece) != (row, piece) {
                break;
            }
            let current = index == self.at;
            let look = crate::appearance::profiles::active();
            let ground = if look.is_v4() {
                theme::mix(
                    theme::amber(),
                    theme::surface(),
                    if current { 0.62 } else { 0.28 },
                )
            } else if current {
                gpui::rgb(look.palette().warning.word)
            } else {
                theme::warning_soft()
            };
            out.push((spot.at..(spot.at + long).min(length), ground));
        }
        if let Some((from, to)) = self.picked
            && (from.row, from.piece) <= (row, piece)
            && (row, piece) <= (to.row, to.piece)
        {
            let begin = if (from.row, from.piece) == (row, piece) {
                from.at.min(length)
            } else {
                0
            };
            let end = if (to.row, to.piece) == (row, piece) {
                to.at.min(length)
            } else {
                length
            };
            if begin < end {
                out.push((
                    begin..end,
                    theme::code_selection(theme::mix(theme::accent(), theme::surface(), 0.34)),
                ));
            }
        }
        out
    }
}

/// The styles of a text with the ground of its marks, in stretches that do not overlap. Of two
/// marks over the same letters, the last one shows.
pub(crate) fn dressed(
    styles: Vec<(Range<usize>, HighlightStyle)>,
    marks: &[(Range<usize>, Rgba)],
) -> Vec<(Range<usize>, HighlightStyle)> {
    if marks.is_empty() {
        return styles;
    }
    let mut ends: Vec<usize> = styles
        .iter()
        .map(|(range, _)| range)
        .chain(marks.iter().map(|(range, _)| range))
        .flat_map(|range| [range.start, range.end])
        .collect();
    ends.sort_unstable();
    ends.dedup();
    ends.windows(2)
        .filter_map(|pair| {
            let part = pair[0]..pair[1];
            let holds = |range: &Range<usize>| range.start <= part.start && part.end <= range.end;
            let style = styles.iter().find(|(range, _)| holds(range));
            let mark = marks.iter().rev().find(|(range, _)| holds(range));
            if style.is_none() && mark.is_none() {
                return None;
            }
            let mut out = style.map(|(_, style)| *style).unwrap_or_default();
            if let Some((_, ground)) = mark {
                out.background_color = Some((*ground).into());
                let look = crate::appearance::profiles::active();
                if !look.is_v4() {
                    if *ground == gpui::rgb(look.palette().picked) {
                        if out.color == Some(theme::accent().into()) {
                            out.color = Some(theme::accent_hover().into());
                        }
                    } else {
                        // The current match reverses the approved warning ink
                        // and its surface. Other hits use the soft warning pair.
                        let ink = gpui::rgb(look.palette().warning.word);
                        out.color = Some(
                            if *ground == ink {
                                theme::surface()
                            } else {
                                ink
                            }
                            .into(),
                        );
                    }
                }
            }
            Some((part, out))
        })
        .collect()
}

/// A place counted over the four spaces a tab is drawn as, back in the bytes of its line.
pub(crate) fn without_tabs(tabs: &[usize], drawn: usize) -> usize {
    let mut extra = 0;
    for tab in tabs {
        let start = tab + extra;
        if drawn <= start {
            break;
        }
        if drawn < start + 4 {
            return *tab;
        }
        extra += 3;
    }
    drawn - extra
}

/// The word of `text` around a byte: letters together, or one sign.
fn word_at(text: &str, at: usize) -> Range<usize> {
    let mut at = at.min(text.len());
    while !text.is_char_boundary(at) {
        at -= 1;
    }
    let part = |c: char| c.is_alphanumeric() || c == '_';
    let after = text[at..].chars().next();
    if !after.is_some_and(part) {
        return at..at + after.map_or(0, char::len_utf8);
    }
    let start = text[..at]
        .char_indices()
        .rev()
        .take_while(|(_, c)| part(*c))
        .last()
        .map_or(at, |(start, _)| start);
    let end = text[at..]
        .char_indices()
        .find(|(_, c)| !part(*c))
        .map_or(text.len(), |(end, _)| at + end);
    start..end
}

/// Every place `words` are in `text`, ignoring case, and how long each is there.
fn places(text: &str, words: &str) -> Vec<(usize, usize)> {
    let lower = |c: char| c.to_lowercase().next().unwrap_or(c);
    let wanted: Vec<char> = words.chars().map(lower).collect();
    let Some(first) = wanted.first() else {
        return Vec::new();
    };
    let mut out = Vec::new();
    let mut from = 0;
    for (at, c) in text.char_indices() {
        if at < from || lower(c) != *first {
            continue;
        }
        let mut length = 0;
        let mut letters = text[at..].chars();
        let same = wanted.iter().all(|want| {
            letters.next().is_some_and(|c| {
                length += c.len_utf8();
                lower(c) == *want
            })
        });
        if same {
            out.push((at, length));
            from = at + length;
        }
    }
    out
}

/// The pieces of a block in the order they are drawn, each with what parts it from the one
/// before when it is copied.
pub(crate) fn pieces(block: &Block) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    push_pieces(block, &mut out);
    out
}

fn push_pieces(block: &Block, out: &mut Vec<(&'static str, String)>) {
    match block {
        Block::Heading { text, .. } | Block::Paragraph { text, .. } => {
            out.push(("\n", text.text.clone()));
        }
        Block::Quote { blocks, .. } | Block::Callout { blocks, .. } => {
            blocks.iter().for_each(|block| push_pieces(block, out));
        }
        Block::Code { code, .. } => out.extend(
            code.trim_end_matches('\n')
                .split('\n')
                .map(|line| ("\n", line.to_owned())),
        ),
        Block::List { items, .. } => {
            for ListItem { blocks, .. } in items {
                blocks.iter().for_each(|block| push_pieces(block, out));
            }
        }
        Block::Table { head, rows, .. } => {
            for row in std::iter::once(head).chain(rows) {
                for (column, cell) in row.iter().enumerate() {
                    let part = if column == 0 { "\n" } else { "\t" };
                    out.push((part, cell.text.clone()));
                }
            }
        }
        Block::FrontMatter(_)
        | Block::Diagram { .. }
        | Block::Image { .. }
        | Block::Badges { .. }
        | Block::Rule { .. } => {}
    }
}

/// Counts the pieces of a row as they are drawn.
pub(crate) struct Row<'a> {
    pub(crate) marks: &'a Marks,
    pub(crate) at: usize,
    pub(crate) piece: Cell<usize>,
}

impl Row<'_> {
    pub(crate) fn next(&self) -> usize {
        self.piece.replace(self.piece.get() + 1)
    }
}

/// Lets the pointer pick the words of a piece drawn with `layout`.
pub(crate) fn pickable<E: InteractiveElement + Styled>(
    element: E,
    layout: TextLayout,
    text: String,
    spot: (usize, usize),
    tabs: Vec<usize>,
    cx: &mut Context<AppModel>,
) -> E {
    pickable_from(element, layout, text, spot, 0, tabs, cx)
}

/// The same for a part of a piece, drawn by itself, that begins at `start`.
pub(crate) fn pickable_from<E: InteractiveElement + Styled>(
    element: E,
    layout: TextLayout,
    text: String,
    (row, piece): (usize, usize),
    start: usize,
    tabs: Vec<usize>,
    cx: &mut Context<AppModel>,
) -> E {
    let place = Rc::new(move |at: Point<Pixels>| {
        let (Ok(drawn) | Err(drawn)) = layout.index_for_position(at);
        Spot {
            row,
            piece,
            at: start + without_tabs(&tabs, drawn),
        }
    });
    let to = Rc::clone(&place);
    element
        .cursor_text()
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(move |model, event: &MouseDownEvent, window, cx| {
                model.ws_pick_words(
                    place(event.position),
                    &text,
                    event.click_count,
                    event.modifiers.shift,
                    window,
                    cx,
                );
            }),
        )
        .on_mouse_move(cx.listener(move |model, event: &MouseMoveEvent, _, cx| {
            let held = event.pressed_button == Some(MouseButton::Left) && !cx.has_active_drag();
            model.ws_pick_to(held.then(|| to(event.position)), cx);
        }))
}

impl AppModel {
    fn ws_pick_words(
        &mut self,
        spot: Spot,
        text: &str,
        clicks: usize,
        extend: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(key) = self.workspace_v4.current.clone() else {
            return;
        };
        // `Ctrl+C` is answered from the shell.
        self.shell_focus.focus(window);
        let state = &mut self.workspace_v4;
        if extend && let Some(picked) = state.picked.as_mut().filter(|picked| picked.key == key) {
            picked.to = spot;
            picked.dragging = true;
            cx.notify();
            return;
        }
        // What is being picked stays under the pointer.
        state.follow = false;
        let range = match clicks {
            0 | 1 => spot.at..spot.at,
            2 => word_at(text, spot.at),
            _ => 0..text.len(),
        };
        state.picked = Some(Picked {
            key,
            from: Spot {
                at: range.start,
                ..spot
            },
            to: Spot {
                at: range.end,
                ..spot
            },
            // A word or a line picked by its clicks stays as it is.
            dragging: clicks < 2,
        });
        cx.notify();
    }

    /// The pointer moved over the words: with its button down, they are picked up to there.
    fn ws_pick_to(&mut self, spot: Option<Spot>, cx: &mut Context<Self>) {
        let state = &mut self.workspace_v4;
        let Some(picked) = state.picked.as_mut().filter(|picked| picked.dragging) else {
            return;
        };
        match spot {
            None => picked.dragging = false,
            Some(spot) if state.current.as_ref() == Some(&picked.key) && picked.to != spot => {
                picked.to = spot;
                cx.notify();
            }
            Some(_) => {}
        }
    }

    /// Whether the reading in view is one row for each line, whose letters can be picked.
    fn ws_reads_lines(&self, doc: &Doc) -> bool {
        reads_by_line(doc, self.workspace_v4.mode_of(doc))
    }

    pub(crate) fn ws_pick_all(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return false;
        };
        let rows = if self.ws_reads_lines(&doc) {
            doc.line_count()
        } else {
            doc.blocks.len()
        };
        if rows == 0 {
            return false;
        }
        self.workspace_v4.picked = Some(Picked {
            key: doc.key.clone(),
            from: Spot::default(),
            to: Spot {
                row: rows - 1,
                piece: usize::MAX,
                at: usize::MAX,
            },
            dragging: false,
        });
        cx.notify();
        true
    }

    /// The words picked, as they are copied.
    pub(crate) fn ws_picked_text(&self) -> Option<String> {
        let doc = self.workspace_v4.doc()?;
        let picked = self
            .workspace_v4
            .picked
            .as_ref()
            .filter(|picked| picked.key == doc.key && picked.from != picked.to)?;
        let (from, to) = picked.ends();
        let lines = self.ws_reads_lines(doc);
        if lines {
            // Slice the original document once. A row does not store its line
            // terminator, and joining rows would lose CRLF and blank lines.
            let offset = |spot: Spot| {
                if spot.piece == usize::MAX || spot.row >= doc.line_count() {
                    return doc.text.len();
                }
                let line = doc.line(spot.row);
                doc.starts[spot.row] + line.floor_char_boundary(spot.at.min(line.len()))
            };
            let range = offset(from)..offset(to);
            return (!range.is_empty()).then(|| doc.text[range].to_string());
        }
        let mut out = String::new();
        for row in from.row..=to.row.min(doc.blocks.len().checked_sub(1)?) {
            let parts = pieces(&doc.blocks[row]);
            for (piece, (part, text)) in parts.iter().enumerate() {
                if (row, piece) < (from.row, from.piece) || (row, piece) > (to.row, to.piece) {
                    continue;
                }
                let cut = |spot: &Spot, other: usize| {
                    if (spot.row, spot.piece) == (row, piece) {
                        let mut at = spot.at.min(text.len());
                        while !text.is_char_boundary(at) {
                            at -= 1;
                        }
                        at
                    } else {
                        other
                    }
                };
                let (start, end) = (cut(&from, 0), cut(&to, text.len()));
                if !out.is_empty() {
                    // A blank line between the blocks of a page, as they were written.
                    out.push_str(if piece == 0 { "\n\n" } else { part });
                }
                out.push_str(&text[start..end.max(start)]);
            }
        }
        (!out.is_empty()).then_some(out)
    }

    pub(crate) fn ws_copy_picked(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(text) = self.ws_picked_text() else {
            return false;
        };
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.set_status_message("Copied");
        cx.notify();
        true
    }

    /// What is drawn over the letters of the file in view.
    pub(crate) fn ws_marks(&self, key: &FileKey) -> Marks {
        let state = &self.workspace_v4;
        let seek = state
            .seek
            .as_ref()
            .filter(|seek| seek.of.as_ref().is_some_and(|(of, ..)| of == key));
        Marks {
            picked: state
                .picked
                .as_ref()
                .filter(|picked| picked.key == *key && picked.from != picked.to)
                .map(Picked::ends),
            found: seek.map(|seek| Rc::clone(&seek.found)).unwrap_or_default(),
            at: seek.map_or(0, |seek| seek.at),
        }
    }

    // ------------------------------------------------------------------ find

    /// Opens the search of what is open: its own filter when it has one, or the words looked for
    /// in the text. False where there is nothing to look for.
    pub(crate) fn ws_seek_open(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return false;
        };
        let lines = self.ws_reads_lines(&doc);
        let filtered = matches!(
            doc.kind,
            Kind::Data(_) | Kind::Csv | Kind::Workbook | Kind::Database
        ) || self.workspace_v4.mode_of(&doc) == Mode::Tree;
        if filtered && !lines {
            let input = self.ws_filter_input(&doc.key, window, cx);
            gpui::Focusable::focus_handle(input.read(cx), cx).focus(window);
            return true;
        }
        if !lines && doc.blocks.is_empty() {
            return false;
        }
        let words = self
            .ws_picked_text()
            .filter(|words| !words.contains('\n') && words.chars().count() < 80);
        let input = match &self.workspace_v4.seek {
            Some(seek) => seek.input.clone(),
            None => {
                let input = cx.new(|cx| NativeTextInput::new("Find in this file", cx).compact());
                cx.observe(&input, |model, input, cx| {
                    let words = input.read(cx).value().to_owned();
                    if model
                        .workspace_v4
                        .seek
                        .as_ref()
                        .is_some_and(|seek| seek.words != words)
                    {
                        model.ws_seek(words, cx);
                    }
                })
                .detach();
                self.workspace_v4.seek = Some(Seek {
                    input: input.clone(),
                    words: String::new(),
                    found: Rc::default(),
                    at: 0,
                    of: None,
                });
                input
            }
        };
        if let Some(words) = words {
            input.update(cx, |input, cx| input.set_value(words.clone(), cx));
            self.ws_seek(words, cx);
        }
        gpui::Focusable::focus_handle(input.read(cx), cx).focus(window);
        cx.notify();
        true
    }

    pub(crate) fn ws_seek_close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.workspace_v4.seek = None;
        self.shell_focus.focus(window);
        cx.notify();
    }

    fn ws_seek(&mut self, words: String, cx: &mut Context<Self>) {
        if let Some(seek) = &mut self.workspace_v4.seek {
            seek.words = words;
            seek.of = None;
        }
        self.ws_seek_refresh();
        self.ws_seek_show(cx);
    }

    /// Looks again when the file, its text or the way it is read is another.
    pub(crate) fn ws_seek_refresh(&mut self) {
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        let lines = self.ws_reads_lines(&doc);
        let of = (doc.key.clone(), doc.revision.clone(), lines);
        let top = self.ws_top_row(&doc, lines);
        let Some(seek) = &mut self.workspace_v4.seek else {
            return;
        };
        if seek.of.as_ref() == Some(&of) {
            return;
        }
        let same_file = seek.of.as_ref().is_some_and(|(key, ..)| *key == of.0);
        let mut found = Vec::new();
        let rows = if lines {
            doc.line_count()
        } else {
            doc.blocks.len()
        };
        'rows: for row in 0..rows {
            let mut look = |piece: usize, text: &str| {
                found.extend(
                    places(text, &seek.words)
                        .into_iter()
                        .map(|(at, length)| (Spot { row, piece, at }, length)),
                );
            };
            if lines {
                look(0, doc.line(row));
            } else {
                for (piece, (_, text)) in pieces(&doc.blocks[row]).iter().enumerate() {
                    look(piece, text);
                }
            }
            if found.len() >= MOST_FOUND {
                break 'rows;
            }
        }
        if !same_file {
            seek.at = found
                .iter()
                .position(|(spot, _)| spot.row >= top)
                .unwrap_or(0);
        }
        seek.at = seek.at.min(found.len().saturating_sub(1));
        seek.found = Rc::new(found);
        seek.of = Some(of);
    }

    /// The first row in sight.
    pub(crate) fn ws_top_row(&self, doc: &Doc, lines: bool) -> usize {
        let state = &self.workspace_v4;
        if lines {
            let scroll = state.line_scroll.0.borrow();
            let down = -f32::from(scroll.base_handle.offset().y);
            return (down.max(0.0) / super::CODE_LINE) as usize;
        }
        state
            .page_list
            .as_ref()
            .filter(|(key, ..)| *key == doc.key)
            .map_or(0, |(_, items, list)| {
                let head = items.saturating_sub(doc.blocks.len());
                list.logical_scroll_top().item_ix.saturating_sub(head)
            })
    }

    pub(crate) fn ws_seek_step(&mut self, forward: bool, cx: &mut Context<Self>) {
        if let Some(seek) = &mut self.workspace_v4.seek {
            let count = seek.found.len();
            if count == 0 {
                return;
            }
            seek.at = if forward {
                (seek.at + 1) % count
            } else {
                (seek.at + count - 1) % count
            };
        }
        self.ws_seek_show(cx);
    }

    /// Brings the place found into sight, moving nothing when it is there already.
    fn ws_seek_show(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(doc) = self.workspace_v4.doc().cloned() else {
            return;
        };
        let lines = self.ws_reads_lines(&doc);
        let state = &mut self.workspace_v4;
        let Some((spot, _)) = state
            .seek
            .as_ref()
            .and_then(|seek| seek.found.get(seek.at).copied())
        else {
            return;
        };
        state.follow = false;
        if lines {
            let row = if doc.kind == Kind::Log {
                // Every level shows again, or the line may not be there.
                state.log_only = None;
                spot.row
            } else {
                spot.row
            };
            state
                .line_scroll
                .scroll_to_item(row, ScrollStrategy::Center);
            return;
        }
        if let Some((_, items, list)) = &state.page_list {
            let item = spot.row + items.saturating_sub(doc.blocks.len());
            let room = list.viewport_bounds();
            let seen = list
                .bounds_for_item(item)
                .is_some_and(|block| block.top() >= room.top() && block.bottom() <= room.bottom());
            if !seen {
                list.scroll_to(gpui::ListOffset {
                    item_ix: item,
                    offset_in_item: px(0.0),
                });
            }
        }
    }
}

/// The line where the words looked for are written.
pub(crate) fn seek_line(model: &AppModel, cx: &mut Context<AppModel>) -> Option<AnyElement> {
    let state = &model.workspace_v4;
    let seek = state.seek.as_ref()?;
    let doc = state.doc()?;
    let lines = reads_by_line(doc, state.mode_of(doc));
    if state.editing.is_some()
        || state.diff.is_some()
        || state.stage.is_some()
        || (!lines && doc.blocks.is_empty())
    {
        return None;
    }
    let count = match seek.found.len() {
        _ if seek.words.is_empty() => String::new(),
        0 => "No match".to_owned(),
        all if all >= MOST_FOUND => format!("{} of {all}+", seek.at + 1),
        all => format!("{} of {all}", seek.at + 1),
    };
    let button = |id: &'static str, glyph: Icon, words: &'static str| {
        action(id, Some(glyph), "", false)
            .gap(px(0.0))
            .px(px(6.0))
            .tooltip(text_tooltip(words))
    };
    Some(
        div()
            .id("ws-seek-line")
            .debug_selector(|| "ws-seek-line".into())
            .flex_shrink_0()
            .px(px(14.0))
            .py(px(5.0))
            .flex()
            .items_center()
            .gap(px(6.0))
            .divider(Side::Bottom)
            .bg(theme::surface())
            .capture_key_down(
                cx.listener(|model, event: &gpui::KeyDownEvent, window, cx| {
                    match event.keystroke.key.as_str() {
                        "escape" => model.ws_seek_close(window, cx),
                        "enter" => model.ws_seek_step(!event.keystroke.modifiers.shift, cx),
                        _ => return,
                    }
                    cx.stop_propagation();
                }),
            )
            .child(div().w(px(240.0)).child(seek.input.clone()))
            .child(
                div()
                    .min_w(px(64.0))
                    .text_size(px(12.0))
                    .text_color(theme::text_muted())
                    .child(count),
            )
            .child(
                button("ws-seek-before", Icon::ChevronUp, "Previous match")
                    .on_click(cx.listener(|model, _, _, cx| model.ws_seek_step(false, cx))),
            )
            .child(
                button("ws-seek-next", Icon::ChevronDown, "Next match")
                    .on_click(cx.listener(|model, _, _, cx| model.ws_seek_step(true, cx))),
            )
            .child(div().flex_1())
            .child(
                button("ws-seek-close", Icon::X, "Close")
                    .on_click(cx.listener(|model, _, window, cx| model.ws_seek_close(window, cx))),
            )
            .into_any_element(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_picked_and_found_by_letters() {
        assert_eq!(word_at("let zoom_to = 1;", 6), 4..11);
        assert_eq!(word_at("a é_b", 3), 2..6);
        assert_eq!(word_at("a = b", 2), 2..3);
        assert_eq!(word_at("ab", 9), 2..2);
        assert_eq!(places("Éa éa EA", "éa"), [(0, 3), (4, 3)]);
        assert_eq!(places("aaa", "aa"), [(0, 2)]);
        assert!(places("abc", "").is_empty());
        // `\tx`: the tab is drawn as four spaces.
        assert_eq!(
            [0, 2, 4, 5].map(|drawn| without_tabs(&[0], drawn)),
            [0, 0, 1, 2]
        );
    }

    #[test]
    fn marks_do_not_overlap_and_the_picked_shows_over_the_found() {
        let color = HighlightStyle {
            color: Some(gpui::red()),
            ..HighlightStyle::default()
        };
        let (amber, blue) = (theme::amber(), theme::accent());
        let out = dressed(vec![(0..6, color)], &[(2..8, amber), (4..5, blue)]);
        let ground = |style: &HighlightStyle| style.background_color;
        assert_eq!(
            out.iter()
                .map(|(range, _)| range.clone())
                .collect::<Vec<_>>(),
            [0..2, 2..4, 4..5, 5..6, 6..8]
        );
        assert_eq!(ground(&out[2].1), Some(blue.into()));
        assert_eq!(ground(&out[1].1), Some(amber.into()));
        assert!(out[1].1.color.is_some() && out[4].1.color.is_none());
    }
}

#[cfg(test)]
mod appearance_hits {
    use super::*;
    #[test]
    fn appearance_found_and_selected_source_words_stay_legible() {
        use crate::appearance::profiles::{self, Look, PROFILES};
        use crate::theme::ThemeMode;
        let _guard = theme::ThemeTestGuard::new();
        use crate::appearance::surface_tests::contrast;
        for profile in &PROFILES {
            for mode in [ThemeMode::Light, ThemeMode::Dark] {
                let look = Look { profile, mode };
                profiles::set_active(look);
                let p = look.palette();
                let at = |at| Spot {
                    at,
                    ..Spot::default()
                };
                let spans = Marks {
                    found: Rc::new(vec![(at(0), 1), (at(1), 1)]),
                    at: 0,
                    picked: Some((at(2), at(3))),
                }
                .over(0, 0, 3);
                assert_eq!(spans[2].1, gpui::rgb(p.picked));
                assert_ne!(spans[0].1, spans[1].1);
                for ink in [
                    p.subtle,
                    p.code.keyword,
                    p.code.removed,
                    p.code.attribute,
                    p.code.text,
                    p.code.number,
                ] {
                    let parts = dressed(
                        vec![(
                            0..3,
                            HighlightStyle {
                                color: Some(gpui::rgb(ink).into()),
                                ..Default::default()
                            },
                        )],
                        &spans,
                    );
                    assert_eq!(parts.len(), 3);
                    for (_, part) in parts {
                        let ratio = contrast(
                            part.color.expect("word").into(),
                            part.background_color.expect("mark").into(),
                        );
                        let floor = if profile.id() == "high-contrast" {
                            7.
                        } else {
                            4.5
                        };
                        assert!(ratio >= floor, "{} {mode:?} {}", profile.id(), ratio);
                    }
                }
            }
        }
    }
}
