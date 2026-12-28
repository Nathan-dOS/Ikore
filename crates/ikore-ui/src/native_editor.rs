use std::ops::Range;
use std::sync::Arc;

use gpui::{
    App, Bounds, ClipboardItem, ContentMask, Context, Element, ElementId, ElementInputHandler,
    Entity, EntityInputHandler, FocusHandle, Focusable, GlobalElementId, InspectorElementId,
    KeyBinding, LayoutId, MouseButton, MouseDownEvent, PaintQuad, Pixels, Point, Rgba,
    ScrollWheelEvent, ShapedLine, Style, TextRun, UTF16Selection, Window, actions, div, fill,
    point, prelude::*, px, relative, rgba, size,
};
use ikore_editor::EditorBuffer;
use ikore_editor::highlight::{Language, Lines, Token, highlight};
use ikore_editor::{EditorError, EditorSnapshot, MarkdownSyntax, MarkdownSyntaxSnapshot};

use crate::theme;

actions!(
    native_editor,
    [
        Backspace,
        Delete,
        Undo,
        Redo,
        SelectAll,
        Copy,
        Cut,
        Paste,
        MoveLeft,
        MoveRight,
        MoveUp,
        MoveDown,
        Newline,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        LineStart,
        LineEnd,
        SelectLineStart,
        SelectLineEnd
    ]
);

pub fn register_editor_keybindings(cx: &mut App) {
    cx.bind_keys([
        // Only the source view: the other users of this editor give Enter their own meaning.
        KeyBinding::new("enter", Newline, Some("SourceEditor")),
        KeyBinding::new("shift-enter", Newline, Some("SourceEditor")),
        KeyBinding::new("backspace", Backspace, Some("NativeEditor")),
        KeyBinding::new("delete", Delete, Some("NativeEditor")),
        KeyBinding::new("ctrl-z", Undo, Some("NativeEditor")),
        KeyBinding::new("ctrl-y", Redo, Some("NativeEditor")),
        KeyBinding::new("ctrl-a", SelectAll, Some("NativeEditor")),
        KeyBinding::new("ctrl-c", Copy, Some("NativeEditor")),
        KeyBinding::new("ctrl-x", Cut, Some("NativeEditor")),
        KeyBinding::new("ctrl-v", Paste, Some("NativeEditor")),
        KeyBinding::new("left", MoveLeft, Some("NativeEditor")),
        KeyBinding::new("right", MoveRight, Some("NativeEditor")),
        KeyBinding::new("up", MoveUp, Some("NativeEditor")),
        KeyBinding::new("down", MoveDown, Some("NativeEditor")),
        KeyBinding::new("shift-left", SelectLeft, Some("NativeEditor")),
        KeyBinding::new("shift-right", SelectRight, Some("NativeEditor")),
        KeyBinding::new("shift-up", SelectUp, Some("NativeEditor")),
        KeyBinding::new("shift-down", SelectDown, Some("NativeEditor")),
        KeyBinding::new("home", LineStart, Some("NativeEditor")),
        KeyBinding::new("end", LineEnd, Some("NativeEditor")),
        KeyBinding::new("shift-home", SelectLineStart, Some("NativeEditor")),
        KeyBinding::new("shift-end", SelectLineEnd, Some("NativeEditor")),
    ]);
}

pub struct NativeEditor {
    pub buffer: EditorBuffer,
    focus_handle: FocusHandle,
    marked_range: Option<Range<usize>>,
    last_bounds: Option<Bounds<Pixels>>,
    last_lines: Vec<(ShapedLine, Pixels)>,
    last_visible_start: usize,
    last_line_height: Pixels,
    scroll_x: Pixels,
    max_scroll_x: Pixels,
    reveal_cursor: bool,
    /// Only a drag begun inside this editor can extend its selection.
    drag_anchor: Option<usize>,
    last_face: Option<gpui::Font>,
    autosave_generation: u64,
    syntax: Option<MarkdownSyntax>,
    /// Sorted, deduplicated 1-based line numbers underlined like a linter (`4-Q100`).
    error_lines: Vec<u32>,
    source: Option<SourceView>,
}

type Ink = fn(Token) -> Rgba;

/// The editor of a source file: line numbers beside the text, and its colours.
struct SourceView {
    language: Language,
    ink: Ink,
    /// Of the whole text, kept until it changes.
    colors: Option<Arc<Lines>>,
}

/// Where the text of a source view starts, and where its line numbers end (`Prototipo-v4`).
const SOURCE_GUTTER: f32 = 66.0;
const SOURCE_NUMBER_END: f32 = 42.0;
/// Past this size a source view stays in one colour, so typing never stalls on it.
const SOURCE_COLOR_MAX_CHARS: usize = 256 * 1024;

impl NativeEditor {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            buffer: EditorBuffer::new("", "new"),
            focus_handle: cx.focus_handle(),
            marked_range: None,
            last_bounds: None,
            last_lines: Vec::new(),
            last_visible_start: 0,
            last_line_height: px(24.0),
            scroll_x: px(0.0),
            max_scroll_x: px(0.0),
            reveal_cursor: true,
            drag_anchor: None,
            last_face: None,
            autosave_generation: 0,
            syntax: None,
            error_lines: Vec::new(),
            source: None,
        }
    }

    /// Shows the text as source: line numbers beside it and the colours of its language.
    pub(crate) fn show_as_source(&mut self, language: Language, ink: fn(Token) -> Rgba) {
        self.source = Some(SourceView {
            language,
            ink,
            colors: None,
        });
    }

    /// The text changed: the colours are of the text before.
    fn forget_colors(&mut self) {
        if let Some(source) = self.source.as_mut() {
            source.colors = None;
        }
    }

    fn source_colors(&mut self) -> Option<(Arc<Lines>, Ink)> {
        let source = self.source.as_mut()?;
        if self.buffer.len_chars() > SOURCE_COLOR_MAX_CHARS {
            return None;
        }
        let buffer = &self.buffer;
        let language = source.language;
        let colors = source
            .colors
            .get_or_insert_with(|| Arc::new(highlight(language, &buffer.text())));
        Some((colors.clone(), source.ink))
    }

    pub fn restore_session_snapshot(
        &mut self,
        snapshot: EditorSnapshot,
    ) -> Result<(), EditorError> {
        self.buffer.restore_snapshot(snapshot)?;
        self.forget_colors();
        self.marked_range = None;
        self.last_lines.clear();
        self.scroll_x = px(0.0);
        self.max_scroll_x = px(0.0);
        self.reveal_cursor = false;
        self.autosave_generation = 0;
        Ok(())
    }

    pub fn restore_workspace_snapshot(
        &mut self,
        relative_path: &str,
        snapshot: EditorSnapshot,
    ) -> Result<(), EditorError> {
        self.restore_session_snapshot(snapshot)?;
        // Highlighting re-reads the whole text on every edit; past this size the editor stays
        // plain so typing in a large note never stalls on a full-document reparse.
        const SYNTAX_MAX_CHARS: usize = 1024 * 1024;
        self.syntax = if relative_path.to_ascii_lowercase().ends_with(".md")
            && self.buffer.len_chars() <= SYNTAX_MAX_CHARS
        {
            MarkdownSyntax::new(self.buffer.text()).ok()
        } else {
            None
        };
        Ok(())
    }

    pub fn syntax_snapshot(&self) -> Option<MarkdownSyntaxSnapshot> {
        self.syntax.as_ref().and_then(MarkdownSyntax::snapshot)
    }

    /// Sets the 1-based line numbers highlighted with a red linter underline (`4-Q100`).
    pub fn set_error_lines(&mut self, mut lines: Vec<u32>, cx: &mut Context<Self>) {
        lines.retain(|&line| line > 0);
        lines.sort_unstable();
        lines.dedup();
        if self.error_lines != lines {
            self.error_lines = lines;
            cx.notify();
        }
    }

    /// Returns the sorted, deduplicated 1-based line numbers currently underlined.
    #[cfg(test)]
    pub fn error_lines(&self) -> &[u32] {
        &self.error_lines
    }

    /// Selects the characters and brings them into view.
    pub(crate) fn select_range(&mut self, range: Range<usize>, cx: &mut Context<Self>) {
        self.buffer.select_chars(range);
        self.reveal_cursor = true;
        cx.notify();
    }

    /// Writes `text` over every range as one change.
    pub(crate) fn replace_ranges(
        &mut self,
        ranges: &[Range<usize>],
        text: &str,
        cx: &mut Context<Self>,
    ) {
        if self.has_marked_text() || ranges.is_empty() {
            return;
        }
        self.buffer.replace_chars(ranges, text);
        self.after_edit(cx);
    }

    pub fn edit_generation(&self) -> u64 {
        self.autosave_generation
    }

    pub(crate) fn has_marked_text(&self) -> bool {
        self.marked_range.is_some()
    }

    pub(crate) fn reset_plain_text(&mut self, text: String, cx: &mut Context<Self>) {
        self.buffer = EditorBuffer::new(text, "canvas-label");
        self.forget_colors();
        self.marked_range = None;
        self.last_lines.clear();
        self.scroll_x = px(0.);
        self.max_scroll_x = px(0.);
        self.reveal_cursor = true;
        self.syntax = None;
        cx.notify();
    }

    /// A host-specific newline command that keeps native editor history intact.
    pub(crate) fn insert_newline(&mut self, cx: &mut Context<Self>) {
        if self.has_marked_text() {
            return;
        }
        let _ = self.buffer.replace_selection("\n");
        self.after_edit(cx);
    }

    #[cfg(test)]
    pub(crate) fn insert_text(&mut self, text: &str, cx: &mut Context<Self>) {
        self.buffer.insert(text).unwrap();
        self.after_edit(cx);
    }

    /// Breaks the line with the ending the file already uses. Windows gives Enter no
    /// character, so no input handler would.
    fn newline(&mut self, _: &Newline, _: &mut Window, cx: &mut Context<Self>) {
        if self.has_marked_text() {
            return;
        }
        let ending = self.buffer.line_ending();
        let _ = self.buffer.replace_selection(ending);
        self.after_edit(cx);
    }

    fn backspace(&mut self, _: &Backspace, _: &mut Window, cx: &mut Context<Self>) {
        let _ = self.buffer.backspace();
        self.after_edit(cx);
    }

    fn delete(&mut self, _: &Delete, _: &mut Window, cx: &mut Context<Self>) {
        let _ = self.buffer.delete_forward();
        self.after_edit(cx);
    }

    fn undo(&mut self, _: &Undo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.undo() {
            self.after_edit(cx);
        }
    }

    fn redo(&mut self, _: &Redo, _: &mut Window, cx: &mut Context<Self>) {
        if self.buffer.redo() {
            self.after_edit(cx);
        }
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        let _ = self.buffer.set_selection_utf16(0, self.buffer.utf16_len());
        self.after_cursor_move(window, cx);
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        let range = self.selection_utf16();
        if !range.is_empty()
            && let Ok(text) = self.buffer.text_for_utf16_range(range)
        {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        self.copy(&Copy, window, cx);
        if !self.buffer.selection().is_empty() {
            let _ = self.buffer.replace_selection("");
            self.after_edit(cx);
        }
    }

    fn paste(&mut self, _: &Paste, _: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let _ = self.buffer.replace_selection(&text);
            self.after_edit(cx);
        }
    }

    fn move_left(&mut self, _: &MoveLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_left(false);
        self.after_cursor_move(window, cx);
    }

    fn move_right(&mut self, _: &MoveRight, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_right(false);
        self.after_cursor_move(window, cx);
    }

    fn move_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_up(false);
        self.after_cursor_move(window, cx);
    }

    fn move_down(&mut self, _: &MoveDown, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_down(false);
        self.after_cursor_move(window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_left(true);
        self.after_cursor_move(window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_right(true);
        self.after_cursor_move(window, cx);
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_up(true);
        self.after_cursor_move(window, cx);
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_down(true);
        self.after_cursor_move(window, cx);
    }

    fn line_start(&mut self, _: &LineStart, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to_line_start(false);
        self.after_cursor_move(window, cx);
    }

    fn line_end(&mut self, _: &LineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to_line_end(false);
        self.after_cursor_move(window, cx);
    }

    fn select_line_start(
        &mut self,
        _: &SelectLineStart,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.buffer.move_to_line_start(true);
        self.after_cursor_move(window, cx);
    }

    fn select_line_end(&mut self, _: &SelectLineEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.buffer.move_to_line_end(true);
        self.after_cursor_move(window, cx);
    }

    fn after_cursor_move(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.reveal_cursor = true;
        cx.notify();
    }

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus_handle.focus(window);
        self.drag_anchor = None;
        if let Some(index) = self.index_for_point(event.position) {
            let anchor = if event.modifiers.shift {
                self.buffer
                    .utf16_offset(self.buffer.selection().anchor)
                    .unwrap_or(index)
            } else {
                index
            };
            if self.buffer.set_selection_utf16(anchor, index).is_ok() {
                self.drag_anchor = Some(anchor);
            }
        }
        self.reveal_cursor = true;
        cx.notify();
    }

    fn index_for_point(&self, position: Point<Pixels>) -> Option<usize> {
        let bounds = self.last_bounds?;
        let line_number = ((self.buffer.scroll_top()
            + f32::from(position.y - bounds.top()).max(0.0))
            / f32::from(self.last_line_height).max(1.0))
        .floor() as usize;
        let line_number = line_number.min(self.buffer.line_count().saturating_sub(1));
        let (line, _) = self
            .last_lines
            .get(line_number.checked_sub(self.last_visible_start)?)?;
        let byte = line.closest_index_for_x(position.x - bounds.left() + self.scroll_x);
        self.buffer
            .utf16_offset(ikore_editor::TextPosition {
                line: line_number,
                column: line.text[..byte].chars().count(),
            })
            .ok()
    }

    fn scroll_wheel(&mut self, event: &ScrollWheelEvent, _: &mut Window, cx: &mut Context<Self>) {
        let delta = event.delta.pixel_delta(self.last_line_height);
        let viewport_height = self
            .last_bounds
            .map(|bounds| f32::from(bounds.size.height))
            .unwrap_or_default();
        let document_height = self.buffer.line_count() as f32 * f32::from(self.last_line_height);
        let maximum = (document_height - viewport_height).max(0.0);
        let (horizontal, vertical) = if event.modifiers.shift && delta.x == px(0.0) {
            (delta.y, px(0.0))
        } else {
            (delta.x, delta.y)
        };
        let next = (self.buffer.scroll_top() - f32::from(vertical)).clamp(0.0, maximum);
        let next_x = (self.scroll_x - horizontal).clamp(px(0.0), self.max_scroll_x);
        if (next - self.buffer.scroll_top()).abs() > f32::EPSILON || next_x != self.scroll_x {
            self.buffer.set_scroll_top(next);
            self.scroll_x = next_x;
            self.reveal_cursor = false;
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn selection_utf16(&self) -> Range<usize> {
        let (start, end) = self.buffer.selection().ordered();
        self.buffer.utf16_offset(start).unwrap_or(0)
            ..self
                .buffer
                .utf16_offset(end)
                .unwrap_or_else(|_| self.buffer.utf16_len())
    }

    fn replace_range(&mut self, range: Range<usize>, text: &str) {
        let _ = self.buffer.set_selection_utf16(range.start, range.end);
        let _ = self.buffer.replace_selection(text);
    }

    fn after_edit(&mut self, cx: &mut Context<Self>) {
        self.forget_colors();
        self.marked_range = None;
        self.drag_anchor = None;
        self.reveal_cursor = true;
        self.autosave_generation = self.autosave_generation.saturating_add(1);
        if let Some(syntax) = self.syntax.as_mut() {
            syntax.update(self.buffer.text());
        }
        cx.notify();
    }
}

impl Focusable for NativeEditor {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl EntityInputHandler for NativeEditor {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let bounded =
            range.start.min(self.buffer.utf16_len())..range.end.min(self.buffer.utf16_len());
        actual_range.replace(bounded.clone());
        self.buffer.text_for_utf16_range(bounded).ok()
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let selection = self.buffer.selection();
        Some(UTF16Selection {
            range: self.selection_utf16(),
            reversed: selection.anchor > selection.head,
        })
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.clone()
    }

    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {
        self.marked_range = None;
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selection_utf16());
        self.replace_range(target, new_text);
        self.after_edit(cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        new_text: &str,
        new_selection: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let target = range
            .or_else(|| self.marked_range.clone())
            .unwrap_or_else(|| self.selection_utf16());
        let start = target.start;
        self.replace_range(target, new_text);
        let inserted_utf16 = new_text.encode_utf16().count();
        self.marked_range = (!new_text.is_empty()).then_some(start..start + inserted_utf16);
        if let Some(selection) = new_selection {
            let _ = self
                .buffer
                .set_selection_utf16(start + selection.start, start + selection.end);
        }
        self.after_edit(cx);
        self.marked_range = (!new_text.is_empty()).then_some(start..start + inserted_utf16);
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let bounds = self.last_bounds.unwrap_or(bounds);
        let start = self.buffer.position_from_utf16(range.start);
        let end = self.buffer.position_from_utf16(range.end);
        let (line, y) = self
            .last_lines
            .get(start.line.checked_sub(self.last_visible_start)?)?;
        let left = (bounds.left()
            + line.x_for_index(byte_offset_for_column(&line.text, start.column))
            - self.scroll_x)
            .clamp(bounds.left(), bounds.right());
        let end_x = if end.line == start.line {
            line.x_for_index(byte_offset_for_column(&line.text, end.column))
        } else {
            line.width
        };
        let right = (bounds.left() + end_x - self.scroll_x)
            .max(left + px(2.0))
            .clamp(bounds.left(), bounds.right());
        Some(Bounds::from_corners(
            point(
                left,
                (bounds.top() + *y).clamp(bounds.top(), bounds.bottom()),
            ),
            point(
                right,
                (bounds.top() + *y + self.last_line_height).clamp(bounds.top(), bounds.bottom()),
            ),
        ))
    }

    fn character_index_for_point(
        &mut self,
        position: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        self.index_for_point(position)
    }
}

impl Render for NativeEditor {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .key_context(if self.source.is_some() {
                "NativeEditor SourceEditor"
            } else {
                "NativeEditor"
            })
            .track_focus(&self.focus_handle(cx))
            .size_full()
            .min_w_0()
            .min_h_0()
            .overflow_hidden()
            // A source view stands on the ground of the pane that reads the file.
            .when(self.source.is_none(), |editor| editor.bg(theme::canvas()))
            .text_color(theme::text())
            .when(self.source.is_some(), |v| v.font_family(theme::code_font()))
            .on_action(cx.listener(Self::newline))
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::move_left))
            .on_action(cx.listener(Self::move_right))
            .on_action(cx.listener(Self::move_up))
            .on_action(cx.listener(Self::move_down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::line_start))
            .on_action(cx.listener(Self::line_end))
            .on_action(cx.listener(Self::select_line_start))
            .on_action(cx.listener(Self::select_line_end))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(|editor, event: &gpui::MouseMoveEvent, _, cx| {
                if event.pressed_button != Some(MouseButton::Left) {
                    editor.drag_anchor = None;
                } else if let Some(anchor) = editor.drag_anchor
                    && let Some(head) = editor.index_for_point(event.position)
                    && editor.buffer.set_selection_utf16(anchor, head).is_ok()
                {
                    editor.reveal_cursor = true;
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.drag_anchor = None),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|editor, _, _, _| editor.drag_anchor = None),
            )
            .on_scroll_wheel(cx.listener(Self::scroll_wheel))
            .child(EditorElement {
                editor: cx.entity(),
            })
    }
}

struct EditorElement {
    editor: Entity<NativeEditor>,
}

struct EditorPaintState {
    lines: Vec<(ShapedLine, Pixels)>,
    visible_start: usize,
    scroll_x: Pixels,
    line_height: Pixels,
    cursor: Option<PaintQuad>,
    selections: Vec<PaintQuad>,
    error_line_tints: Vec<PaintQuad>,
    error_underlines: Vec<PaintQuad>,
    /// Where the text is: the element, less the gutter of a source view.
    text_bounds: Bounds<Pixels>,
    numbers: Vec<(ShapedLine, Point<Pixels>)>,
}

impl IntoElement for EditorElement {
    type Element = Self;

    fn into_element(self) -> Self::Element {
        self
    }
}

impl Element for EditorElement {
    type RequestLayoutState = ();
    type PrepaintState = EditorPaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let colors = self.editor.update(cx, |editor, _| editor.source_colors());
        let editor = self.editor.read(cx);
        let element_bounds = bounds;
        let gutter = if editor.source.is_some() {
            px(SOURCE_GUTTER)
        } else {
            px(0.0)
        };
        let bounds = Bounds::from_corners(
            point(bounds.left() + gutter, bounds.top()),
            bounds.bottom_right(),
        );
        let line_height = window.line_height().max(px(1.0));
        let reveal_cursor = editor.reveal_cursor
            || editor
                .last_bounds
                .is_some_and(|previous| previous.size != bounds.size);
        let mut scroll_top = editor.buffer.scroll_top();
        let selection = editor.buffer.selection();
        let caret = selection.head;
        if reveal_cursor {
            let caret_top = caret.line as f32 * f32::from(line_height);
            let viewport_height = f32::from(bounds.size.height);
            scroll_top = scroll_top
                .min(caret_top)
                .max(caret_top + f32::from(line_height) - viewport_height);
        }
        let max_scroll_top = (editor.buffer.line_count() as f32 * f32::from(line_height)
            - f32::from(bounds.size.height))
        .max(0.0);
        scroll_top = scroll_top.clamp(0.0, max_scroll_top);
        let visible_start = (scroll_top / f32::from(line_height)).floor() as usize;
        let first_line_y = px(visible_start as f32 * f32::from(line_height) - scroll_top);
        let visible_count =
            (f32::from(bounds.size.height) / f32::from(line_height)).ceil() as usize + 1;
        let style = window.text_style();
        let font_size = style.font_size.to_pixels(window.rem_size());
        let mut lines = Vec::new();

        for visible_index in 0..visible_count {
            let line_number = visible_start + visible_index;
            if line_number >= editor.buffer.line_count() {
                break;
            }
            let display = editor.buffer.line_content(line_number);
            let run = TextRun {
                len: display.len(),
                font: style.font(),
                color: style.color,
                background_color: None,
                underline: None,
                strikethrough: None,
            };
            let runs = match &colors {
                Some((colors, ink)) => source_runs(
                    &display,
                    colors.get(line_number).map(Vec::as_slice).unwrap_or(&[]),
                    *ink,
                    &run,
                ),
                None => vec![run],
            };
            lines.push((
                window
                    .text_system()
                    .shape_line(display.into(), font_size, &runs, None),
                first_line_y + line_height * visible_index,
            ));
        }

        let mut numbers = Vec::new();
        if editor.source.is_some() {
            for (visible_index, (_, y)) in lines.iter().enumerate() {
                let number = visible_start + visible_index + 1;
                let wrong = editor.error_lines.binary_search(&(number as u32)).is_ok();
                let mut font = style.font();
                if wrong {
                    font.weight = gpui::FontWeight::BOLD;
                }
                let label = number.to_string();
                let run = TextRun {
                    len: label.len(),
                    font,
                    color: if wrong {
                        theme::danger()
                    } else {
                        theme::text_subtle()
                    }
                    .into(),
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                };
                let shaped = window
                    .text_system()
                    .shape_line(label.into(), font_size, &[run], None);
                let at = point(
                    element_bounds.left() + (px(SOURCE_NUMBER_END) - shaped.width).max(px(1.)),
                    bounds.top() + *y,
                );
                numbers.push((shaped, at));
            }
        }

        let visible_width = (bounds.size.width - px(2.0)).max(px(0.0));
        let max_scroll_x = (lines
            .iter()
            .map(|(line, _)| line.width)
            .max()
            .unwrap_or(px(0.0))
            - visible_width)
            .max(px(0.0));
        let mut scroll_x = editor.scroll_x;
        // A wider face can move an on-screen caret past the right edge.
        // Changing the typeface must not pull a scrolled-away line into view.
        let face = style.font();
        if (reveal_cursor || editor.last_face.as_ref().is_some_and(|old| *old != face))
            && let Some((line, _)) = caret
                .line
                .checked_sub(visible_start)
                .and_then(|index| lines.get(index))
        {
            let caret_x = line.x_for_index(byte_offset_for_column(&line.text, caret.column));
            scroll_x = scroll_x.min(caret_x).max(caret_x - visible_width);
        }
        scroll_x = scroll_x.clamp(px(0.0), max_scroll_x);

        let cursor = if caret.line >= visible_start && caret.line < visible_start + visible_count {
            let line_index = caret.line - visible_start;
            let x = lines
                .get(line_index)
                .map(|(line, _)| line.x_for_index(byte_offset_for_column(&line.text, caret.column)))
                .unwrap_or(px(0.0));
            Some(fill(
                Bounds::new(
                    point(
                        bounds.left() + x - scroll_x,
                        bounds.top() + first_line_y + line_height * line_index,
                    ),
                    size(px(2.0), line_height),
                ),
                theme::accent(),
            ))
        } else {
            None
        };

        let (selection_start, selection_end) = selection.ordered();
        let mut selections = Vec::new();
        if selection_start != selection_end {
            let first = selection_start.line.max(visible_start);
            let last = selection_end
                .line
                .min(visible_start + visible_count.saturating_sub(1));
            for line_number in first..=last {
                let line_index = line_number - visible_start;
                let Some((line, _)) = lines.get(line_index) else {
                    continue;
                };
                let start_column = if line_number == selection_start.line {
                    selection_start.column
                } else {
                    0
                };
                let end_column = if line_number == selection_end.line {
                    selection_end.column
                } else {
                    line.text.chars().count()
                };
                let left = line.x_for_index(byte_offset_for_column(&line.text, start_column));
                let right = line.x_for_index(byte_offset_for_column(&line.text, end_column));
                selections.push(fill(
                    Bounds::new(
                        point(
                            bounds.left() + left - scroll_x,
                            bounds.top() + first_line_y + line_height * line_index,
                        ),
                        size((right - left).max(px(2.0)), line_height),
                    ),
                    theme::code_selection(rgba(0x54d6a244)),
                ));
            }
        }

        let mut error_line_tints = Vec::new();
        let mut error_underlines = Vec::new();
        if !editor.error_lines.is_empty() {
            for (visible_index, (line, y)) in lines.iter().enumerate() {
                let one_based = (visible_start + visible_index + 1) as u32;
                if editor.error_lines.binary_search(&one_based).is_ok() {
                    let top = bounds.top() + *y;
                    error_line_tints.push(fill(
                        Bounds::new(
                            point(bounds.left(), top),
                            size(bounds.size.width, line_height),
                        ),
                        theme::diff_ground(theme::danger(), theme::danger_soft()),
                    ));
                    let underline_height = px(2.0);
                    let underline_width = line.width.max(px(24.0));
                    error_underlines.push(fill(
                        Bounds::new(
                            point(
                                bounds.left() - scroll_x,
                                top + (line_height - underline_height).max(px(0.0)),
                            ),
                            size(underline_width, underline_height),
                        ),
                        theme::danger(),
                    ));
                }
            }
        }

        self.editor.update(cx, |editor, _| {
            editor.buffer.set_scroll_top(scroll_top);
            editor.scroll_x = scroll_x;
            editor.last_face = Some(face);
            editor.max_scroll_x = max_scroll_x;
            editor.reveal_cursor = false;
        });

        EditorPaintState {
            lines,
            visible_start,
            scroll_x,
            line_height,
            cursor,
            selections,
            error_line_tints,
            error_underlines,
            text_bounds: bounds,
            numbers,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let element_bounds = bounds;
        let bounds = state.text_bounds;
        let focus_handle = self.editor.read(cx).focus_handle.clone();
        window.with_content_mask(
            Some(ContentMask {
                bounds: element_bounds,
            }),
            |window| {
                for (number, at) in &state.numbers {
                    let _ = number.paint(*at, state.line_height, window, cx);
                }
            },
        );
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.editor.clone()),
            cx,
        );
        // Native paint primitives need the same viewport as their containing panel.
        // Clip text, selection and caret together so long lines cannot cover the preview.
        window.with_content_mask(Some(ContentMask { bounds }), |window| {
            for tint in state.error_line_tints.drain(..) {
                window.paint_quad(tint);
            }
            for selection in state.selections.drain(..) {
                window.paint_quad(selection);
            }
            for (line, y) in &state.lines {
                let _ = line.paint(
                    point(bounds.left() - state.scroll_x, bounds.top() + *y),
                    state.line_height,
                    window,
                    cx,
                );
            }
            for underline in state.error_underlines.drain(..) {
                window.paint_quad(underline);
            }
            if focus_handle.is_focused(window)
                && let Some(cursor) = state.cursor.take()
            {
                window.paint_quad(cursor);
            }
        });
        self.editor.update(cx, |editor, _| {
            editor.last_bounds = Some(bounds);
            editor.last_lines = std::mem::take(&mut state.lines);
            editor.last_visible_start = state.visible_start;
            editor.last_line_height = state.line_height;
        });
    }
}

/// One line in the colours of its words; what has none keeps the colour of the text.
fn source_runs(
    line: &str,
    colors: &[(Range<usize>, Token)],
    ink: fn(Token) -> Rgba,
    plain: &TextRun,
) -> Vec<TextRun> {
    let mut runs = Vec::with_capacity(colors.len() * 2 + 1);
    let stretch = |len: usize| TextRun {
        len,
        ..plain.clone()
    };
    let mut at = 0;
    for (range, token) in colors {
        if range.start < at
            || range.is_empty()
            || !line.is_char_boundary(range.start)
            || !line.is_char_boundary(range.end)
        {
            continue;
        }
        if range.start > at {
            runs.push(stretch(range.start - at));
        }
        let mut run = stretch(range.len());
        run.color = ink(*token).into();
        if *token == Token::Comment {
            run.font.style = gpui::FontStyle::Italic;
        }
        runs.push(run);
        at = range.end;
    }
    if at < line.len() || runs.is_empty() {
        runs.push(stretch(line.len() - at));
    }
    runs
}

fn byte_offset_for_column(text: &str, column: usize) -> usize {
    text.char_indices()
        .nth(column)
        .map(|(offset, _)| offset)
        .unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use gpui::TestAppContext;

    use super::*;

    struct EditorHarness(Entity<NativeEditor>);

    impl Render for EditorHarness {
        fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
            div()
                .size_full()
                .flex()
                .child(div().w(relative(0.5)).h_full().child(self.0.clone()))
                .child(div().flex_1().h_full().child("Markdown Preview"))
        }
    }

    fn ink(_: Token) -> Rgba {
        theme::accent()
    }

    #[test]
    fn the_runs_of_a_source_line_cover_it_whole() {
        let plain = TextRun {
            len: 0,
            font: gpui::font("Consolas"),
            color: theme::text().into(),
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        for line in ["let x = \"é\"; // note", "plain words", ""] {
            let colors = highlight(Language::Rust, line);
            let runs = source_runs(line, &colors[0], ink, &plain);
            assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), line.len());
        }
        // Stretches that are empty, pass the end or cut a letter are left in the plain colour.
        let odd = [
            (0..0, Token::Text),
            (0..99, Token::Text),
            (1..2, Token::Text),
        ];
        let runs = source_runs("é!", &odd, ink, &plain);
        assert_eq!(runs.iter().map(|run| run.len).sum::<usize>(), 3);
    }

    #[gpui::test]
    fn a_source_view_keeps_its_text_beside_the_line_numbers(cx: &mut TestAppContext) {
        cx.update(register_editor_keybindings);
        let (harness, visual) = cx.add_window_view(|window, cx| {
            let editor = cx.new(NativeEditor::new);
            editor.read(cx).focus_handle.focus(window);
            EditorHarness(editor)
        });
        let editor = harness.read_with(visual, |harness, _| harness.0.clone());
        editor.update(visual, |editor, cx| {
            editor.show_as_source(Language::Rust, ink);
            editor.insert_text("fn a() {}\nfn b() {}", cx);
        });
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            let text = editor.last_bounds.expect("drawn");
            assert_eq!(f32::from(text.left()), SOURCE_GUTTER);
            // A click at the start of the text is at the start of the line.
            assert_eq!(editor.index_for_point(text.origin), Some(0));
        });
    }

    #[gpui::test]
    fn enter_breaks_the_line_of_a_source_view(cx: &mut TestAppContext) {
        cx.update(register_editor_keybindings);
        let (harness, visual) = cx.add_window_view(|window, cx| {
            let editor = cx.new(NativeEditor::new);
            editor.read(cx).focus_handle.focus(window);
            EditorHarness(editor)
        });
        let editor = harness.read_with(visual, |harness, _| harness.0.clone());
        editor.update(visual, |editor, cx| {
            editor.show_as_source(Language::Rust, ink);
            editor.insert_text("ab", cx);
        });
        visual.run_until_parked();
        // As Windows sends it: the key alone, with no character for the input handler.
        visual.simulate_event(gpui::KeyDownEvent {
            keystroke: gpui::Keystroke {
                key: "enter".into(),
                key_char: None,
                modifiers: Default::default(),
            },
            is_held: false,
        });
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| assert_eq!(editor.buffer.text(), "ab\n"));
        // A file of CRLF keeps its ending.
        editor.update(visual, |editor, cx| {
            editor.reset_plain_text("c\r\nd".into(), cx);
        });
        visual.run_until_parked();
        visual.simulate_keystrokes("shift-enter");
        editor.read_with(visual, |editor, _| {
            assert_eq!(editor.buffer.text(), "\r\nc\r\nd");
        });
    }

    #[gpui::test]
    fn long_unicode_lines_remain_accessible_in_a_bounded_editor(cx: &mut TestAppContext) {
        cx.update(register_editor_keybindings);
        let (harness, visual) = cx.add_window_view(|window, cx| {
            let editor = cx.new(NativeEditor::new);
            editor.read(cx).focus_handle.focus(window);
            EditorHarness(editor)
        });
        visual.simulate_resize(size(px(600.0), px(160.0)));
        let editor = harness.read_with(visual, |harness, _| harness.0.clone());
        let text = "A long café 👋 Markdown paragraph. ".repeat(30);
        visual.simulate_input(&text);
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            let bounds = editor.last_bounds.unwrap();
            assert_eq!(editor.buffer.text(), text);
            assert!(editor.scroll_x > px(0.0));
            let (line, _) = &editor.last_lines[0];
            let x = line.x_for_index(line.text.len()) - editor.scroll_x;
            assert!(x >= px(0.0) && x + px(2.0) <= bounds.size.width);
            assert_eq!(
                editor.index_for_point(point(bounds.left() + x, bounds.top() + px(10.0))),
                Some(text.encode_utf16().count())
            );
        });

        visual.simulate_resize(size(px(360.0), px(160.0)));
        visual.run_until_parked();
        visual.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let bounds = editor.last_bounds.unwrap();
                let end = editor.buffer.utf16_len();
                let caret = editor
                    .bounds_for_range(end..end, bounds, window, cx)
                    .unwrap();
                assert!(caret.left() >= bounds.left() && caret.right() <= bounds.right());
                assert!(caret.top() >= bounds.top() && caret.bottom() <= bounds.bottom());
                assert_eq!(caret.size.width, px(2.0));
            });
        });

        visual.simulate_keystrokes("home");
        visual.run_until_parked();
        let bounds = editor.read_with(visual, |editor, _| {
            assert_eq!(editor.scroll_x, px(0.0));
            editor.last_bounds.unwrap()
        });
        visual.simulate_event(ScrollWheelEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), px(-80.0))),
            modifiers: gpui::Modifiers {
                shift: true,
                ..Default::default()
            },
            ..Default::default()
        });
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            assert_eq!(editor.scroll_x, px(80.0));
            assert_eq!(editor.buffer.scroll_top(), 0.0);
        });
        visual.simulate_keystrokes("end");
        visual.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                editor.replace_and_mark_text_in_range(None, "日本語👋", Some(5..5), window, cx);
            });
        });
        visual.run_until_parked();
        visual.update(|window, cx| {
            editor.update(cx, |editor, cx| {
                let bounds = editor.last_bounds.unwrap();
                let range = editor.marked_text_range(window, cx).unwrap();
                let composition = editor.bounds_for_range(range, bounds, window, cx).unwrap();
                assert!(composition.left() >= bounds.left());
                assert!(composition.right() <= bounds.right());
                assert!(composition.size.width > px(0.0));
                assert!(editor.buffer.text().ends_with("日本語👋"));
            });
        });
    }

    #[gpui::test]
    fn fractional_vertical_scroll_keeps_paint_and_unicode_hit_testing_aligned(
        cx: &mut TestAppContext,
    ) {
        let (harness, visual) = cx.add_window_view(|_, cx| {
            let editor = cx.new(NativeEditor::new);
            editor.update(cx, |editor, _| {
                editor.buffer = EditorBuffer::new("first\né👋\nthird\nfourth\nfifth\n", "r1");
            });
            EditorHarness(editor)
        });
        visual.simulate_resize(size(px(400.0), px(60.0)));
        visual.run_until_parked();
        let editor = harness.read_with(visual, |harness, _| harness.0.clone());
        let (bounds, line_height) = editor.read_with(visual, |editor, _| {
            (editor.last_bounds.unwrap(), editor.last_line_height)
        });
        visual.simulate_event(ScrollWheelEvent {
            position: bounds.center(),
            delta: gpui::ScrollDelta::Pixels(point(px(0.0), -line_height / 2.0)),
            ..Default::default()
        });
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            assert_eq!(editor.last_lines[0].1, -line_height / 2.0);
            let (line, y) = &editor.last_lines[1];
            assert_eq!(
                editor.index_for_point(point(
                    bounds.left() + line.x_for_index(line.text.len()),
                    bounds.top() + *y + line_height / 2.0,
                )),
                Some("first\né👋".encode_utf16().count())
            );
        });
    }

    #[gpui::test]
    fn native_editor_owns_a_rope_buffer_and_edit_generation(cx: &mut TestAppContext) {
        let editor = cx.new(NativeEditor::new);
        cx.read(|cx| {
            assert_eq!(editor.read(cx).buffer.text(), "");
            assert_eq!(editor.read(cx).edit_generation(), 0);
        });
    }

    #[gpui::test]
    fn incrementally_tracks_markdown_but_keeps_text_files_plain(cx: &mut TestAppContext) {
        let window = cx.add_window(|_, cx| NativeEditor::new(cx));
        window
            .update(cx, |editor, window, cx| {
                editor
                    .restore_workspace_snapshot(
                        "notes/one.md",
                        EditorSnapshot {
                            text: "# Title\n\nText".into(),
                            revision: "r1".into(),
                            selection: Default::default(),
                            scroll_top: 0.0,
                            dirty: false,
                        },
                    )
                    .unwrap();
                assert_eq!(editor.syntax_snapshot().unwrap().root_kind, "document");
                editor.insert_text(" novo", cx);
                assert!(!editor.syntax_snapshot().unwrap().has_error);

                editor
                    .restore_workspace_snapshot(
                        "notes/one.txt",
                        EditorSnapshot {
                            text: String::new(),
                            revision: "r2".into(),
                            selection: Default::default(),
                            scroll_top: 0.0,
                            dirty: false,
                        },
                    )
                    .unwrap();
                assert!(editor.syntax_snapshot().is_none());

                editor.replace_and_mark_text_in_range(None, "cafe", Some(4..4), window, cx);
                assert_eq!(editor.marked_text_range(window, cx), Some(0..4));
                editor.replace_text_in_range(None, "café", window, cx);
                assert_eq!(editor.buffer.text(), "café");
                editor.buffer.set_selection_utf16(0, 4).unwrap();
                editor.copy(&Copy, window, cx);
            })
            .unwrap();
        assert_eq!(
            cx.read_from_clipboard().and_then(|item| item.text()),
            Some("café".into())
        );

        cx.write_to_clipboard(ClipboardItem::new_string(" 👋".into()));
        window
            .update(cx, |editor, window, cx| {
                editor.buffer.set_selection_utf16(4, 4).unwrap();
                editor.paste(&Paste, window, cx);
                assert_eq!(editor.buffer.text(), "café 👋");
            })
            .unwrap();
    }

    #[gpui::test]
    fn error_lines_dedup_sort_and_paint_cleanly(cx: &mut TestAppContext) {
        let (harness, visual) = cx.add_window_view(|_, cx| {
            let editor = cx.new(NativeEditor::new);
            EditorHarness(editor)
        });
        let editor = harness.read_with(visual, |h, _| h.0.clone());
        visual.update(|_, cx| {
            editor.update(cx, |editor, cx| {
                editor
                    .restore_workspace_snapshot(
                        "observatory/billing.md",
                        EditorSnapshot {
                            text: "line one\nline two error\nline three\nline four error".into(),
                            revision: "r1".into(),
                            selection: Default::default(),
                            scroll_top: 0.0,
                            dirty: false,
                        },
                    )
                    .unwrap();
                editor.set_error_lines(vec![4, 0, 2, 4, 2], cx);
                assert_eq!(editor.error_lines(), &[2, 4]);
            });
        });
        visual.simulate_resize(size(px(640.0), px(200.0)));
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            assert_eq!(editor.error_lines(), &[2, 4]);
            assert!(editor.last_lines.len() >= 4);
        });
        visual.update(|_, cx| {
            editor.update(cx, |editor, cx| editor.set_error_lines(Vec::new(), cx));
        });
        visual.run_until_parked();
        editor.read_with(visual, |editor, _| {
            assert!(editor.error_lines().is_empty());
        });
    }

    #[gpui::test]
    fn appearance_drag_copy_and_ime_follow_logical_source_positions(cx: &mut TestAppContext) {
        use crate::appearance::{
            profiles::{Look, PROFILES},
            service,
        };
        use gpui::Modifiers;
        let _guard = theme::ThemeTestGuard::new();
        let (harness, visual) = cx.add_window_view(|window, cx| {
            let editor = cx.new(NativeEditor::new);
            editor.read(cx).focus_handle.focus(window);
            EditorHarness(editor)
        });
        let editor = harness.read_with(visual, |harness, _| harness.0.clone());
        let selected = "Il1\tO0 rn m çã e\u{301} {} [] () 😀 漢字\r\n\tfn";
        let src = format!("{selected} => result");
        editor.update(visual, |editor, cx| {
            editor.show_as_source(Language::Rust, ink);
            editor.insert_text(&src, cx);
        });
        visual.run_until_parked();
        let len = selected.encode_utf16().count();
        let (start, end) = editor.update_in(visual, |editor, window, cx| {
            let bounds = editor.last_bounds.expect("painted editor");
            let point_at = |editor: &mut NativeEditor,
                            i,
                            cx: &mut Context<NativeEditor>,
                            window: &mut Window| {
                let at = editor
                    .bounds_for_range(i..i, bounds, window, cx)
                    .expect("visible range");
                point(at.left(), at.center().y)
            };
            (
                point_at(editor, 0, cx, window),
                point_at(editor, len, cx, window),
            )
        });
        visual.simulate_mouse_down(end, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_move(start, MouseButton::Left, Modifiers::default());
        visual.simulate_mouse_up(start, MouseButton::Left, Modifiers::default());
        visual.run_until_parked();
        for profile in &PROFILES {
            editor.update(visual, |_, cx| {
                service::show_for_qa(
                    Look {
                        profile,
                        mode: theme::ThemeMode::Dark,
                    },
                    cx,
                )
            });
            visual.run_until_parked();
            editor.update_in(visual, |editor, window, cx| {
                let selection = editor
                    .selected_text_range(false, window, cx)
                    .expect("selection");
                assert!(selection.reversed);
                assert_eq!(selection.range, 0..len);
                assert_eq!(editor.buffer.text(), src);
                editor.copy(&Copy, window, cx);
            });
            assert_eq!(
                visual
                    .read_from_clipboard()
                    .and_then(|item| item.text())
                    .as_deref(),
                Some(selected)
            );
        }
        editor.update_in(visual, |editor, window, cx| {
            editor.replace_and_mark_text_in_range(Some(len..len), "かな", Some(1..1), window, cx);
        });
        let generation = editor.read_with(visual, |editor, _| editor.edit_generation());
        for profile in PROFILES.iter().rev() {
            editor.update(visual, |_, cx| {
                service::show_for_qa(
                    Look {
                        profile,
                        mode: theme::ThemeMode::Light,
                    },
                    cx,
                )
            });
            visual.run_until_parked();
            editor.read_with(visual, |editor, _| {
                assert_eq!(editor.edit_generation(), generation);
                assert_eq!(editor.marked_range, Some(len..len + 2));
                assert_eq!(editor.selection_utf16(), len + 1..len + 1);
                assert_eq!(editor.buffer.text(), format!("{selected}かな => result"));
            });
        }
        editor.update_in(visual, |editor, window, cx| {
            editor.replace_text_in_range(None, "仮名", window, cx);
            assert!(!editor.has_marked_text());
            assert_eq!(editor.buffer.text(), format!("{selected}仮名 => result"));
        });
    }
}
