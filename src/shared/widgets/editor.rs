//! A plain-text editor: line buffer, word wrap, block cursor, mouse
//! selection, Emacs-style editing keys, click-to-position, undo history.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

pub use super::super::text_edit::{Caret, PendingEdit, Selection, StatusRun};

use super::super::clipboard;
use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::super::editor_command::EditorChoice;
use super::super::keys::{KeyFlow, KeyPress};
use super::color_picker::{ColorPicker, PickerAction};
use super::hex_color;
use super::pane::{
    clamp_scroll, draw_pane_frame_written, outline, pane_content, CharWidths, HeaderTail,
};
use super::scroll::reveal_row;
use super::scrollbar::Scrollbar;
use super::style::style;
use super::text_input::{kind_of, ClipAction, EditAction, EditKind, EmacsMap, History};
use super::wrap::{wrap_ranges, BreakRule};
use super::UiMetrics;
use winit::keyboard::NamedKey;

pub use super::pane::Measure;

/// The search prompt and status line, in the words the editor shows.
mod lb {
    pub const SEARCH: &str = "Search";
    pub const SEARCH_BACKWARD: &str = "Search backward";
    pub const NO_MATCHES: &str = "No matches";
    pub const WRAPPED: &str = " (wrapped)";
    pub const HINT_EMACS: &str = "Ctrl-S/R next/previous | Ctrl-G cancel";
    pub const HINT_STANDARD: &str = "Enter next | Shift-Enter previous | Esc close";
    pub const HINT_EMACS_SAVE: &str = "Ctrl-X: Ctrl-S save | Ctrl-G cancel";

    pub fn edited(title: &str) -> String {
        format!("{title} (edited)")
    }

    pub fn search_status(
        direction: &str,
        left: &str,
        right: &str,
        count: &str,
        wrap: &str,
        hint: &str,
    ) -> String {
        format!("{direction}: {left}|{right}  {count}{wrap}\n{hint}")
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum EditorMap {
    #[default]
    Standard,
    Emacs,
}

impl EditorMap {
    pub fn clip_action(self, press: &KeyPress) -> Option<ClipAction> {
        if self == Self::Emacs {
            if press.ctrl && !press.cmd {
                if press.alt { return None; }
                return if press.key_is('y') { Some(ClipAction::Paste) }
                    else if press.key_is('/') || press.key_is('_') {
                        Some(ClipAction::Undo)
                    } else { None };
            }
            return EmacsMap.clip_action(press);
        }
        if press.accel('z') { Some(ClipAction::Undo) }
        else if press.accel('Z') || press.accel('y') { Some(ClipAction::Redo) }
        else if press.accel('c') { Some(ClipAction::Copy) }
        else if press.accel('x') { Some(ClipAction::Cut) }
        else if press.accel('v') { Some(ClipAction::Paste) }
        else { None }
    }

    pub fn action(self, press: &KeyPress) -> Option<EditAction> {
        if self == Self::Emacs {
            if press.ctrl && !press.cmd && !press.alt && press.key_is('v') {
                return Some(EditAction::PageDown);
            }
            return EmacsMap.action(press);
        }
        if press.ctrl && !press.cmd && !press.alt {
            return match press.named() {
                Some(NamedKey::ArrowLeft) => Some(EditAction::WordBackward),
                Some(NamedKey::ArrowRight) => Some(EditAction::WordForward),
                Some(NamedKey::Home) => Some(EditAction::BufferStart),
                Some(NamedKey::End) => Some(EditAction::BufferEnd),
                Some(NamedKey::Backspace) => Some(EditAction::KillBackwardWord),
                _ => None,
            };
        }
        if press.alt {
            return match press.named() {
                Some(NamedKey::ArrowLeft) => Some(EditAction::WordBackward),
                Some(NamedKey::ArrowRight) => Some(EditAction::WordForward),
                Some(NamedKey::Backspace) => Some(EditAction::KillBackwardWord),
                _ => None,
            };
        }
        EmacsMap.action(press)
    }
}

struct SearchPrompt {
    input: super::text_input::TextInput,
    origin: (usize, usize),
    anchor: Option<(usize, usize)>,
    scroll: f64,
    backwards: bool,
    matches: Vec<Selection>,
    current: Option<usize>,
    wrapped: bool,
}

/// What an external editor running behind this view last said of itself:
/// where its carets and selections are, its status line and popup, and the
/// edits it has yet to be told of.
pub struct BackendMirror {
    selections: Option<Vec<Selection>>,
    /// Cursors a child editor owns. Set, they are what is drawn and the
    /// editor's own `row`/`col`/`anchor` go unread; unset, the editor
    /// draws the one cursor its own keys move.
    carets: Option<Vec<Caret>>,
    /// A child editor's status line, drawn along the foot of the text:
    /// Kakoune's mode, or Neovim's `:` line. Unset in the built-in
    /// editor, which has no mode to report.
    status: Option<Vec<StatusRun>>,
    /// The character column in `status` a child editor's prompt cursor
    /// stands on. Set, the keys go to the prompt and not to the buffer.
    status_cursor: Option<usize>,
    /// A child editor's completion menu and the info box beside it,
    /// floating over the text at the cursor. It takes no row from the
    /// text area, so the window the child lays the buffer out in keeps
    /// its size and the view stays where the reader left it.
    popup: Vec<StatusRun>,
    /// The completion menu of a child editor's prompt, floating over the
    /// text on top of the status line at the prompt cursor.
    prompt_menu: Vec<StatusRun>,
    /// The info box a child editor puts by its status line: a command's
    /// help, or the hints for a key. It floats in the corner over the
    /// status line, above the prompt menu where the two would meet.
    prompt_info: Vec<StatusRun>,
    /// An edit the color picker made while a child editor owned the
    /// buffer, waiting to be handed to it.
    pending_edit: Option<PendingEdit>,
    pending_selection: Option<Caret>,
    /// Set when a child editor gave the buffer back. The text is the
    /// reader's, and no cursor stands in it until the editor is typed in
    /// or focused again: the child's cursor was the child's.
    cursor_hidden: bool,
}

pub struct EditorView {

    /// The header, written as given: an editor's bar carries the path of
    /// the file it holds, and a path is the filesystem's word, not the
    /// window's, so its case stands.
    pub title: String,
    /// Set against the right end of the header: the key that saves this
    /// file. It stays out of the title so a long path runs on without
    /// pushing it away.
    pub badge: Option<String>,
    lines: Vec<String>,
    /// Cursor position: line index and character (not byte) column.
    pub row: usize,
    pub col: usize,
    pub scroll: f64,
    pub scrollbar: Scrollbar,
    pub dirty: bool,
    pub map: EditorMap,
    read_only: bool,
    /// Whether the editor holds the keyboard, where it shares its window
    /// with fields that can take it away. None in a window whose typing
    /// has nowhere else to land, which needs no indicator at all.
    focused: Option<bool>,
    /// No title bar; the whole rect is content.
    frameless: bool,
    /// Colors a line as covering, ordered spans; None draws plain text.
    highlighter: Option<Highlighter>,
    /// Buffer lines (0-based) the last save could not parse, drawn with a
    /// red squiggle under them. They stand until the next save marks the
    /// lines again or fresh text replaces the buffer.
    error_lines: Vec<usize>,
    /// Selection anchor (line, char column); the selection runs from here
    /// to the cursor. None (or anchor == cursor) means no selection.
    anchor: Option<(usize, usize)>,
/// True while a mouse drag is extending the selection.
dragging: bool,
/// The color picker a click on a `#rrggbb` token opened, over the
/// token it will write back to. It owns the mouse and the keyboard
/// while it is up.
picker: Option<ColorPicker>,
    /// Set when the cursor was placed before any layout existed; the next
    /// draw scrolls it into view once the pane size is known.
    scroll_to_cursor: bool,
    /// Bumped by every buffer edit; keys the wrap cache.
    revision: u64,
    cache: RefCell<Option<LayoutCache>>,
    history: History<Snapshot>,
    /// What a child editor is searching for, compiled. It draws its own
    /// matches on a screen this pane does not use, so the pane marks
    /// them itself. `None` where nothing is being searched for, or where
    /// the pattern is one this program cannot read.
    search: Option<regex::Regex>,
    prompt: Option<SearchPrompt>,
    last_search: String,
    save_prefix: bool,
    mark_active: bool,
    save_requested: bool,
    backend: BackendMirror,
}

/// The buffer as one undo step: its text, where the cursor was, and
/// whether it stood unsaved — undoing back to the text on disk drops the
/// title's "(edited)" with it.
struct Snapshot {
    lines: Vec<String>,
    row: usize,
    col: usize,
    dirty: bool,
}

/// Colored, ordered spans over one buffer line.
type Spans = Vec<(Range<usize>, Color)>;

/// A wavy underline in the palette's red: short segments alternating
/// between two heights, the mark a line the parser rejected carries.
/// Segments outside `area` are dropped rather than drawn over the frame.
/// Where a child editor's prompt cursor is drawn: its `x`, the status
/// line's baseline, and the character it stands on with that character's
/// weight, none past the end.
struct PromptCursor {
    x: f64,
    baseline: f64,
    under: Option<(char, bool)>,
}

/// A floating box of `rows` in `frame`, outlined over what it covers.
fn draw_popup(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    frame: Rect,
    rows: &[Vec<StatusRun>],
) {
    canvas.fill_rect(frame, style().pane_bg);
    outline(canvas, frame, style().splitter, m.scale);
    let mut baseline = frame.y + (m.row_height - m.line_height) / 2.0 + m.ascent;
    for row in rows {
        if baseline > frame.bottom() {
            break;
        }
        let mut pen = frame.x + m.pad;
        for run in row {
            pen = text.draw_text_weighted(
                canvas,
                &run.text,
                pen,
                baseline,
                m.font_size,
                style().text,
                frame,
                run.bold,
            );
        }
        baseline += m.row_height;
    }
}

fn draw_squiggle(canvas: &mut Canvas, x: f64, y: f64, width: f64, scale: f64, area: Rect) {
    let color = style().error;
    let step = (2.0 * scale).max(1.0);
    let thickness = scale.max(1.0);
    let right = (x + width).min(area.right());
    let mut at = x.max(area.x);
    let mut up = true;
    while at < right {
        let top = if up { y } else { y + step };
        if top >= area.y && top + thickness <= area.bottom() {
            canvas.fill_rect(Rect { x: at, y: top, w: step.min(right - at), h: thickness }, color);
        }
        at += step;
        up = !up;
    }
}

pub type Highlighter = fn(&str) -> Spans;

/// One wrapped visual row: the byte range of a buffer line shown on it.
struct VisualRow {
    line: usize,
    range: Range<usize>,
    /// Character column of `range.start` within the line.
    start_col: usize,
}

/// The buffer wrapped to a width: buffer lines split into visual rows.
struct WrapLayout {
    rows: Vec<VisualRow>,
    /// Index into `rows` of the first visual row of each buffer line, so
    /// `row_of` starts at the line instead of scanning from the top.
    line_starts: Vec<usize>,
}

/// Memoized wrap: rebuilding costs a pass over the whole buffer, which is
/// far too much for a cursor key. Valid while the buffer and the wrap
/// geometry are unchanged.
struct LayoutCache {
    width: f64,
    font_size: f32,
    revision: u64,
    layout: Rc<WrapLayout>,
}

impl WrapLayout {
    fn build(lines: &[String], width: f64, text: &dyn Measure, font_size: f32) -> Self {
        let mut widths = CharWidths::new(text, font_size);
        let mut rows = Vec::new();
        let mut line_starts = Vec::with_capacity(lines.len());
        for (index, line) in lines.iter().enumerate() {
            line_starts.push(rows.len());
            // The ranges tile the line, so each row's starting column is the
            // previous one's plus its length — counting the prefix from the
            // line start instead would make wrapping quadratic.
            let mut start_col = 0;
            for range in wrap_ranges(line, width, &mut widths, BreakRule::Spaces) {
                let chars = line[range.clone()].chars().count();
                rows.push(VisualRow { line: index, range, start_col });
                start_col += chars;
            }
        }
        WrapLayout { rows, line_starts }
    }

    /// The visual row showing byte offset `byte` of buffer line `line`.
    /// A cursor exactly on a wrap boundary belongs to the following row.
    fn row_of(&self, line: usize, byte: usize) -> usize {
        let start = self.line_starts[line];
        let mut last = start;
        for (offset, row) in self.rows[start..].iter().enumerate() {
            if row.line != line {
                break;
            }
            last = start + offset;
            if byte < row.range.end {
                return last;
            }
        }
        last
    }
}

impl EditorView {
    pub fn new(title: String, text: &str) -> Self {
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        EditorView {
            title,
            badge: None,
            lines,
            row: 0,
            col: 0,
            scroll: 0.0,
            scrollbar: Scrollbar::new(),
            dirty: false,
            map: EditorMap::Standard,
            read_only: false,
            focused: None,
            frameless: false,
            highlighter: None,
            error_lines: Vec::new(),
            anchor: None,
            dragging: false,
            picker: None,
            scroll_to_cursor: false,
            revision: 0,
            cache: RefCell::new(None),
            history: History::default(),
            search: None,
            prompt: None,
            last_search: String::new(),
            save_prefix: false,
            mark_active: false,
            backend: BackendMirror {
                selections: None,
                carets: None,
                status: None,
                status_cursor: None,
                popup: Vec::new(),
                prompt_menu: Vec::new(),
                prompt_info: Vec::new(),
                pending_edit: None,
                pending_selection: None,
                cursor_hidden: false,
            },
            save_requested: false,
        }
    }

    pub fn with_bindings(mut self, choice: &EditorChoice) -> Self {
        self.map = if matches!(choice, EditorChoice::Emacs) {
            EditorMap::Emacs
        } else {
            EditorMap::Standard
        };
        self
    }

    pub fn searching(&self) -> bool { self.prompt.is_some() }

    pub fn command_pending(&self) -> bool { self.searching() || self.save_prefix }

    pub fn take_save_request(&mut self) -> bool {
        std::mem::take(&mut self.save_requested)
    }

    fn finish_search(&mut self, cancel: bool) {
        if let Some(prompt) = self.prompt.take() {
            self.last_search = prompt.input.text().to_string();
            if cancel {
                (self.row, self.col) = prompt.origin;
                self.anchor = prompt.anchor;
                self.scroll = prompt.scroll;
                self.scroll_to_cursor = false;
            } else {
                self.anchor = None;
                self.mark_active = false;
            }
        }
        self.search = None;
        self.backend.status = None;
    }

    fn search_status(&mut self) {
        let Some(prompt) = &self.prompt else { return };
        let direction = if prompt.backwards { lb::SEARCH_BACKWARD } else { lb::SEARCH };
        let count = match prompt.current {
            Some(index) => format!("{}/{}", index + 1, prompt.matches.len()),
            None if prompt.input.text().is_empty() => String::new(),
            None => lb::NO_MATCHES.to_string(),
        };
        let wrap = if prompt.wrapped { lb::WRAPPED } else { "" };
        let hint = if self.map == EditorMap::Emacs {
            lb::HINT_EMACS
        } else {
            lb::HINT_STANDARD
        };
        let cursor = prompt.input.cursor();
        let byte = prompt.input.text().char_indices().nth(cursor)
            .map_or(prompt.input.text().len(), |(byte, _)| byte);
        let (left, right) = prompt.input.text().split_at(byte);
        self.backend.status = Some(vec![StatusRun::plain(lb::search_status(
            direction, left, right, &count, wrap, hint,
        ))]);
    }

    fn update_search(&mut self) {
        let Some(prompt) = self.prompt.as_mut() else { return };
        let query = prompt.input.text();
        self.search = if query.is_empty() { None } else {
            regex::RegexBuilder::new(&regex::escape(query))
                .case_insensitive(!query.chars().any(char::is_uppercase))
                .build().ok()
        };
        prompt.matches.clear();
        if let Some(search) = &self.search {
            for (row, line) in self.lines.iter().enumerate() {
                let mut byte = 0;
                let mut col = 0;
                for found in search.find_iter(line) {
                    col += line[byte..found.start()].chars().count();
                    let end = col + found.as_str().chars().count();
                    prompt.matches.push(((row, col), (row, end)));
                    byte = found.end();
                    col = end;
                }
            }
        }
        prompt.current = None;
        prompt.wrapped = false;
        if !prompt.matches.is_empty() {
            let found = if prompt.backwards {
                prompt.matches.iter().rposition(|(start, _)| *start <= prompt.origin)
            } else {
                prompt.matches.iter().position(|(start, _)| *start >= prompt.origin)
            };
            prompt.wrapped = found.is_none();
            prompt.current = Some(found.unwrap_or(if prompt.backwards { prompt.matches.len() - 1 } else { 0 }));
        }
        if let Some(index) = prompt.current {
            let (start, end) = prompt.matches[index];
            self.anchor = Some(start);
            (self.row, self.col) = end;
        } else if query.is_empty() {
            (self.row, self.col) = prompt.origin;
            self.anchor = prompt.anchor;
        }
        self.search_status();
    }

    fn repeat_search(&mut self, backwards: bool) {
        let Some(prompt) = self.prompt.as_mut() else { return };
        prompt.backwards = backwards;
        if let Some(index) = prompt.current {
            let len = prompt.matches.len();
            prompt.wrapped = if backwards { index == 0 } else { index + 1 == len };
            let next = if backwards { (index + len - 1) % len } else { (index + 1) % len };
            prompt.current = Some(next);
            let (start, end) = prompt.matches[next];
            self.anchor = Some(start);
            (self.row, self.col) = end;
        }
        self.search_status();
    }

    fn search_key(&mut self, press: &KeyPress) {
        if press.is_modifier() { return; }
        let emacs = self.map == EditorMap::Emacs;
        if press.ctrl && !press.alt && press.key_is('g') {
            self.finish_search(true);
            return;
        }
        if press.plain() && press.named() == Some(NamedKey::Escape) {
            self.finish_search(emacs);
            return;
        }
        if emacs && press.plain() && press.named() == Some(NamedKey::Enter) {
            self.finish_search(false);
            return;
        }
        if (emacs && press.ctrl && !press.alt && (press.key_is('s') || press.key_is('r')))
            || (press.plain() && matches!(press.named(), Some(NamedKey::Enter | NamedKey::F3)))
            || (press.cmd && press.key_is('g'))
        {
            let backwards = if emacs && press.ctrl { press.key_is('r') } else { press.shift };
            if self.prompt.as_ref().is_some_and(|p| p.input.text().is_empty()) && !self.last_search.is_empty() {
                let prompt = self.prompt.as_mut().unwrap();
                prompt.input.set_text(self.last_search.clone());
                prompt.backwards = backwards;
                self.update_search();
            } else {
                self.repeat_search(backwards);
            }
            return;
        }
        let prompt = self.prompt.as_mut().unwrap();
        let action = prompt.input.key(press);
        if action == super::text_input::TextInputAction::Changed {
            self.update_search();
        } else {
            self.search_status();
        }
    }

    /// The buffer, for editing.
    /// Every mutable reach at the lines goes
    /// through here so the wrap cache cannot outlive its content.
    fn lines_mut(&mut self) -> &mut Vec<String> {
        self.revision += 1;
        &mut self.lines
    }

    /// Opens with the cursor on an empty line at the end of the buffer, so
    /// typing starts a new entry instead of landing in the last comment.
    /// A file that doesn't end in a blank line gets one — saving keeps it,
    /// since `text()`'s trailing newline round-trips through `lines()`.
    pub fn cursor_at_end(mut self) -> Self {
        if !self.lines[self.lines.len() - 1].is_empty() {
            self.lines_mut().push(String::new());
        }
        self.row = self.lines.len() - 1;
        self.col = 0;
        self.scroll_to_cursor = true;
        self
    }

    /// Puts the cursor at the start of line `row`, clamped into the text,
    /// and scrolls it into view.
    pub fn cursor_to_line(&mut self, row: usize) {
        self.row = row.min(self.lines.len() - 1);
        self.col = 0;
        self.anchor = None;
        self.scroll_to_cursor = true;
    }

    /// Puts the cursor on the last line and scrolls it into view — what a
    /// buffer that grows at the end (the debug log) wants after an append.
    pub fn cursor_to_end(&mut self) {
        self.row = self.lines.len() - 1;
        self.col = 0;
        self.anchor = None;
        self.scroll_to_cursor = true;
    }

    /// Puts the cursor and the scroll back where an earlier visit left
    /// them. Text that has shrunk since clamps the cursor into what is
    /// there; the scroll is clamped by the next frame it is drawn in.
    pub fn restore(&mut self, row: usize, col: usize, scroll: f64) {
        self.row = row.min(self.lines.len() - 1);
        self.col = col.min(self.line_chars(self.row));
        self.anchor = None;
        // The remembered scroll is the one that had this cursor on screen;
        // scrolling to the cursor again would move a place the reader left
        // at the edge of the pane.
        self.scroll_to_cursor = false;
        self.scroll = scroll.max(0.0);
    }

    /// Whether the cursor sits on the last line: a reader who has not
    /// scrolled back, and so should be carried along by an append.
    pub fn cursor_at_last_line(&self) -> bool {
        self.row + 1 >= self.lines.len()
    }

    /// How many lines the buffer holds. What a script walking to a line
    /// checks its target against before it starts pressing.
    pub fn line_count(&self) -> usize {
        self.lines.len()
    }

    /// Whether the cursor sits on the topmost wrapped row, where a step up
    /// has nowhere to go inside the text.
    pub fn cursor_at_first_row(&self, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> bool {
        let layout = self.layout(rect, m, text);
        layout.row_of(self.row, self.byte_col(self.row, self.col)) == 0
    }

    /// Whether the cursor sits on the bottommost wrapped row, where a step
    /// down has nowhere to go inside the text.
    pub fn cursor_at_last_row(&self, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> bool {
        let layout = self.layout(rect, m, text);
        layout.row_of(self.row, self.byte_col(self.row, self.col)) + 1 >= layout.rows.len()
    }

    /// Counts up on every change to the text, so whoever holds the editor
    /// can tell an edit from a cursor move without reading the buffer.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    /// Replaces the buffer with file content (external reload). The cursor
    /// clamps into the new text; the buffer reads as saved.
    pub fn set_text(&mut self, text: &str) {
        self.finish_search(false);
        let mut lines: Vec<String> = text.lines().map(String::from).collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        *self.lines_mut() = lines;
        self.row = self.row.min(self.lines.len() - 1);
        self.col = self.col.min(self.line_chars(self.row));
        self.anchor = None;
        self.dragging = false;
        // The token the picker was opened over is gone with the buffer.
        self.picker = None;
        self.dirty = false;
        self.error_lines.clear();
        // The steps described the old content; none of them applies now.
        self.history.clear();
    }

    pub fn read_only(mut self) -> Self {
        self.read_only = true;
        self
    }

    /// Says whether the editor holds the keyboard. Called by the window
    /// that moves a focus across several fields; an editor that is the
    /// only place typing can land never calls it and shows no indicator.
    /// Whether a cursor is drawn at all. A buffer a child editor handed
    /// back shows none until the reader puts one there.
    fn draws_cursor(&self) -> bool {
        !self.read_only && !self.backend.cursor_hidden
    }

    pub fn set_focused(&mut self, focused: bool) {
        if focused {
            self.backend.cursor_hidden = false;
        }
        self.focused = Some(focused);
    }

    /// True where typing would reach the buffer.
    pub fn has_keys(&self) -> bool {
        self.focused != Some(false)
    }

    /// Drops the title bar; the whole rect is content and the title (with
    /// its dirty marker) never shows.
    pub fn frameless(mut self) -> Self {
        self.frameless = true;
        self
    }

    /// Sets the key named at the right end of the header.
    pub fn with_badge(mut self, badge: String) -> Self {
        self.badge = Some(badge);
        self
    }

    pub fn with_highlighter(mut self, highlighter: Highlighter) -> Self {
        self.highlighter = Some(highlighter);
        self
    }

    /// Marks the buffer lines (0-based) a parser rejected, so the reader
    /// sees which lines the error in the title is about. An empty list
    /// clears the marks.
    pub fn set_error_lines(&mut self, lines: Vec<usize>) {
        self.error_lines = lines;
    }

    /// Width text wraps to: the pane minus its horizontal padding.
    fn wrap_width(rect: Rect, m: &UiMetrics) -> f64 {
        (rect.w - 2.0 * m.pad).max(m.pad)
    }

    /// The rect below the title bar — the whole rect when frameless.
    fn content_rect(&self, rect: Rect, m: &UiMetrics) -> Rect {
        if self.frameless { rect } else { pane_content(rect, m) }
    }

    /// The pane content inset by `m.pad` top and bottom: where the rows,
    /// cursor and scrollbar live, matching the horizontal text padding.
    fn text_area(&self, rect: Rect, m: &UiMetrics) -> Rect {
        let content = self.content_rect(rect, m);
        let pad = m.pad.min(content.h / 2.0);
        let full = (content.h - 2.0 * pad).max(0.0);
        // The status line has a row of its own under the text. Taking it
        // out of the area here is what keeps the cursor off it: the same
        // rectangle wraps the text, scrolls it and answers a click.
        let status = (self.status_rows() as f64 * m.row_height).min(full);
        Rect { x: content.x, y: content.y + pad, w: content.w, h: full - status }
    }

    /// Rows the status line takes under the text. None where there is no
    /// child editor, or where it has nothing to say.
    fn status_rows(&self) -> usize {
        let Some(status) = &self.backend.status else { return 0 };
        if status.iter().all(|run| run.text.is_empty()) {
            return 0;
        }
        // A run the editor broke over several lines takes a row for each.
        status.iter().map(|run| run.text.matches('\n').count()).sum::<usize>() + 1
    }

    /// The floating popup split into the rows it draws, one per line
    /// break the child put in it. Empty while nothing is offered.
    fn popup_rows(&self) -> Vec<Vec<StatusRun>> {
        Self::rows_of(&self.backend.popup)
    }

    /// Runs split into the rows they draw, one per line break in them.
    /// Empty when they say nothing.
    fn rows_of(runs: &[StatusRun]) -> Vec<Vec<StatusRun>> {
        if runs.iter().all(|run| run.text.is_empty()) {
            return Vec::new();
        }
        let mut rows: Vec<Vec<StatusRun>> = vec![Vec::new()];
        for run in runs {
            for (index, piece) in run.text.split('\n').enumerate() {
                if index > 0 {
                    rows.push(Vec::new());
                }
                if !piece.is_empty() {
                    let last = rows.last_mut().expect("a row to write into");
                    last.push(StatusRun { text: piece.to_string(), bold: run.bold });
                }
            }
        }
        rows
    }

    /// Where the popup sits: at the cursor, under its row while there is
    /// room below and over it when there is not, clamped inside the text
    /// area. It covers text rather than displacing it, so the rows the
    /// child was given stay the rows it has.
    fn popup_box(
        &self,
        rows: &[Vec<StatusRun>],
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
        layout: &WrapLayout,
    ) -> Option<Rect> {
        let (w, h) = Self::popup_size(rows, area, m, text)?;
        let byte = self.byte_col(self.row, self.col);
        let index = layout.row_of(self.row, byte);
        let prefix = match layout.rows.get(index) {
            Some(row) => {
                let line = &self.lines[row.line];
                let to = byte.clamp(row.range.start, row.range.end);
                text.measure_str(&line[row.range.start..to], m.font_size)
            }
            None => 0.0,
        };
        // The row the cursor is on, in the same coordinates the text is
        // drawn in, so the box follows a scrolled buffer.
        let top = area.y + index as f64 * m.row_height - self.scroll;
        let below = top + m.row_height;
        let y = if below + h <= area.bottom() { below } else { top - h };
        Some(Rect {
            x: (area.x + m.pad + prefix).min(area.right() - w).max(area.x),
            y: y.clamp(area.y, (area.bottom() - h).max(area.y)),
            w,
            h,
        })
    }

    /// The size a box of `rows` takes, inside `area`. `None` for no rows
    /// or no room.
    fn popup_size(
        rows: &[Vec<StatusRun>],
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<(f64, f64)> {
        if rows.is_empty() || area.h <= 0.0 || area.w <= 0.0 {
            return None;
        }
        let widest = rows
            .iter()
            .map(|row| {
                row.iter().map(|run| text.measure_str(&run.text, m.font_size)).sum::<f64>()
            })
            .fold(0.0_f64, f64::max);
        Some(((widest + 2.0 * m.pad).min(area.w), (rows.len() as f64 * m.row_height).min(area.h)))
    }

    /// Where the prompt's menu sits: on top of the status line, its left
    /// edge at the prompt cursor's `x`, clamped inside the text area.
    fn prompt_menu_box(
        rows: &[Vec<StatusRun>],
        area: Rect,
        cursor_x: f64,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<Rect> {
        let (w, h) = Self::popup_size(rows, area, m, text)?;
        Some(Rect {
            x: cursor_x.min(area.right() - w).max(area.x),
            y: (area.bottom() - h).max(area.y),
            w,
            h,
        })
    }

    /// Where the prompt's info box sits: in the right corner on top of
    /// the status line, or on top of `menu` where the two would overlap.
    fn prompt_info_box(
        rows: &[Vec<StatusRun>],
        area: Rect,
        menu: Option<Rect>,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<Rect> {
        let (w, h) = Self::popup_size(rows, area, m, text)?;
        let x = area.right() - w;
        let bottom = match menu {
            Some(menu) if menu.x < x + w && x < menu.right() => menu.y,
            _ => area.bottom(),
        };
        Some(Rect { x, y: (bottom - h).max(area.y), w, h })
    }

    fn layout(&self, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> Rc<WrapLayout> {
        let width = Self::wrap_width(rect, m);
        let mut cache = self.cache.borrow_mut();
        if let Some(cached) = cache.as_ref()
            && cached.width == width
            && cached.font_size == m.font_size
            && cached.revision == self.revision
        {
            return Rc::clone(&cached.layout);
        }
        let layout = Rc::new(WrapLayout::build(&self.lines, width, text, m.font_size));
        *cache = Some(LayoutCache {
            width,
            font_size: m.font_size,
            revision: self.revision,
            layout: Rc::clone(&layout),
        });
        layout
    }

    fn content_height(layout: &WrapLayout, m: &UiMetrics) -> f64 {
        layout.rows.len() as f64 * m.row_height
    }

    /// True when the press landed on the scrollbar (and was handled).
    pub fn scrollbar_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        let view = self.text_area(rect, m);
        let height = Self::content_height(&self.layout(rect, m, text), m);
        self.scrollbar.press(&mut self.scroll, x, y, view, height, m.scale)
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        // The panel hangs from a row on screen, and the scroll moves that
        // row out from under it.
        self.picker = None;
        let view = self.text_area(rect, m);
        let height = Self::content_height(&self.layout(rect, m, text), m);
        self.scrollbar.drag(&mut self.scroll, y, view, height, m.scale);
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    /// The buffer as file content, with a trailing newline.
    pub fn text(&self) -> String {
        let mut text = self.lines.join("\n");
        text.push('\n');
        text
    }

    fn line_chars(&self, row: usize) -> usize {
        self.lines[row].chars().count()
    }

    fn byte_col(&self, row: usize, col: usize) -> usize {
        self.lines[row]
            .char_indices()
            .nth(col)
            .map_or(self.lines[row].len(), |(index, _)| index)
    }

    /// The selection as ordered (start, end) positions, None when empty.
    /// The stretches of one line the search matches, as byte ranges. An
    /// empty match is dropped: it marks nothing and would repeat forever.
    fn matches(&self, line: &str) -> Vec<Range<usize>> {
        let Some(search) = &self.search else { return Vec::new() };
        search
            .find_iter(line)
            .filter(|found| found.start() < found.end())
            .map(|found| found.start()..found.end())
            .collect()
    }

    /// Every cursor to draw: a child editor's, or the editor's own.
    fn carets(&self) -> Vec<Caret> {
        match &self.backend.carets {
            Some(carets) => carets.clone(),
            None => vec![Caret {
                anchor: self.anchor.unwrap_or((self.row, self.col)),
                head: (self.row, self.col),
            }],
        }
    }

    /// Replaces the buffer, the cursors and the status with what a child
    /// editor reports. The text is the child's, so no undo step is kept
    /// and the buffer is never marked edited: the child owns both.
    pub fn set_driven(
        &mut self,
        lines: Vec<String>,
        carets: Vec<Caret>,
        status: Vec<StatusRun>,
        search: &str,
    ) {
        // The editors write their patterns in their own dialects; one
        // this program cannot read marks nothing, which is better than
        // marking the wrong thing.
        if self.last_search != search || self.backend.carets.is_none() {
            self.last_search = search.to_string();
            self.search = (!search.is_empty())
                .then(|| regex::Regex::new(search).ok())
                .flatten();
        }
        let lines = if lines.is_empty() {
            vec![String::new()]
        } else {
            lines
        };
        if *self.lines != lines {
            *self.lines_mut() = lines;
            self.picker = None;
        }
        // The place the scrollbar and the wrapping work from still comes
        // from one cursor; the first is the one Kakoune calls the main.
        let main = carets.first().copied().unwrap_or(Caret::at(0, 0));
        self.row = main.head.0.min(self.lines.len() - 1);
        self.col = main.head.1.min(self.line_chars(self.row));
        self.backend.carets = Some(carets);
        self.backend.status = Some(status);
        self.backend.cursor_hidden = false;
        if !self.dragging {
            self.anchor = None;
        }
        // The file on disk is the child's to write, so the pane has
        // nothing unsaved of its own and keeps no step to undo.
        self.dirty = false;
        self.history.clear();
        self.scroll_to_cursor = true;
    }

    /// The completion menu and info box the child is offering, drawn
    /// floating over the text. An empty list takes the popup down.
    pub fn set_popup(&mut self, popup: Vec<StatusRun>) {
        self.backend.popup = popup;
    }

    /// The child's open prompt: the column in the status line its cursor
    /// stands on, `None` while no prompt is open, and the menu and info
    /// box that stand by the status line. Empty lists take them down.
    pub fn set_prompt(&mut self, cursor: Option<usize>, menu: Vec<StatusRun>, info: Vec<StatusRun>) {
        self.backend.status_cursor = cursor;
        self.backend.prompt_menu = menu;
        self.backend.prompt_info = info;
    }

    /// Whether typing lands in the buffer: the editor has the keys and
    /// no child editor's prompt has taken them.
    fn buffer_has_keys(&self) -> bool {
        self.has_keys() && self.backend.status_cursor.is_none()
    }

    /// Gives the buffer back to the editor's own keys, keeping the text a
    /// child editor left in it. The cursor stays where the child's was.
    pub fn release(&mut self) {
        self.backend.selections = None;
        self.backend.popup.clear();
        self.set_prompt(None, Vec::new(), Vec::new());
        self.finish_search(false);
        self.backend.carets = None;
        self.backend.status = None;
        self.search = None;
        self.anchor = None;
        self.backend.cursor_hidden = true;
        // The text is the reader's now, and there is no earlier state of
        // it here to go back to.
        self.history.clear();
    }

    fn selection(&self) -> Option<Selection> {
        let anchor = self.anchor?;
        let cursor = (self.row, self.col);
        match anchor.cmp(&cursor) {
            std::cmp::Ordering::Less => Some((anchor, cursor)),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some((cursor, anchor)),
        }
    }

    /// Selects the whole buffer, cursor at its end. False when there is
    /// no text to select. The view stays where it is: what Cmd-A is
    /// followed by is Cmd-C, not reading.
    pub fn select_all(&mut self) -> bool {
        let last = self.lines.len() - 1;
        if last == 0 && self.lines[0].is_empty() {
            return false;
        }
        self.anchor = Some((0, 0));
        self.row = last;
        self.col = self.line_chars(last);
        true
    }

    /// The selected text, with newlines between spanned lines.
    pub fn selected_text(&self) -> Option<String> {
        let ((start_row, start_col), (end_row, end_col)) = self.selection()?;
        let start_byte = self.byte_col(start_row, start_col);
        let end_byte = self.byte_col(end_row, end_col);
        if start_row == end_row {
            return Some(self.lines[start_row][start_byte..end_byte].to_string());
        }
        let mut out = self.lines[start_row][start_byte..].to_string();
        for line in &self.lines[start_row + 1..end_row] {
            out.push('\n');
            out.push_str(line);
        }
        out.push('\n');
        out.push_str(&self.lines[end_row][..end_byte]);
        Some(out)
    }

    /// Removes the selected text; false when there is no selection.
    fn delete_selection(&mut self) -> bool {
        let Some(((start_row, start_col), (end_row, end_col))) = self.selection() else {
            return false;
        };
        let start_byte = self.byte_col(start_row, start_col);
        let end_byte = self.byte_col(end_row, end_col);
        if start_row == end_row {
            self.lines_mut()[start_row].replace_range(start_byte..end_byte, "");
        } else {
            let tail = self.lines[end_row][end_byte..].to_string();
            let lines = self.lines_mut();
            lines[start_row].truncate(start_byte);
            lines[start_row].push_str(&tail);
            lines.drain(start_row + 1..=end_row);
        }
        self.row = start_row;
        self.col = start_col;
        self.anchor = None;
        self.dirty = true;
        true
    }

    /// Rewrites `bytes` of line `row` as `with`, as one undoable step.
    /// A cursor on that line past the span keeps its place in the text
    /// after it; one inside the span lands at the end of what replaced
    /// it. False where `row` or `bytes` is not in the buffer.
    pub fn replace_span(&mut self, row: usize, bytes: Range<usize>, with: &str) -> bool {
        if self.read_only {
            return false;
        }
        let Some(line) = self.lines.get(row) else { return false };
        if bytes.end > line.len()
            || bytes.start > bytes.end
            || !line.is_char_boundary(bytes.start)
            || !line.is_char_boundary(bytes.end)
        {
            return false;
        }
        let revision = self.revision;
        let before = self.undo_point(EditKind::Other);
        let cursor_byte = self.byte_col(self.row, self.col);
        self.anchor = None;
        self.lines_mut()[row].replace_range(bytes.clone(), with);
        if self.row == row && cursor_byte >= bytes.start {
            let moved = if cursor_byte >= bytes.end {
                cursor_byte - bytes.end + bytes.start + with.len()
            } else {
                bytes.start + with.len()
            };
            self.col = self.lines[row][..moved].chars().count();
        }
        self.dirty = true;
        self.commit(before, EditKind::Other, revision);
        true
    }

    fn insert_str(&mut self, text: &str) {
        let at = self.byte_col(self.row, self.col);
        let row = self.row;
        self.lines_mut()[row].insert_str(at, text);
        self.col += text.chars().count();
        self.dirty = true;
    }

    fn break_line(&mut self) {
        let at = self.byte_col(self.row, self.col);
        let row = self.row;
        let tail = self.lines_mut()[row].split_off(at);
        self.row += 1;
        self.col = 0;
        let row = self.row;
        self.lines_mut().insert(row, tail);
        self.dirty = true;
    }

    /// Inserts clipboard text at the cursor, replacing any selection.
    /// Newlines break lines like Enter, tabs become the editor's two-space
    /// indent, and other control characters are dropped.
    pub fn paste(
        &mut self,
        pasted: &str,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> KeyFlow {
        if self.read_only {
            return KeyFlow::Pass;
        }
        // A paste undoes on its own, however much typing preceded it.
        let revision = self.revision;
        let before = self.undo_point(EditKind::Other);
        let mut inserted = self.delete_selection();
        for (index, segment) in pasted.split('\n').enumerate() {
            if index > 0 {
                self.break_line();
                inserted = true;
            }
            let printable: String = segment
                .replace('\t', "  ")
                .chars()
                .filter(|c| !c.is_control())
                .collect();
            if !printable.is_empty() {
                self.insert_str(&printable);
                inserted = true;
            }
        }
        self.commit(before, EditKind::Other, revision);
        if !inserted {
            return KeyFlow::Pass;
        }
        self.scroll_cursor_into_view(rect, m, text);
        KeyFlow::Handled
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot { lines: self.lines.clone(), row: self.row, col: self.col, dirty: self.dirty }
    }

    /// The copy an edit of this kind needs to be undoable — none for a
    /// cursor move, and none inside a run already open, whose first
    /// snapshot covers the whole run. Asked before the edit, so a key
    /// that only moves the cursor never copies the buffer.
    fn undo_point(&self, kind: EditKind) -> Option<Snapshot> {
        self.history.opens_step(kind).then(|| self.snapshot())
    }

    /// Files an edit that has been applied; `revision` is what it was
    /// before. An edit that left the buffer alone records nothing and
    /// ends the run in progress, so typing after a cursor key undoes
    /// separately from typing before it.
    fn commit(&mut self, before: Option<Snapshot>, kind: EditKind, revision: u64) {
        if self.revision == revision {
            self.history.end_run();
            return;
        }
        self.history.record(before, kind);
    }

    /// Steps back (or forward) through the edit history, scrolling to
    /// the cursor the step was taken at. Pass when there is nothing left
    /// in that direction, or the editor takes no edits at all.
    fn step(
        &mut self,
        forward: bool,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> KeyFlow {
        if self.read_only {
            return KeyFlow::Pass;
        }
        let current = self.snapshot();
        let Some(snapshot) = self.history.step(forward, current) else {
            return KeyFlow::Pass;
        };
        *self.lines_mut() = snapshot.lines;
        self.row = snapshot.row;
        self.col = snapshot.col;
        self.dirty = snapshot.dirty;
        self.anchor = None;
        self.dragging = false;
        self.scroll_cursor_into_view(rect, m, text);
        KeyFlow::Handled
    }

    /// Takes back the last edit, or the last run of typing.
    pub fn undo(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> KeyFlow {
        self.step(false, rect, m, text)
    }

    pub fn redo(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) -> KeyFlow {
        self.step(true, rect, m, text)
    }

    /// Start of the word before the cursor on the current line.
    fn word_start(&self) -> usize {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut start = self.col;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        start
    }

    /// End of the word after the cursor on the current line.
    fn word_end(&self) -> usize {
        let chars: Vec<char> = self.lines[self.row].chars().collect();
        let mut end = self.col;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        end
    }

    /// Applies one editing action; false means the editor declines it.
    fn apply(&mut self, action: EditAction) -> bool {
        match action {
            EditAction::Start => self.col = 0,
            EditAction::End => self.col = self.line_chars(self.row),
            EditAction::BufferStart => {
                self.row = 0;
                self.col = 0;
            }
            EditAction::BufferEnd => {
                self.row = self.lines.len() - 1;
                self.col = self.line_chars(self.row);
            }
            EditAction::Backward => {
                if self.col > 0 {
                    self.col -= 1;
                } else if self.row > 0 {
                    self.row -= 1;
                    self.col = self.line_chars(self.row);
                }
            }
            EditAction::Forward => {
                if self.col < self.line_chars(self.row) {
                    self.col += 1;
                } else if self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
            }
            // Up/Down and the pages move by visual row and are handled in
            // `key`, where the wrap layout is available.
            EditAction::Up
            | EditAction::Down
            | EditAction::PageUp
            | EditAction::PageDown => return false,
            EditAction::WordBackward => {
                if self.col == 0 && self.row > 0 {
                    self.row -= 1;
                    self.col = self.line_chars(self.row);
                }
                self.col = self.word_start();
            }
            EditAction::WordForward => {
                if self.col == self.line_chars(self.row) && self.row + 1 < self.lines.len() {
                    self.row += 1;
                    self.col = 0;
                }
                self.col = self.word_end();
            }
            EditAction::Backspace => {
                if self.col > 0 {
                    let at = self.byte_col(self.row, self.col - 1);
                    let row = self.row;
                    self.lines_mut()[row].remove(at);
                    self.col -= 1;
                } else if self.row > 0 {
                    let row = self.row;
                    let tail = self.lines_mut().remove(row);
                    self.row -= 1;
                    self.col = self.line_chars(self.row);
                    let row = self.row;
                    self.lines_mut()[row].push_str(&tail);
                }
                self.dirty = true;
            }
            EditAction::Delete => {
                if self.col < self.line_chars(self.row) {
                    let at = self.byte_col(self.row, self.col);
                    let row = self.row;
                    self.lines_mut()[row].remove(at);
                } else if self.row + 1 < self.lines.len() {
                    let row = self.row;
                    let tail = self.lines_mut().remove(row + 1);
                    self.lines_mut()[row].push_str(&tail);
                }
                self.dirty = true;
            }
            EditAction::KillBackwardWord => {
                if self.col == 0 {
                    return self.apply(EditAction::Backspace);
                }
                let range =
                    self.byte_col(self.row, self.word_start())..self.byte_col(self.row, self.col);
                self.col = self.word_start();
                let row = self.row;
                clipboard::write_text(&self.lines[row][range.clone()]);
                self.lines_mut()[row].replace_range(range, "");
                self.dirty = true;
            }
            EditAction::KillToStart => {
                if self.col > 0 {
                    let at = self.byte_col(self.row, self.col);
                    let row = self.row;
                    clipboard::write_text(&self.lines[row][..at]);
                    self.lines_mut()[row].replace_range(..at, "");
                    self.col = 0;
                    self.dirty = true;
                }
            }
            EditAction::KillToEnd => {
                if self.col == self.line_chars(self.row) {
                    // Emacs-style: C-k at end of line joins the next line.
                    return self.apply(EditAction::Delete);
                }
                let at = self.byte_col(self.row, self.col);
                let row = self.row;
                clipboard::write_text(&self.lines[row][at..]);
                self.lines_mut()[row].truncate(at);
                self.dirty = true;
            }
        }
        true
    }

    /// Moves the cursor `rows` visual rows up or down, keeping its
    /// character offset within the row.
    fn vertical_move(
        &mut self,
        down: bool,
        rows: usize,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) {
        let layout = self.layout(rect, m, text);
        let index = layout.row_of(self.row, self.byte_col(self.row, self.col));
        let target = if down {
            (index + rows).min(layout.rows.len() - 1)
        } else {
            index.saturating_sub(rows)
        };
        if target == index {
            return;
        }
        let offset = self.col - layout.rows[index].start_col;
        let row = &layout.rows[target];
        let row_chars = self.lines[row.line][row.range.clone()].chars().count();
        self.row = row.line;
        self.col = row.start_col + offset.min(row_chars);
    }

    /// Visual rows a page moves: what the pane shows, less one row kept
    /// as context across the jump.
    fn page_rows(&self, rect: Rect, m: &UiMetrics) -> usize {
        let visible = (self.text_area(rect, m).h / m.row_height).floor().max(1.0) as usize;
        visible.saturating_sub(1).max(1)
    }

    /// Moves the cursor a page up or down, taking the view with it so the
    /// cursor stays where it sat on screen.
    fn page_move(&mut self, down: bool, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let rows = self.page_rows(rect, m);
        let height = Self::content_height(&self.layout(rect, m, text), m);
        let step = rows as f64 * m.row_height;
        let scroll = if down { self.scroll + step } else { self.scroll - step };
        self.scroll = clamp_scroll(scroll, height, self.text_area(rect, m).h);
        self.vertical_move(down, rows, rect, m, text);
    }

    /// Answers a clipboard or history chord. Copy and cut work on the
    /// selection, so a view with none has nothing to give; a read-only
    /// view still copies, and declines the rest.
    fn clip(
        &mut self,
        action: ClipAction,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> KeyFlow {
        match action {
            ClipAction::Copy => {
                let Some(selected) = self.selected_text() else { return KeyFlow::Pass };
                clipboard::write_text(&selected);
                KeyFlow::Pass
            }
            ClipAction::Cut => {
                if self.read_only {
                    return KeyFlow::Pass;
                }
                let Some(selected) = self.selected_text() else { return KeyFlow::Pass };
                clipboard::write_text(&selected);
                let revision = self.revision;
                let before = self.undo_point(EditKind::Other);
                self.delete_selection();
                self.commit(before, EditKind::Other, revision);
                self.scroll_cursor_into_view(rect, m, text);
                KeyFlow::Handled
            }
            ClipAction::Paste => {
                let Some(pasted) = clipboard::read_text() else { return KeyFlow::Pass };
                self.paste(&pasted, rect, m, text)
            }
            ClipAction::Undo => self.undo(rect, m, text),
            ClipAction::Redo => self.redo(rect, m, text),
        }
    }

    pub fn key(
        &mut self,
        press: &KeyPress,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> KeyFlow {
        if self.picker.is_some() {
            return self.picker_key(press, rect, m, text);
        }
        if self.prompt.is_some() {
            self.search_key(press);
            if self.prompt.is_some() { self.scroll_cursor_into_view(rect, m, text); }
            return KeyFlow::Handled;
        }
        let emacs = self.map == EditorMap::Emacs;
        if emacs && press.ctrl && !press.cmd && !press.alt && press.named() == Some(NamedKey::Space) {
            self.mark_active = true;
            self.anchor = Some((self.row, self.col));
            return KeyFlow::Handled;
        }
        if emacs && press.ctrl && !press.cmd && !press.alt && press.key_is('g') {
            self.mark_active = false;
            self.anchor = None;
            self.save_prefix = false;
            self.backend.status = None;
            return KeyFlow::Handled;
        }
        if self.save_prefix {

            if press.is_modifier() { return KeyFlow::Handled; }
            self.save_prefix = false;
            self.backend.status = None;
            if press.ctrl && !press.alt && press.key_is('s') {
                self.save_requested = !self.read_only;
            }
            return KeyFlow::Handled;
        }
        if emacs && press.ctrl && !press.cmd && !press.alt && press.key_is('x') {
            self.save_prefix = true;
            self.backend.status = Some(vec![StatusRun::plain(lb::HINT_EMACS_SAVE)]);
            return KeyFlow::Handled;
        }
        if !self.read_only && press.accel('s') && (press.cmd || !emacs) {
            self.save_requested = true;
            return KeyFlow::Handled;
        }
        let start_search = (press.cmd && !press.alt && press.key_is('f'))
            || (press.ctrl && !press.alt && !press.cmd &&
                if emacs && !self.read_only {
                    press.key_is('s') || press.key_is('r')
                } else {
                    // Ctrl-F searches a read-only view whatever the map
                    // says: nothing is typed there, so walking a character
                    // at a time has no claim on the key, and the
                    // documentation windows name it in their title bar.
                    press.key_is('f')
                        || (emacs && (press.key_is('s') || press.key_is('r')))
                });
        if start_search {
            self.prompt = Some(SearchPrompt {
                input: super::text_input::TextInput::new(String::new()),
                origin: (self.row, self.col), anchor: self.anchor, scroll: self.scroll,
                backwards: (emacs && press.key_is('r')) || press.shift,
                matches: Vec::new(), current: None, wrapped: false,
            });
            self.update_search();
            return KeyFlow::Handled;
        }
        if press.accel('a') && (press.cmd || !emacs) {
            self.select_all();
            return KeyFlow::Handled;
        }
        if let Some(action) = self.map.clip_action(press) {

            return self.clip(action, rect, m, text);
        }
        if press.cmd {
            return KeyFlow::Pass;
        }
        let action = self.map.action(press);
        // A read-only view is still read: the cursor walks it and the
        // page keys page it, and every press that would change the text
        // is declined.
        if self.read_only && action.is_none_or(|action| kind_of(action) != EditKind::Motion) {
            return KeyFlow::Pass;
        }
        let selection_start = self.anchor.unwrap_or((self.row, self.col));
        let extending = (self.mark_active || (press.shift && !press.alt))
            && action.is_some_and(|a| kind_of(a) == EditKind::Motion);
        let kind = self.edit_kind(press, action);
        let revision = self.revision;
        let before = self.undo_point(kind);
        if let Some(action) = action {
            match action {
                EditAction::Up | EditAction::Down => {
                    self.anchor = None;
                    self.vertical_move(action == EditAction::Down, 1, rect, m, text);
                }
                EditAction::PageUp | EditAction::PageDown => {
                    self.anchor = None;
                    self.page_move(action == EditAction::PageDown, rect, m, text);
                }
                // C-w over a selection is the cut it is in Emacs; with
                // no selection it kills the word behind the cursor.
                EditAction::KillBackwardWord if self.selection().is_some() => {
                    if let Some(selected) = self.selected_text() {
                        clipboard::write_text(&selected);
                    }
                    self.delete_selection();
                }
                // Backspace/Delete over a selection remove just the
                // selection; other actions drop it and apply as usual.
                EditAction::Backspace | EditAction::Delete if self.selection().is_some() => {
                    self.delete_selection();
                }
                _ => {
                    self.anchor = None;
                    if !self.apply(action) {
                        return KeyFlow::Pass;
                    }
                }
            }
        } else if press.ctrl {
            return KeyFlow::Pass;
        } else {
            match press.named() {
                Some(NamedKey::Enter) => {
                    self.delete_selection();
                    self.break_line();
                }
                Some(NamedKey::Space) => {
                    self.delete_selection();
                    self.insert_str(" ");
                }
                Some(NamedKey::Tab) => {
                    self.delete_selection();
                    self.insert_str("  ");
                }
                _ => {
                    let Some(typed) = press.text else { return KeyFlow::Pass };
                    let printable: String =
                        typed.chars().filter(|c| !c.is_control()).collect();
                    if printable.is_empty() {
                        return KeyFlow::Pass;
                    }
                    self.delete_selection();
                    self.insert_str(&printable);
                }
            }
        }
        if extending { self.anchor = Some(selection_start); }
        if self.revision != revision { self.mark_active = false; }
        self.commit(before, kind, revision);
        self.scroll_cursor_into_view(rect, m, text);
        KeyFlow::Handled
    }

    /// How the press will join the history, decided before it is
    /// applied. Anything that removes a selection, and a newline, is a
    /// step of its own: those are the edits worth landing on.
    fn edit_kind(&self, press: &KeyPress, action: Option<EditAction>) -> EditKind {
        let selected = self.selection().is_some();
        match action {
            Some(action) => match kind_of(action) {
                EditKind::Delete if selected => EditKind::Other,
                kind => kind,
            },
            None if press.named() == Some(NamedKey::Enter) => EditKind::Other,
            None if selected => EditKind::Other,
            None => EditKind::Insert,
        }
    }

    /// The buffer position nearest a point, on the wrapped layout.
    fn position_at(
        &self,
        x: f64,
        y: f64,
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
        layout: &WrapLayout,
    ) -> (usize, usize) {
        let index = ((y - area.y + self.scroll) / m.row_height).floor().max(0.0);
        let row = &layout.rows[(index as usize).min(layout.rows.len() - 1)];
        let line = &self.lines[row.line];
        let target = x - (area.x + m.pad);
        let mut reach = 0.0;
        let mut col = row.start_col;
        for c in line[row.range.clone()].chars() {
            let width = text.measure_str(c.encode_utf8(&mut [0; 4]), m.font_size);
            if target < reach + width / 2.0 {
                break;
            }
            reach += width;
            col += 1;
        }
        (row.line, col)
    }

    /// The child editor's grid size in the available text area.
    pub fn backend_dimensions(
        &self,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> (usize, usize) {
        let area = self.text_area(rect, m);
        (
            (area.h / m.row_height).floor().max(2.0) as usize,
            (Self::wrap_width(rect, m) / text.measure_str("M", m.font_size).max(1.0))
                .floor()
                .max(10.0) as usize,
        )
    }

    fn queue_selection(&mut self) {
        if self.backend.carets.is_some() {
            let caret = Caret {
                anchor: self.anchor.unwrap_or((self.row, self.col)),
                head: (self.row, self.col),
            };
            self.backend.pending_selection = Some(caret);
        }
    }

    pub fn set_backend_selections(&mut self, spans: Option<Vec<Selection>>) {
        self.backend.selections = spans;
    }

    pub fn take_selection(&mut self) -> Option<Caret> {
        self.backend.pending_selection.take()
    }

    /// Moves the cursor to the nearest character boundary and starts a selection.
    /// Returns true when the click was in the text area.
    pub fn click(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        if self.picker.is_some() {
            return self.picker_click(x, y, rect, m, text);
        }
        if !self.content_rect(rect, m).contains(x, y) {
            return false;
        }
        let area = self.text_area(rect, m);
        let layout = self.layout(rect, m, text);
        // A press on a color opens the picker over it rather than
        // dropping the cursor among its digits.
        if !self.read_only && self.open_picker(x, y, area, m, text, &layout) {
            return true;
        }
        let (row, col) = self.position_at(x, y, area, m, text, &layout);
        self.row = row;
        self.col = col;
        self.anchor = Some((row, col));
        self.dragging = true;
        self.queue_selection();
        // Typing after a click is a new step, like typing after a
        // cursor key.
        self.history.end_run();
        true
    }

    /// Extends the selection to the pointer during a drag. True when the
    /// cursor moved (and a redraw is needed).
    /// True while a press is extending this editor's own selection, so the
    /// window leaves the drag to it.
    pub fn selecting(&self) -> bool {
        self.dragging || self.picker.as_ref().is_some_and(ColorPicker::dragging)
    }

    pub fn drag_to(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        if self.picker.is_some() {
            return self.picker_drag(x, y, rect, m, text);
        }
        if !self.dragging {
            return false;
        }
        let layout = self.layout(rect, m, text);
        let (row, col) = self.position_at(x, y, self.text_area(rect, m), m, text, &layout);
        if (row, col) == (self.row, self.col) {
            return false;
        }
        self.row = row;
        self.col = col;
        self.queue_selection();
        true
    }

    pub fn mouse_released(&mut self) {
        self.dragging = false;
        if let Some(picker) = &mut self.picker {
            picker.mouse_released();
        }
    }

    // ---- the color picker over a `#rrggbb` token ----------------------

    /// The byte the pointer is over: the character whose cell the point
    /// falls in, rather than the boundary nearest it, which is what
    /// deciding whether a press landed *on* a token needs.
    fn cell_at(
        &self,
        x: f64,
        y: f64,
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
        layout: &WrapLayout,
    ) -> Option<(usize, usize)> {
        let index = ((y - area.y + self.scroll) / m.row_height).floor();
        if index < 0.0 {
            return None;
        }
        let row = layout.rows.get(index as usize)?;
        let line = &self.lines[row.line];
        let target = x - (area.x + m.pad);
        if target < 0.0 {
            return None;
        }
        let mut reach = 0.0;
        for (offset, character) in line[row.range.clone()].char_indices() {
            let width = text.measure_str(character.encode_utf8(&mut [0; 4]), m.font_size);
            if target < reach + width {
                return Some((row.line, row.range.start + offset));
            }
            reach += width;
        }
        None
    }

    /// Opens the picker when the press landed on a color. The panel hangs
    /// from the row under the token, so the token it is about stays in
    /// view above it.
    fn open_picker(
        &mut self,
        x: f64,
        y: f64,
        area: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
        layout: &WrapLayout,
    ) -> bool {
        // Only a highlighted buffer spells colors. A plain one — a message
        // body — is free to write a `#ff0000` that means nothing, and a
        // read-only one has no place to put the color the picker returns.
        if self.highlighter.is_none() || self.read_only {
            return false;
        }
        let Some((row, byte)) = self.cell_at(x, y, area, m, text, layout) else {
            return false;
        };
        let line = &self.lines[row];
        let Some((range, color)) = hex_color::token_at(line, byte) else {
            return false;
        };
        let index = layout.row_of(row, range.start);
        let left = area.x
            + m.pad
            + text.measure_str(&line[layout.rows[index].range.start..range.start], m.font_size);
        let below = area.y + (index as f64 + 1.0) * m.row_height - self.scroll;
        // A file that writes its colors in capitals gets a capital answer.
        let uppercase =
            line[range.start + 1..range.end].chars().any(|c| c.is_ascii_uppercase());
        self.picker =
            Some(ColorPicker::new(row, range, color, (left, below)).uppercase(uppercase));
        // Typing after the panel closes is a new step, like typing after
        // a cursor key.
        self.history.end_run();
        true
    }

    /// Writes the picked color back over its token, as one undo step.
    fn take_picked(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let Some(picker) = self.picker.take() else { return };
        let token = picker.token();
        let (row, range) = (picker.row, picker.range);
        // Nothing can have edited the buffer under an open panel, which
        // owns the keyboard while it is up; a token that is no longer
        // there is still left alone rather than written over blindly.
        if self.lines.get(row).is_none_or(|line| {
            line.len() < range.end || hex_color::token_at(line, range.start).is_none()
        }) {
            return;
        }
        // A child editor's buffer is the child's to change. The edit is
        // put where the pane can hand it over; writing it here would last
        // until the child's next report and no longer.
        if self.backend.carets.is_some() {
            self.backend.pending_edit =
                Some(PendingEdit { row, bytes: range, text: token });
            return;
        }
        let revision = self.revision;
        let before = self.undo_point(EditKind::Other);
        self.lines_mut()[row].replace_range(range.clone(), &token);
        self.row = row;
        self.col = self.lines[row][..range.start + token.len()].chars().count();
        self.anchor = None;
        self.dirty = true;
        self.commit(before, EditKind::Other, revision);
        self.scroll_cursor_into_view(rect, m, text);
    }

    /// Closes an open picker, leaving the token as it was. True when there
    /// was one: the window's Escape asks this before taking the press as
    /// "close the editor".
    pub fn close_picker(&mut self) -> bool {
        self.picker.take().is_some()
    }

    /// Whether a panel is standing over the text. It owns the keyboard
    /// while it is up, so a child editor behind the pane is not given
    /// the keys that work it.
    pub fn panel_open(&self) -> bool {
        self.picker.is_some()
    }

    /// The edit a panel made, for the child editor that owns the buffer.
    pub fn take_edit(&mut self) -> Option<PendingEdit> {
        self.backend.pending_edit.take()
    }

    #[cfg(test)]
    fn picker_open(&self) -> bool {
        self.picker.is_some()
    }

    fn picker_click(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        let area = self.text_area(rect, m);
        let action = match &mut self.picker {
            Some(picker) => picker.click(x, y, area, m, text),
            None => return false,
        };
        match action {
            PickerAction::Commit(_) => self.take_picked(rect, m, text),
            PickerAction::Cancel => self.picker = None,
            PickerAction::Changed | PickerAction::Pass => {}
        }
        true
    }

    fn picker_drag(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        let area = self.text_area(rect, m);
        match &mut self.picker {
            Some(picker) => picker.drag_to(x, y, area, m, text),
            None => false,
        }
    }

    fn picker_key(
        &mut self,
        press: &KeyPress,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> KeyFlow {
        // The window's own accelerators still reach it, so Cmd-S saves the
        // file the panel is standing over.
        if press.cmd {
            return KeyFlow::Pass;
        }
        let action = match &mut self.picker {
            Some(picker) => picker.key(press),
            None => return KeyFlow::Pass,
        };
        match action {
            PickerAction::Commit(_) => self.take_picked(rect, m, text),
            PickerAction::Cancel => self.picker = None,
            // What the panel does not want is swallowed all the same: it
            // is modal over the text, and a stray key must not edit what
            // is behind it.
            PickerAction::Changed | PickerAction::Pass => {}
        }
        KeyFlow::Handled
    }


    fn scroll_cursor_into_view(&mut self, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let layout = self.layout(rect, m, text);
        let index = layout.row_of(self.row, self.byte_col(self.row, self.col));
        let view = self.text_area(rect, m).h;
        self.scroll = reveal_row(self.scroll, index, m.row_height, view);
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) {
        if self.frameless {
            canvas.fill_rect(rect, style().pane_bg);
        } else {
            let title =
                if self.dirty { lb::edited(&self.title) } else { self.title.clone() };
            draw_pane_frame_written(
                canvas,
                text,
                m,
                rect,
                &title,
                HeaderTail::badge(self.badge.as_deref()),
                style().pane_bg,
            );
        }
        let area = self.text_area(rect, m);
        if self.scroll_to_cursor {
            self.scroll_to_cursor = false;
            self.scroll_cursor_into_view(rect, m, text);
        }
        let layout = self.layout(rect, m, text);
        let height = Self::content_height(&layout, m);
        self.scroll = clamp_scroll(self.scroll, height, area.h);
        let x = area.x + m.pad;
        let carets = self.carets();
        // Each caret as the draw loop wants it: the span it fills, and the
        // visual row and byte its block is drawn on.
        let drawn: Vec<(Option<Selection>, usize, usize)> = carets
            .iter()
            .map(|caret| {
                let row = caret.head.0.min(self.lines.len() - 1);
                let byte = self.byte_col(row, caret.head.1);
                (caret.span(), layout.row_of(row, byte), byte)
            })
            .collect();
        let selected_spans = self.backend.selections.clone().unwrap_or_else(|| drawn.iter().filter_map(|(span, _, _)| *span).collect());
        // Rows are a uniform height, so the first visible one follows from
        // the scroll offset; walking the rows above it is wasted work on a
        // long buffer.
        let first = (self.scroll / m.row_height).floor().max(0.0) as usize;
        // Highlighting covers a whole buffer line, so it is computed once
        // per line rather than once per visual row it wraps to.
        let mut highlighted: Option<(usize, Spans)> = None;
        for (index, row) in layout.rows.iter().enumerate().skip(first) {
            let top = area.y + index as f64 * m.row_height - self.scroll;
            if top + m.row_height < area.y {
                continue;
            }
            if top > area.bottom() {
                break;
            }
            let line = &self.lines[row.line];
            // What the editor is searching for, marked under everything
            // else: a match inside the selection keeps the selection's
            // background, which is the stronger of the two.
            for found in self.matches(line) {
                let from = found.start.max(row.range.start);
                let to = found.end.min(row.range.end);
                if from >= to {
                    continue;
                }
                let start_x = x + text.measure(&line[row.range.start..from], m.font_size);
                let width = text.measure(&line[from..to], m.font_size);
                canvas.fill_rect(
                    Rect { x: start_x, y: top.max(area.y), w: width, h: m.row_height },
                    style().marked_bg,
                );
            }
            for &((start_row, start_col), (end_row, end_col)) in &selected_spans {
                if row.line < start_row || row.line > end_row {
                    continue;
                }
                let from = if row.line == start_row {
                    self.byte_col(row.line, start_col)
                } else {
                    0
                };
                // Selection past the last line's end covers its newline,
                // shown as one space-width cell at the wrapped row's end.
                let (to, with_newline) = if row.line == end_row {
                    (self.byte_col(row.line, end_col), false)
                } else {
                    (line.len(), row.range.end == line.len())
                };
                let from = from.max(row.range.start);
                let to = to.min(row.range.end);
                if from < to || with_newline {
                    let start_x = x + text.measure(&line[row.range.start..from], m.font_size);
                    let mut width = text.measure(&line[from..to.max(from)], m.font_size);
                    if with_newline {
                        width += text.measure(" ", m.font_size);
                    }
                    canvas.fill_rect(
                        Rect { x: start_x, y: top.max(area.y), w: width, h: m.row_height },
                        style().selected_bg,
                    );
                }
            }
            if let Some(highlight) = self.highlighter
                && highlighted.as_ref().is_none_or(|(at, _)| *at != row.line)
            {
                // Colors name themselves the same way in every
                // language the editors highlight, so the hex pass runs
                // after all of them rather than inside each.
                highlighted = Some((row.line, hex_color::recolor(&highlight(line), line)));
            }
            let spans = highlighted.as_ref().map(|(_, spans)| spans);
            // Spans clipped to this visual row; byte offsets stay relative
            // to the full line.
            let row_spans: Option<Spans> = spans.as_ref().map(|spans| {
                spans
                    .iter()
                    .filter_map(|(range, color)| {
                        let start = range.start.max(row.range.start);
                        let end = range.end.min(row.range.end);
                        (start < end).then_some((start..end, *color))
                    })
                    .collect()
            });
            for (_, cursor_index, cursor_byte) in &drawn {
              let (cursor_index, cursor_byte) = (*cursor_index, *cursor_byte);
              if self.draws_cursor() && index == cursor_index {
                // Measure the prefix with the same segmentation the row
                // is drawn with, so the cursor sits exactly on the glyphs.
                let prefix_width = match &row_spans {
                    Some(spans) => spans
                        .iter()
                        .take_while(|(range, _)| range.start < cursor_byte)
                        .map(|(range, _)| {
                            let slice = &line[range.start..range.end.min(cursor_byte)];
                            text.measure(slice, m.font_size)
                        })
                        .sum::<f64>(),
                    None => text.measure(&line[row.range.start..cursor_byte], m.font_size),
                };
                // Block cursor: a full character cell, or a space-wide
                // cell past end of line.
                let cursor_width = line[cursor_byte..]
                    .chars()
                    .next()
                    .map(|c| text.measure(&c.to_string(), m.font_size))
                    .unwrap_or_else(|| text.measure(" ", m.font_size))
                    .max(2.0 * m.scale);
                // The block hugs the text's line box, not the padded row.
                let cell_top = top + (m.row_height - m.line_height) / 2.0;
                let cell = Rect {
                    x: x + prefix_width,
                    y: cell_top.max(area.y),
                    w: cursor_width,
                    h: m.line_height,
                };
                // Filled while the typing lands here, an empty cell when
                // it lands in another field of the same window.
                if self.buffer_has_keys() {
                    canvas.fill_rect(cell, style().cursor_bg);
                } else {
                    outline(canvas, cell, style().cursor_bg, m.scale);
                }
              }
            }
            // The glyph under each block cursor is inverted; the draw
            // spans are split at those cells so they come out in
            // `cursor_text`.
            let cursor_cells: Vec<Range<usize>> = if !self.draws_cursor() || !self.buffer_has_keys() {
                Vec::new()
            } else {
                drawn
                    .iter()
                    .filter(|(_, cursor_index, _)| *cursor_index == index)
                    .filter_map(|(_, _, cursor_byte)| {
                        let cursor_byte = *cursor_byte;
                        let end = line[cursor_byte..]
                            .chars()
                            .next()
                            .map_or(cursor_byte, |c| cursor_byte + c.len_utf8());
                        (cursor_byte < end).then_some(cursor_byte..end)
                    })
                    .collect()
            };
            let base_spans: Spans = match &row_spans {
                Some(spans) => spans.clone(),
                None => vec![(row.range.clone(), style().text)],
            };
            let draw_spans: Spans = cursor_cells.iter().fold(base_spans, |spans, cell| {
                spans
                    .iter()
                    .flat_map(|(range, color)| {
                        [
                            (range.start..cell.start.clamp(range.start, range.end), *color),
                            (
                                cell.start.max(range.start)..cell.end.min(range.end),
                                style().cursor_text,
                            ),
                            (cell.end.clamp(range.start, range.end)..range.end, *color),
                        ]
                    })
                    .filter(|(range, _)| !range.is_empty())
                    .collect()
            });
            let baseline = top + (m.row_height - m.line_height) / 2.0 + m.ascent;
            let mut pen = x;
            for (range, color) in &draw_spans {
                let slice = &line[range.clone()];
                pen = text.draw_text(canvas, slice, pen, baseline, m.font_size, *color, area);
            }
            // A red squiggle under a line the parser rejected. It follows
            // the text actually drawn, so a wrapped line is marked row by
            // row rather than out to the pane's edge.
            if self.error_lines.contains(&row.line) {
                let width = (pen - x).max(text.measure(" ", m.font_size));
                let squiggle_top = baseline + 1.5 * m.scale;
                draw_squiggle(canvas, x, squiggle_top, width, m.scale, area);
            }
            // A dim return arrow heading the rows that carry a wrapped
            // remainder. It sits in the padding left of the text, so the
            // columns still line up with the row above.
            if row.range.start > 0 {
                let arrow_x = (x - text.measure("↩", m.font_size)).max(area.x);
                text.draw_text(canvas, "↩", arrow_x, baseline, m.font_size, style().dim_text, area);
            }
        }
        // A child editor's status along the foot of the text, over
        // whatever the last row drew: it is where a terminal editor puts
        // its mode and its `:` line, and it stands only while one is up.
        // The prompt cursor's `x` is kept for the menu that hangs from it.
        let mut prompt_cursor_x = x;
        if let Some(status) = self.backend.status.as_ref().filter(|runs| {
            runs.iter().any(|run| !run.text.is_empty())
        }) {
            // The row under the text, which `text_area` has already left
            // free. A status of several lines takes a row for each, so a
            // message the editor wrapped is read in full.
            let rows = self.status_rows() as f64;
            let strip = Rect {
                x: area.x,
                y: area.bottom(),
                w: area.w,
                h: rows * m.row_height,
            };
            if strip.h > 0.0 {
                canvas.fill_rect(strip, style().pane_bg);
                let mut baseline =
                    strip.y + (m.row_height - m.line_height) / 2.0 + m.ascent;
                let mut pen = x;
                // Characters drawn so far, counted the way the prompt
                // cursor's column is.
                let mut seen = 0;
                let at = self.backend.status_cursor;
                let mut cursor: Option<PromptCursor> = None;
                for run in status {
                    // A run the editor broke carries the break with it.
                    for (index, piece) in run.text.split('\n').enumerate() {
                        if index > 0 {
                            baseline += m.row_height;
                            pen = x;
                            seen += 1;
                        }
                        if baseline > strip.bottom() {
                            break;
                        }
                        let length = piece.chars().count();
                        // The piece is drawn in two where the cursor
                        // stands in it, so the cursor sits on the glyph.
                        let here = at.filter(|at| cursor.is_none() && (seen..seen + length).contains(at));
                        let split = here
                            .and_then(|at| piece.char_indices().nth(at - seen))
                            .map_or(piece.len(), |(byte, _)| byte);
                        for (part, cursor_before) in [(&piece[..split], false), (&piece[split..], here.is_some())] {
                            if cursor_before {
                                cursor = Some(PromptCursor { x: pen, baseline, under: part.chars().next().map(|c| (c, run.bold)) });
                            }
                            pen = text.draw_text_weighted(
                                canvas,
                                part,
                                pen,
                                baseline,
                                m.font_size,
                                style().dim_text,
                                strip,
                                run.bold,
                            );
                        }
                        seen += length;
                    }
                }
                // A cursor past the last character stands after it.
                if cursor.is_none() && at.is_some_and(|at| at >= seen) {
                    cursor = Some(PromptCursor { x: pen, baseline, under: None });
                }
                if let Some(PromptCursor { x: cursor_x, baseline: cursor_baseline, under }) = cursor {
                    prompt_cursor_x = cursor_x;
                    let glyph = under.map_or_else(|| " ".to_string(), |(c, _)| c.to_string());
                    let cell = Rect {
                        x: cursor_x,
                        y: cursor_baseline - m.ascent,
                        w: text.measure(&glyph, m.font_size).max(2.0 * m.scale),
                        h: m.line_height,
                    };
                    if self.has_keys() {
                        canvas.fill_rect(cell, style().cursor_bg);
                        if let Some((c, bold)) = under {
                            text.draw_text_weighted(
                                canvas,
                                &c.to_string(),
                                cursor_x,
                                cursor_baseline,
                                m.font_size,
                                style().cursor_text,
                                strip,
                                bold,
                            );
                        }
                    } else {
                        outline(canvas, cell, style().cursor_bg, m.scale);
                    }
                }
            }
        }
        self.scrollbar.draw(canvas, area, self.scroll, height, m.scale);
        // The child's completion menu and info box, floating at the
        // cursor over the text. They are drawn here rather than added to
        // the status line: a menu that took rows out of the text area
        // would shrink the window the child lays the buffer out in, and
        // the view would jump every time one opened or closed.
        let popup = self.popup_rows();
        if let Some(frame) = self.popup_box(&popup, area, m, &*text, &layout) {
            draw_popup(canvas, text, m, frame, &popup);
        }
        // The prompt's menu hangs from its cursor over the status line,
        // and its info box takes the corner, above the menu where the two
        // would meet.
        let prompt_menu = Self::rows_of(&self.backend.prompt_menu);
        let menu_frame = Self::prompt_menu_box(&prompt_menu, area, prompt_cursor_x, m, &*text);
        if let Some(frame) = menu_frame {
            draw_popup(canvas, text, m, frame, &prompt_menu);
        }
        let prompt_info = Self::rows_of(&self.backend.prompt_info);
        if let Some(frame) = Self::prompt_info_box(&prompt_info, area, menu_frame, m, &*text) {
            draw_popup(canvas, text, m, frame, &prompt_info);
        }
        // A ring around the whole text area while the editor is the one
        // taking keys, so a window of fields shows where they go without
        // hunting for the cursor.
        if self.focused == Some(true) && !self.read_only {
            outline(canvas, self.content_rect(rect, m), style().marked_accent, m.scale);
        }
        if let Some(picker) = &self.picker {
            picker.draw(canvas, text, m, area);
        }
    }

    pub fn scroll_by(&mut self, delta: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        self.picker = None;
        let view = self.text_area(rect, m).h;
        let height = Self::content_height(&self.layout(rect, m, text), m);
        self.scroll = clamp_scroll(self.scroll - delta, height, view);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{compact_metrics as metrics, Mono};
    use winit::keyboard::Key;

    use super::*;

    /// Fixed-width measurement: every character is 8 px wide.
    fn rect() -> Rect {
        Rect { x: 0.0, y: 0.0, w: 300.0, h: 200.0 }
    }

    #[test]
    fn a_span_is_rewritten_in_place_and_the_cursor_keeps_its_text() {
        let mut editor = EditorView::new(String::new(), "see [n](/tmp/n.md) here\nnext");
        editor.row = 0;
        editor.col = 21;
        assert!(editor.replace_span(0, 4..18, "[n](n.md)"));
        assert_eq!(editor.text(), "see [n](n.md) here\nnext\n");
        // "here" is where it was: the cursor is still before its "r".
        assert_eq!((editor.row, editor.col), (0, 16));
        // A cursor inside the span lands after what replaced it.
        editor.col = 6;
        assert!(editor.replace_span(0, 4..13, "[nn](nn.md)"));
        assert_eq!((editor.row, editor.col), (0, 15));
        // A cursor on another line does not move.
        editor.row = 1;
        editor.col = 2;
        assert!(editor.replace_span(0, 0..3, "look"));
        assert_eq!((editor.row, editor.col), (1, 2));
        assert_eq!(editor.text(), "look [nn](nn.md) here\nnext\n");
        // Out of the buffer is refused; a rewrite undoes as one step.
        assert!(!editor.replace_span(5, 0..1, "x"));
        assert!(!editor.replace_span(0, 0..99, "x"));
        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.text(), "see [nn](nn.md) here\nnext\n");
    }

    #[test]
    fn dragging_a_driven_editor_reports_selection_to_its_owner() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        editor.set_driven(vec!["one two".into(), "three".into()], vec![Caret::at(0, 0)], Vec::new(), "");
        let m = metrics();
        editor.click(32.0, 38.0, rect(), &m, &Mono);
        assert_eq!(editor.take_selection(), Some(Caret::at(0, 3)));
        editor.drag_to(32.0, 58.0, rect(), &m, &Mono);
        assert_eq!(editor.take_selection(), Some(Caret { anchor: (0, 3), head: (1, 3) }));
        assert_eq!(editor.text(), "one two\nthree\n");
    }

    #[test]
    fn reported_dimensions_follow_pane_size_and_status_height() {
        let mut editor = EditorView::new("Rules".into(), "one");
        let m = metrics();
        let small = editor.backend_dimensions(rect(), &m, &Mono);
        let large = editor.backend_dimensions(Rect { w: rect().w * 2.0, h: rect().h * 2.0, ..rect() }, &m, &Mono);
        assert!(large.0 > small.0 && large.1 > small.1);
        editor.set_driven(vec!["one".into()], vec![Caret::at(0, 0)], vec![StatusRun::plain("one\ntwo")], "");
        assert!(editor.backend_dimensions(rect(), &m, &Mono).0 < small.0);
    }

    #[test]
    fn the_editors_own_cursor_is_the_one_caret_it_draws() {
        let mut editor = EditorView::new(String::new(), "alpha\nbeta");
        editor.row = 1;
        editor.col = 2;
        assert_eq!(editor.carets(), vec![Caret::at(1, 2)]);
    }

    #[test]
    fn a_selection_the_editor_made_reaches_the_draw_path_as_one_caret() {
        let mut editor = EditorView::new(String::new(), "alpha\nbeta");
        editor.anchor = Some((0, 1));
        editor.row = 1;
        editor.col = 3;
        assert_eq!(editor.carets(), vec![Caret { anchor: (0, 1), head: (1, 3) }]);
    }

    #[test]
    fn a_driven_editor_draws_every_caret_the_child_reports() {
        let mut editor = EditorView::new(String::new(), "");
        let carets = vec![Caret { anchor: (0, 0), head: (0, 3) }, Caret::at(1, 1)];
        editor.set_driven(
            vec!["alpha".to_string(), "beta".to_string()],
            carets.clone(),
            vec![StatusRun::plain("normal")],
            "",
        );
        assert_eq!(editor.carets(), carets);
        assert_eq!(editor.text(), "alpha\nbeta\n");
    }

    #[test]
    fn the_place_the_view_follows_is_the_first_caret_the_child_lists() {
        let mut editor = EditorView::new(String::new(), "");
        editor.set_driven(
            vec!["alpha".to_string(), "beta".to_string()],
            vec![Caret::at(1, 2), Caret::at(0, 0)],
            Vec::new(),
            "",
        );
        assert_eq!((editor.row, editor.col), (1, 2));
    }

    #[test]
    fn a_caret_past_the_text_the_child_sent_is_pulled_back_onto_it() {
        let mut editor = EditorView::new(String::new(), "");
        editor.set_driven(vec!["ab".to_string()], vec![Caret::at(9, 9)], Vec::new(), "");
        assert_eq!((editor.row, editor.col), (0, 2));
    }

    #[test]
    fn text_a_child_editor_owns_is_never_marked_edited() {
        let mut editor = EditorView::new(String::new(), "one");
        editor.dirty = true;
        editor.set_driven(vec!["two".to_string()], vec![Caret::at(0, 0)], Vec::new(), "");
        // The file on disk is the child's to write, so the pane has
        // nothing unsaved of its own to warn about.
        assert!(!editor.dirty);
    }

    #[test]
    fn a_released_editor_keeps_the_text_the_child_left_in_it() {
        let mut editor = EditorView::new(String::new(), "before");
        editor.set_driven(
            vec!["written".to_string(), "in the child".to_string()],
            vec![Caret::at(1, 3)],
            vec![StatusRun::plain("insert")],
            "",
        );
        editor.release();
        assert_eq!(editor.text(), "written\nin the child\n");
        // The editor's own keys move its own cursor again.
        assert_eq!(editor.carets(), vec![Caret::at(1, 3)]);
    }

    #[test]
    fn a_released_editor_draws_no_status_of_its_own() {
        let mut editor = EditorView::new(String::new(), "");
        editor.set_driven(
            vec!["text".to_string()],
            vec![Caret::at(0, 0)],
            vec![StatusRun::plain(":w")],
            "",
        );
        assert_eq!(editor.backend.status, Some(vec![StatusRun::plain(":w")]));
        editor.release();
        assert_eq!(editor.backend.status, None);
    }

    fn searching(pattern: &str) -> EditorView {
        let mut editor = EditorView::new("Rules".to_string(), "");
        editor.set_driven(
            vec!["alpha beta".to_string(), "gamma alpha".to_string()],
            vec![Caret::at(0, 0)],
            Vec::new(),
            pattern,
        );
        editor
    }

    #[test]
    fn every_place_the_search_matches_is_marked() {
        let editor = searching("alpha");
        assert_eq!(editor.matches("alpha beta"), vec![0..5]);
        assert_eq!(editor.matches("gamma alpha"), vec![6..11]);
        assert_eq!(editor.matches("nothing here"), Vec::<Range<usize>>::new());
    }

    #[test]
    fn a_line_matched_more_than_once_is_marked_at_each_place() {
        let editor = searching("a");
        assert_eq!(editor.matches("banana").len(), 3);
    }

    #[test]
    fn nothing_is_marked_where_nothing_is_being_searched_for() {
        let editor = searching("");
        assert!(editor.matches("alpha beta").is_empty());
    }

    #[test]
    fn a_pattern_this_program_cannot_read_marks_nothing() {
        // Kakoune writes its patterns in its own dialect, and the pane
        // would rather mark nothing than mark the wrong thing.
        let editor = searching("alpha(");
        assert!(editor.matches("alpha beta").is_empty());
    }

    #[test]
    fn a_pattern_that_matches_emptiness_marks_nothing() {
        let editor = searching("x*");
        assert!(editor.matches("alpha").is_empty());
    }

    #[test]
    fn a_buffer_given_back_is_searched_for_nothing() {
        let mut editor = searching("alpha");
        assert!(!editor.matches("alpha beta").is_empty());
        editor.release();
        assert!(editor.matches("alpha beta").is_empty());
    }

    #[test]
    fn the_status_line_takes_its_row_out_of_the_text_area() {
        let mut editor = EditorView::new("Rules".to_string(), "one\ntwo");
        let plain = editor.text_area(rect(), &metrics()).h;
        editor.set_driven(
            vec!["one".to_string(), "two".to_string()],
            vec![Caret::at(0, 0)],
            vec![StatusRun::plain("normal")],
            "",
        );
        let with_status = editor.text_area(rect(), &metrics()).h;
        // The text stops a row short, so a cursor on the last line is not
        // drawn under the status.
        assert_eq!(with_status, plain - metrics().row_height);
    }

    #[test]
    fn a_status_of_several_lines_takes_a_row_for_each() {
        let mut editor = EditorView::new("Rules".to_string(), "one");
        editor.set_driven(
            vec!["one".to_string()],
            vec![Caret::at(0, 0)],
            vec![StatusRun::plain("first\nsecond\nthird")],
            "",
        );
        assert_eq!(editor.status_rows(), 3);
    }

    #[test]
    fn a_floating_popup_leaves_the_text_area_and_the_reported_grid_alone() {
        let mut editor = EditorView::new("Rules".to_string(), "one\ntwo");
        let m = metrics();
        editor.set_driven(
            vec!["one".to_string(), "two".to_string()],
            vec![Caret::at(0, 0)],
            vec![StatusRun::plain("insert")],
            "",
        );
        let area = editor.text_area(rect(), &m);
        let grid = editor.backend_dimensions(rect(), &m, &Mono);
        editor.set_popup(vec![StatusRun::plain("> alpha\n  beta\n  gamma")]);
        // The menu covers text; it does not take rows off the window the
        // child lays the buffer out in, so nothing scrolls under it.
        assert_eq!(editor.status_rows(), 1);
        assert_eq!(editor.text_area(rect(), &m), area);
        assert_eq!(editor.backend_dimensions(rect(), &m, &Mono), grid);
    }

    #[test]
    fn a_popup_takes_a_row_for_each_break_the_child_wrote() {
        let mut editor = EditorView::new("Rules".to_string(), "one");
        editor.set_popup(vec![
            StatusRun::plain("> alpha\n"),
            StatusRun { text: "beta".to_string(), bold: true },
        ]);
        let rows = editor.popup_rows();
        assert_eq!(rows.len(), 2);
        assert!(rows[1].iter().all(|run| run.bold));
    }

    #[test]
    fn a_buffer_given_back_takes_the_popup_down_with_it() {
        let mut editor = EditorView::new("Rules".to_string(), "one");
        editor.set_driven(
            vec!["one".to_string()],
            vec![Caret::at(0, 0)],
            vec![StatusRun::plain("insert")],
            "",
        );
        editor.set_popup(vec![StatusRun::plain("> alpha")]);
        editor.release();
        assert!(editor.popup_rows().is_empty());
    }

    /// The popup as it would be placed with the cursor on `row`.
    fn popup_at(row: usize) -> (Rect, Rect) {
        let lines: Vec<String> = (0..8).map(|n| format!("line {n}")).collect();
        let mut editor = EditorView::new("Rules".to_string(), "");
        let m = metrics();
        editor.set_driven(
            lines.clone(),
            vec![Caret::at(row, 0)],
            vec![StatusRun::plain("insert")],
            "",
        );
        editor.set_popup(vec![StatusRun::plain("> alpha\n  beta\n  gamma")]);
        let area = editor.text_area(rect(), &m);
        let layout =
            WrapLayout::build(&lines, EditorView::wrap_width(rect(), &m), &Mono, m.font_size);
        let rows = editor.popup_rows();
        let frame = editor.popup_box(&rows, area, &m, &Mono, &layout).expect("a popup box");
        (frame, area)
    }

    #[test]
    fn a_popup_hangs_under_the_cursor_row_while_there_is_room_for_it() {
        let (frame, area) = popup_at(0);
        assert!(frame.y >= area.y + metrics().row_height, "{frame:?} in {area:?}");
        assert!(frame.bottom() <= area.bottom(), "{frame:?} in {area:?}");
    }

    #[test]
    fn a_popup_with_no_room_below_is_drawn_over_the_text_above_the_cursor() {
        let last = 7;
        let (frame, area) = popup_at(last);
        let cursor_top = area.y + last as f64 * metrics().row_height;
        assert!(frame.y < cursor_top, "{frame:?} above {cursor_top}");
        assert!(frame.bottom() <= area.bottom(), "{frame:?} in {area:?}");
    }

    /// An editor driven by a child with `:edit` open in its prompt.
    fn prompting(cursor: usize) -> EditorView {
        let mut editor = EditorView::new("Rules".to_string(), "");
        let lines: Vec<String> = (0..8).map(|n| format!("line {n}")).collect();
        editor.set_driven(lines, vec![Caret::at(0, 0)], vec![StatusRun::plain(":edit")], "");
        editor.set_prompt(
            Some(cursor),
            vec![StatusRun::plain("> edit\n  edit!")],
            vec![StatusRun::plain("edit <filename>")],
        );
        editor
    }

    #[test]
    fn the_prompts_menu_hangs_from_its_cursor_over_the_status_line() {
        let editor = prompting(3);
        let m = metrics();
        let area = editor.text_area(rect(), &m);
        let rows = EditorView::rows_of(&editor.backend.prompt_menu);
        let frame = EditorView::prompt_menu_box(&rows, area, area.x + 40.0, &m, &Mono).expect("a menu");
        assert_eq!(frame.x, area.x + 40.0);
        assert_eq!(frame.bottom(), area.bottom(), "{frame:?} on top of the status line under {area:?}");
        let edge = EditorView::prompt_menu_box(&rows, area, area.right(), &m, &Mono).expect("a menu");
        assert!(edge.right() <= area.right(), "{edge:?} in {area:?}");
    }

    #[test]
    fn the_prompts_info_takes_the_corner_and_stands_clear_of_the_menu() {
        let editor = prompting(3);
        let m = metrics();
        let area = editor.text_area(rect(), &m);
        let rows = EditorView::rows_of(&editor.backend.prompt_info);
        let alone = EditorView::prompt_info_box(&rows, area, None, &m, &Mono).expect("an info box");
        assert_eq!(alone.right(), area.right());
        assert_eq!(alone.bottom(), area.bottom());
        let under = Rect { x: alone.x, y: area.bottom() - 2.0 * m.row_height, w: 60.0, h: 2.0 * m.row_height };
        let above = EditorView::prompt_info_box(&rows, area, Some(under), &m, &Mono).expect("an info box");
        assert!(above.bottom() <= under.y, "{above:?} over {under:?}");
        let apart = Rect { x: area.x, w: 1.0, ..under };
        let beside = EditorView::prompt_info_box(&rows, area, Some(apart), &m, &Mono).expect("an info box");
        assert_eq!(beside.bottom(), area.bottom(), "a menu it does not meet leaves it on the status line");
    }

    #[test]
    fn an_open_prompt_takes_the_keys_from_the_buffer() {
        let mut editor = prompting(3);
        assert!(!editor.buffer_has_keys());
        editor.set_prompt(None, Vec::new(), Vec::new());
        assert!(editor.buffer_has_keys());
        let mut editor = prompting(3);
        editor.release();
        assert!(editor.buffer_has_keys());
        assert!(editor.backend.prompt_menu.is_empty() && editor.backend.prompt_info.is_empty());
    }

    #[test]
    fn the_prompt_cursor_and_its_menu_are_drawn_on_the_status_line() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let m = metrics();
        for (cursor, under) in [(3, Some("i")), (5, None)] {
            let mut editor = prompting(cursor);
            let mut canvas = Canvas::new(400, 300);
            text.begin_capture();
            editor.draw(&mut canvas, &mut text, &m, rect());
            let mut runs = Vec::new();
            text.take_capture(&mut runs);
            let status_top = editor.text_area(rect(), &m).bottom();
            let typed = runs
                .iter()
                .filter(|run| run.top >= status_top)
                .map(|run| run.x + run.width)
                .fold(0.0_f64, f64::max);
            let cursor_x = match under {
                Some(glyph) => {
                    let tail = runs.iter().find(|run| run.text == "it").expect("the typing after the cursor");
                    let cell = runs.iter().find(|run| run.text == glyph).expect("the glyph under the cursor");
                    assert_eq!(cell.x, tail.x, "the cursor stands on the character at its column");
                    cell.x
                }
                None => typed,
            };
            let menu = runs.iter().find(|run| run.text == "> edit").expect("the prompt's menu");
            assert!(menu.x >= cursor_x, "the menu hangs from the cursor: {} < {cursor_x}", menu.x);
            assert!(menu.top < status_top, "the menu stands over the status line");
            let info = runs.iter().find(|run| run.text == "edit <filename>").expect("the prompt's info");
            assert!(info.top < menu.top || info.x > menu.x + menu.width, "the info box clears the menu");
        }
    }

    #[test]
    fn a_child_editor_with_nothing_to_say_takes_no_row() {
        let mut editor = EditorView::new("Rules".to_string(), "one");
        let plain = editor.text_area(rect(), &metrics()).h;
        editor.set_driven(vec!["one".to_string()], vec![Caret::at(0, 0)], Vec::new(), "");
        assert_eq!(editor.status_rows(), 0);
        assert_eq!(editor.text_area(rect(), &metrics()).h, plain);
    }

    #[test]
    fn a_picked_colour_is_held_for_the_child_that_owns_the_buffer() {
        let mut editor = EditorView::new("Rules".to_string(), "color #aabbcc here");
        editor.set_driven(
            vec!["color #aabbcc here".to_string()],
            vec![Caret::at(0, 0)],
            Vec::new(),
            "",
        );
        editor.click(60.0, 30.0, rect(), &metrics(), &Mono);
        if editor.picker_open() {
            editor.take_picked(rect(), &metrics(), &Mono);
            let edit = editor.take_edit().expect("an edit for the child");
            assert_eq!(edit.row, 0);
            // The buffer here is unchanged: the child's report is what
            // brings the new text back.
            assert_eq!(editor.text(), "color #aabbcc here\n");
            assert_eq!(editor.take_edit(), None);
        }
    }

    #[test]
    fn a_buffer_a_child_editor_handed_back_shows_no_cursor() {
        let mut editor = EditorView::new(String::new(), "text");
        editor.set_driven(
            vec!["text".to_string()],
            vec![Caret::at(0, 2)],
            Vec::new(),
            "",
        );
        assert!(editor.draws_cursor());
        editor.release();
        assert!(!editor.draws_cursor());
    }

    #[test]
    fn focusing_a_released_buffer_puts_its_cursor_back() {
        let mut editor = EditorView::new(String::new(), "text");
        editor.set_driven(vec!["text".to_string()], vec![Caret::at(0, 2)], Vec::new(), "");
        editor.release();
        editor.set_focused(true);
        assert!(editor.draws_cursor());
    }

    #[test]
    fn a_caret_with_nothing_selected_fills_no_span() {
        assert_eq!(Caret::at(2, 4).span(), None);
        assert_eq!(
            Caret { anchor: (2, 4), head: (0, 1) }.span(),
            Some(((0, 1), (2, 4)))
        );
    }


    /// A highlighter that colors nothing: enough for the buffer to be one
    /// that spells colors.
    fn no_spans(_line: &str) -> Spans {
        Vec::new()
    }

    /// An editor over one rule line, with a highlighter on so its
    /// colors are colors. `Mono` puts the `#ff8000` at x 96..152 on the
    /// first row, which runs from y 32 to y 52.
    fn color_editor(line: &str) -> EditorView {
        EditorView::new("Rules".into(), line)
            .with_highlighter(no_spans)
    }

    /// A point inside the `#ff8000` on the first row.
    const ON_THE_COLOR: (f64, f64) = (100.0, 40.0);

    #[test]
    fn a_press_on_a_color_opens_the_picker_instead_of_moving_the_cursor() {
        let mut editor = color_editor("x -> color #ff8000");
        let (x, y) = ON_THE_COLOR;
        assert!(editor.click(x, y, rect(), &metrics(), &Mono));
        assert!(editor.picker_open());
        // The token is untouched until the picker is answered.
        assert_eq!(editor.lines, ["x -> color #ff8000"]);
        assert!(!editor.dirty);
    }

    #[test]
    fn a_press_beside_a_color_still_places_the_cursor() {
        let mut editor = color_editor("x -> color #ff8000");
        assert!(editor.click(20.0, 40.0, rect(), &metrics(), &Mono));
        assert!(!editor.picker_open());
        assert!(editor.selecting());
    }

    /// The header is written as it was handed over: an editor names the
    /// file it holds by its path, and a path upcased is one no reader could
    /// type back. The key that saves it sits at the right end of the bar
    /// instead of trailing the path.
    #[test]
    fn the_header_keeps_the_paths_case_and_sets_the_save_key_apart() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let path = "/Users/Ann/.config/inboxctl/config.toml";
        let mut editor = EditorView::new(format!("SETTINGS {path}"), "")
            .with_badge("Cmd-S saves and applies".into());
        let bar = Rect { x: 0.0, y: 0.0, w: 900.0, h: 200.0 };
        let mut canvas = Canvas::new(900, 200);
        text.begin_capture();
        editor.draw(&mut canvas, &mut text, &metrics(), bar);
        let mut runs = Vec::new();
        text.take_capture(&mut runs);

        let title = runs
            .iter()
            .find(|run| run.text.contains("SETTINGS"))
            .unwrap_or_else(|| panic!("no header in {runs:?}"));
        assert!(title.text.contains(path), "drew {:?}", title.text);
        let badge = runs
            .iter()
            .find(|run| run.text == editor.badge.clone().unwrap())
            .unwrap_or_else(|| panic!("no save key in {runs:?}"));
        assert!(badge.x > title.x + title.width, "the save key ran into the path");
        assert!(badge.x + badge.width <= bar.right(), "the save key ran off the bar");
    }

    #[test]
    fn a_plain_buffer_has_no_colors_to_press() {
        // A message body is free to write a `#ff0000` that means nothing.
        let mut editor = EditorView::new("Message".into(), "x -> color #ff8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        assert!(!editor.picker_open());
    }

    #[test]
    fn a_read_only_buffer_offers_no_picker() {
        let mut editor = color_editor("x -> color #ff8000").read_only();
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        assert!(!editor.picker_open());
    }

    /// Walks the open picker to the palette's second swatch and takes it.
    fn pick_second_swatch(editor: &mut EditorView) {
        let tab = Key::Named(NamedKey::Tab);
        let right = Key::Named(NamedKey::ArrowRight);
        let enter = Key::Named(NamedKey::Enter);
        let mut back = chord(&tab, false, false);
        back.shift = true;
        editor.key(&back, rect(), &metrics(), &Mono);
        editor.key(&chord(&right, false, false), rect(), &metrics(), &Mono);
        editor.key(&chord(&enter, false, false), rect(), &metrics(), &Mono);
    }

    #[test]
    fn the_picked_color_is_written_back_over_the_token() {
        let mut editor = color_editor("x -> color #ff8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        pick_second_swatch(&mut editor);

        assert!(!editor.picker_open());
        assert_eq!(editor.lines, ["x -> color #f76b15"]);
        assert!(editor.dirty);
        // The cursor lands after the token it just changed.
        assert_eq!(editor.col, "x -> color #f76b15".chars().count());
        // And the whole thing is one step to take back.
        editor.undo(rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["x -> color #ff8000"]);
        assert!(!editor.dirty);
    }

    #[test]
    fn a_file_writing_its_colors_in_capitals_gets_a_capital_answer() {
        let mut editor = color_editor("x -> color #FF8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        pick_second_swatch(&mut editor);
        assert_eq!(editor.lines, ["x -> color #F76B15"]);
    }

    #[test]
    fn escape_closes_the_picker_and_leaves_the_token_alone() {
        let mut editor = color_editor("x -> color #ff8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(
            editor.key(&chord(&escape, false, false), rect(), &metrics(), &Mono),
            KeyFlow::Handled
        );
        assert!(!editor.picker_open());
        assert_eq!(editor.lines, ["x -> color #ff8000"]);
        assert!(!editor.dirty);
    }

    #[test]
    fn the_picker_owns_the_keyboard_while_it_is_up() {
        let mut editor = color_editor("x -> color #ff8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        // A letter that would otherwise be typed into the buffer is the
        // panel's, and the text underneath stands.
        let z = Key::Character("z".into());
        let mut typing = chord(&z, false, false);
        typing.text = Some("z");
        assert_eq!(editor.key(&typing, rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["x -> color #ff8000"]);
        // Cmd chords still reach the window, so Cmd-S can save the file.
        let s = Key::Character("s".into());
        let mut save = chord(&s, false, false);
        save.cmd = true;
        assert_eq!(editor.key(&save, rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert!(editor.picker_open());
    }

    #[test]
    fn scrolling_takes_the_panel_with_the_row_it_hangs_from() {
        let mut editor = color_editor("x -> color #ff8000");
        editor.click(ON_THE_COLOR.0, ON_THE_COLOR.1, rect(), &metrics(), &Mono);
        editor.scroll_by(-20.0, rect(), &metrics(), &Mono);
        assert!(!editor.picker_open());
    }

    #[test]
    fn fresh_text_drops_the_error_marks() {
        let mut editor = EditorView::new("Rules".into(), "one\ntwo");
        editor.set_error_lines(vec![1]);
        // The lines the marks pointed at are gone with the buffer.
        editor.set_text("three\nfour");
        assert!(editor.error_lines.is_empty());
    }

    #[test]
    fn an_editor_holds_the_keyboard_until_a_window_says_otherwise() {
        let mut editor = EditorView::new("Body".into(), "text");
        // Nothing else in the window to type into: no indicator to give.
        assert!(editor.has_keys());
        editor.set_focused(false);
        assert!(!editor.has_keys());
        editor.set_focused(true);
        assert!(editor.has_keys());
    }

    #[test]
    fn read_only_editor_rejects_text_input() {
        let mut editor = EditorView::new("Shortcuts".into(), "Navigation").read_only();
        let key = Key::Character("x".into());
        let press = KeyPress {
            key: &key,
            key_unmodified: None,
            text: Some("x"),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        };

        assert_eq!(editor.key(&press, rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert!(!editor.dirty);
        assert_eq!(editor.lines, ["Navigation"]);
    }

    #[test]
    fn ctrl_f_searches_a_read_only_view_whichever_map_it_runs() {
        for map in [EditorMap::Standard, EditorMap::Emacs] {
            let mut editor =
                EditorView::new("Shortcuts".into(), "Navigation\nj    Next message").read_only();
            editor.map = map;
            let key = Key::Character("f".into());

            assert_eq!(
                editor.key(&chord(&key, true, false), rect(), &metrics(), &Mono),
                KeyFlow::Handled,
            );
            assert!(editor.searching(), "{map:?} left Ctrl-F to something else");
        }
    }

    #[test]
    fn ctrl_f_still_walks_a_character_in_an_emacs_buffer_that_can_be_edited() {
        let mut editor = EditorView::new("Rules".into(), "one two");
        editor.map = EditorMap::Emacs;
        let key = Key::Character("f".into());

        editor.key(&chord(&key, true, false), rect(), &metrics(), &Mono);

        assert!(!editor.searching());
        assert_eq!((editor.row, editor.col), (0, 1));
    }

    #[test]
    fn a_read_only_view_opens_no_color_picker() {
        let coloured = || {
            EditorView::new("Rules".to_string(), "color #aabbcc here")
                .with_highlighter(no_spans)
        };
        let mut editable = coloured();
        editable.click(60.0, 38.0, rect(), &metrics(), &Mono);
        assert!(editable.picker_open(), "the press missed the color");

        let mut read_only = coloured().read_only();
        read_only.click(60.0, 38.0, rect(), &metrics(), &Mono);
        assert!(!read_only.picker_open());
    }

    #[test]
    fn cursor_at_end_lands_on_a_blank_last_line() {
        let editor = EditorView::new("Rules".into(), "# a comment\n").cursor_at_end();

        assert_eq!(editor.lines, ["# a comment", ""]);
        assert_eq!((editor.row, editor.col), (1, 0));
        assert!(!editor.dirty);
        // The added line round-trips: saving and reopening keeps exactly one.
        let reopened = EditorView::new("Rules".into(), &editor.text()).cursor_at_end();
        assert_eq!(reopened.lines, ["# a comment", ""]);
    }

    #[test]
    fn paste_splits_lines_at_cursor() {
        let mut editor = EditorView::new("Rules".into(), "head-tail");
        editor.col = 4;

        assert_eq!(editor.paste("one\ntwo\tx", rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["headone", "two  x-tail"]);
        assert_eq!((editor.row, editor.col), (1, 6));
        assert!(editor.dirty);
    }

    fn chord<'a>(key: &'a Key, ctrl: bool, alt: bool) -> KeyPress<'a> {
        KeyPress { key, key_unmodified: None, text: None, cmd: false, shift: false, ctrl, alt }
    }

    #[test]
    fn ctrl_n_and_p_move_between_lines() {
        let mut editor = EditorView::new("Rules".into(), "one\ntwo three");
        editor.map = EditorMap::Emacs;
        let n = Key::Character("n".into());
        let p = Key::Character("p".into());
        let e = Key::Character("e".into());

        assert_eq!(editor.key(&chord(&n, true, false), rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.row, 1);
        assert_eq!(editor.key(&chord(&e, true, false), rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.col, 9);
        assert_eq!(editor.key(&chord(&p, true, false), rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!((editor.row, editor.col), (0, 3));
        assert!(!editor.dirty);
    }

    #[test]
    fn ctrl_k_kills_to_end_then_joins_lines() {
        let mut editor = EditorView::new("Rules".into(), "abc\ndef");
        editor.map = EditorMap::Emacs;
        editor.col = 1;
        let k = Key::Character("k".into());

        editor.key(&chord(&k, true, false), rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["a", "def"]);
        editor.key(&chord(&k, true, false), rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["adef"]);
        assert!(editor.dirty);
    }

    #[test]
    fn alt_backspace_kills_the_previous_word() {
        let mut editor = EditorView::new("Rules".into(), "move to spam");
        editor.col = 7;
        let backspace = Key::Named(NamedKey::Backspace);

        editor.key(&chord(&backspace, false, true), rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["move  spam"]);
        assert_eq!(editor.col, 5);
    }

    #[test]
    fn alt_angle_brackets_jump_to_the_ends_of_the_buffer() {
        let mut editor = EditorView::new("Rules".into(), "one\ntwo\nthree");
        editor.map = EditorMap::Emacs;
        // The chord carries the character the layout types: ">" is
        // Shift-. on US, and "<" is a key of its own on German.
        let end = Key::Character(">".into());
        let start = Key::Character("<".into());
        let mut shifted = chord(&end, false, true);
        shifted.shift = true;

        assert_eq!(editor.key(&shifted, rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!((editor.row, editor.col), (2, 5));

        let unshifted = chord(&start, false, true);
        assert_eq!(editor.key(&unshifted, rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!((editor.row, editor.col), (0, 0));
        assert!(!editor.dirty);
    }

    #[test]
    fn alt_v_moves_the_cursor_and_the_view_back_by_the_page() {
        let text = (0..30).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        let mut editor = EditorView::new("Rules".into(), &text);
        editor.map = EditorMap::Emacs;
        let page_down = Key::Named(NamedKey::PageDown);
        let v = Key::Character("v".into());

        // 200px tall, less a 24px title bar and 8px of padding each side,
        // in 20px rows: eight rows on screen, seven of them a page.
        editor.key(&chord(&page_down, false, false), rect(), &metrics(), &Mono);
        assert_eq!(editor.row, 7);
        assert_eq!(editor.scroll, 140.0);

        editor.key(&chord(&v, false, true), rect(), &metrics(), &Mono);
        assert_eq!(editor.row, 0);
        assert_eq!(editor.scroll, 0.0);
        assert!(!editor.dirty);
    }

    #[test]
    fn ctrl_k_cuts_the_rest_of_the_line_and_ctrl_y_yanks_it_back() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        editor.map = EditorMap::Emacs;
        let f = Key::Character("f".into());
        let k = Key::Character("k".into());
        let y = Key::Character("y".into());

        for _ in 0..4 {
            editor.key(&chord(&f, true, false), rect(), &metrics(), &Mono);
        }
        editor.key(&chord(&k, true, false), rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["one ", "three"]);

        assert_eq!(
            editor.key(&chord(&y, true, false), rect(), &metrics(), &Mono),
            KeyFlow::Handled
        );
        assert_eq!(editor.lines, ["one two", "three"]);
    }

    #[test]
    fn ctrl_w_cuts_the_selection_and_alt_w_copies_it() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        editor.map = EditorMap::Emacs;
        let w = Key::Character("w".into());
        editor.select_all();

        assert_eq!(
            editor.key(&chord(&w, false, true), rect(), &metrics(), &Mono),
            KeyFlow::Pass
        );
        assert_eq!(editor.lines, ["one two", "three"]);
        assert_eq!(clipboard::read_text().as_deref(), Some("one two\nthree"));

        editor.select_all();
        assert_eq!(
            editor.key(&chord(&w, true, false), rect(), &metrics(), &Mono),
            KeyFlow::Handled
        );
        assert_eq!(editor.lines, [""]);
    }

    #[test]
    fn a_read_only_view_copies_but_takes_no_paste() {
        let mut editor = EditorView::new("Shortcuts".into(), "Navigation").read_only();
        let c = Key::Character("c".into());
        let v = Key::Character("v".into());
        editor.select_all();

        assert_eq!(editor.key(&chord(&c, true, false), rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(clipboard::read_text().as_deref(), Some("Navigation"));
        assert_eq!(editor.key(&chord(&v, true, false), rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(editor.lines, ["Navigation"]);
    }

    #[test]
    fn page_down_stops_at_the_last_line() {
        let mut editor = EditorView::new("Rules".into(), "one\ntwo\nthree");
        let page_down = Key::Named(NamedKey::PageDown);

        editor.key(&chord(&page_down, false, false), rect(), &metrics(), &Mono);
        assert_eq!((editor.row, editor.col), (2, 0));
        // Everything already fits: the view has nowhere to go.
        assert_eq!(editor.scroll, 0.0);
    }

    #[test]
    fn ctrl_c_is_passed_through_untouched() {
        let mut editor = EditorView::new("Rules".into(), "keep me");
        let c = Key::Character("c".into());

        assert_eq!(editor.key(&chord(&c, true, false), rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(editor.lines, ["keep me"]);
    }

    #[test]
    fn a_read_only_view_pages_but_takes_no_edit() {
        let text = (0..30).map(|n| n.to_string()).collect::<Vec<_>>().join("\n");
        let mut editor = EditorView::new("Debug Messages".into(), &text).read_only();
        let page_down = Key::Named(NamedKey::PageDown);
        let backspace = Key::Named(NamedKey::Backspace);

        assert_eq!(
            editor.key(&chord(&page_down, false, false), rect(), &metrics(), &Mono),
            KeyFlow::Handled
        );
        assert_eq!(editor.row, 7);
        assert_eq!(editor.scroll, 140.0);

        assert_eq!(
            editor.key(&chord(&backspace, false, false), rect(), &metrics(), &Mono),
            KeyFlow::Pass
        );
        assert_eq!(editor.lines.len(), 30);
    }

    #[test]
    fn select_all_takes_the_whole_buffer() {
        let mut editor = EditorView::new("Debug Messages".into(), "one two\nthree").read_only();

        assert!(editor.select_all());
        assert_eq!(editor.selected_text().as_deref(), Some("one two\nthree"));
        assert!(!EditorView::new("Debug Messages".into(), "").read_only().select_all());
    }

    #[test]
    fn paste_into_read_only_editor_passes() {
        let mut editor = EditorView::new("Shortcuts".into(), "Navigation").read_only();

        assert_eq!(editor.paste("x", rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(editor.lines, ["Navigation"]);
    }

    #[test]
    fn drag_selects_and_copy_reads_the_selection() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        let m = metrics();
        // Text starts at x=8 (pad), rows at y=32 (header + pad). Click at
        // "one|", drag to line 2 after "thr".
        assert!(editor.click(8.0 + 3.0 * 8.0, 38.0, rect(), &m, &Mono));
        assert!(editor.drag_to(8.0 + 3.0 * 8.0, 58.0, rect(), &m, &Mono));
        editor.mouse_released();
        assert_eq!(editor.selected_text().as_deref(), Some(" two\nthr"));
    }

    #[test]
    fn typing_replaces_the_selection() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        let m = metrics();
        assert!(editor.click(8.0 + 3.0 * 8.0, 38.0, rect(), &m, &Mono));
        assert!(editor.drag_to(8.0 + 3.0 * 8.0, 58.0, rect(), &m, &Mono));
        editor.mouse_released();

        let key = Key::Character("X".into());
        let press = KeyPress {
            key: &key,
            key_unmodified: None,
            text: Some("X"),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: false,
        };
        assert_eq!(editor.key(&press, rect(), &m, &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["oneXee"]);
        assert_eq!((editor.row, editor.col), (0, 4));
        assert_eq!(editor.selected_text(), None);
    }

    #[test]
    fn paste_replaces_the_selection() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        let m = metrics();
        assert!(editor.click(8.0 + 3.0 * 8.0, 38.0, rect(), &m, &Mono));
        assert!(editor.drag_to(8.0 + 3.0 * 8.0, 58.0, rect(), &m, &Mono));
        editor.mouse_released();

        assert_eq!(editor.paste("!", rect(), &m, &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["one!ee"]);
    }

    #[test]
    fn read_only_editor_still_selects_for_copy() {
        let mut editor = EditorView::new("Shortcuts".into(), "Navigation").read_only();
        let m = metrics();
        assert!(editor.click(8.0, 30.0, rect(), &m, &Mono));
        assert!(editor.drag_to(8.0 + 4.0 * 8.0, 30.0, rect(), &m, &Mono));
        editor.mouse_released();
        assert_eq!(editor.selected_text().as_deref(), Some("Navi"));
    }

    /// Types the characters one press at a time, as the window does.
    fn type_text(editor: &mut EditorView, typed: &str) {
        for c in typed.chars() {
            let key = Key::Character(c.to_string().into());
            let text = c.to_string();
            let press = KeyPress {
                key: &key,
                key_unmodified: None,
                text: Some(&text),
                cmd: false,
                shift: false,
                ctrl: false,
                alt: false,
            };
            editor.key(&press, rect(), &metrics(), &Mono);
        }
    }

    #[test]
    fn a_run_of_typing_undoes_and_redoes_in_one_step() {
        let mut editor = EditorView::new("Rules".into(), "");
        type_text(&mut editor, "abc");
        assert!(editor.dirty);

        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, [""]);
        assert_eq!((editor.row, editor.col), (0, 0));
        // Back at the text it opened with, the buffer reads as saved.
        assert!(!editor.dirty);
        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Pass);

        assert_eq!(editor.redo(rect(), &metrics(), &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["abc"]);
        assert_eq!((editor.row, editor.col), (0, 3));
        assert!(editor.dirty);
        assert_eq!(editor.redo(rect(), &metrics(), &Mono), KeyFlow::Pass);
    }

    #[test]
    fn a_cursor_key_ends_the_run_it_interrupts() {
        let mut editor = EditorView::new("Rules".into(), "");
        type_text(&mut editor, "one");
        let left = Key::Named(NamedKey::ArrowLeft);
        editor.key(&chord(&left, false, false), rect(), &metrics(), &Mono);
        type_text(&mut editor, "X");
        assert_eq!(editor.lines, ["onXe"]);

        editor.undo(rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["one"]);
        editor.undo(rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, [""]);
    }

    #[test]
    fn deletions_run_together_and_a_paste_stands_alone() {
        let mut editor = EditorView::new("Rules".into(), "abcdef");
        editor.col = 6;
        let backspace = Key::Named(NamedKey::Backspace);
        for _ in 0..3 {
            editor.key(&chord(&backspace, false, false), rect(), &metrics(), &Mono);
        }
        assert_eq!(editor.lines, ["abc"]);
        editor.paste("XY", rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["abcXY"]);

        editor.undo(rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["abc"]);
        editor.undo(rect(), &metrics(), &Mono);
        assert_eq!(editor.lines, ["abcdef"]);
        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Pass);
    }

    #[test]
    fn undo_puts_back_a_selection_that_typing_replaced() {
        let mut editor = EditorView::new("Rules".into(), "one two\nthree");
        let m = metrics();
        assert!(editor.click(8.0 + 3.0 * 8.0, 38.0, rect(), &m, &Mono));
        assert!(editor.drag_to(8.0 + 3.0 * 8.0, 58.0, rect(), &m, &Mono));
        editor.mouse_released();
        type_text(&mut editor, "X");
        assert_eq!(editor.lines, ["oneXee"]);

        // Cutting the selection and typing over it is one edit.
        assert_eq!(editor.undo(rect(), &m, &Mono), KeyFlow::Handled);
        assert_eq!(editor.lines, ["one two", "three"]);
        assert_eq!(editor.undo(rect(), &m, &Mono), KeyFlow::Pass);
    }

    #[test]
    fn a_reload_drops_the_history_it_no_longer_describes() {
        let mut editor = EditorView::new("Rules".into(), "old");
        type_text(&mut editor, "!");
        editor.set_text("new");

        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(editor.lines, ["new"]);
    }

    #[test]
    fn a_read_only_editor_has_nothing_to_undo() {
        let mut editor = EditorView::new("Shortcuts".into(), "Navigation").read_only();
        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Pass);
        assert_eq!(editor.redo(rect(), &metrics(), &Mono), KeyFlow::Pass);
    }

    #[test]
    fn up_and_down_move_through_wrapped_rows() {
        // 42 x's wrap into 35 + 7 at 284 px.
        let mut editor = EditorView::new("Rules".into(), &format!("{}\nend", "x".repeat(42)));
        let m = metrics();
        editor.col = 3;
        let down = Key::Named(NamedKey::ArrowDown);

        assert_eq!(editor.key(&chord(&down, false, false), rect(), &m, &Mono), KeyFlow::Handled);
        assert_eq!((editor.row, editor.col), (0, 38));
        assert_eq!(editor.key(&chord(&down, false, false), rect(), &m, &Mono), KeyFlow::Handled);
        assert_eq!((editor.row, editor.col), (1, 3));
    }
    fn send(editor: &mut EditorView, name: &str, ctrl: bool, shift: bool) {
        let key = match name {
            "Enter" => Key::Named(NamedKey::Enter),
            "Escape" => Key::Named(NamedKey::Escape),
            "Backspace" => Key::Named(NamedKey::Backspace),
            "Space" => Key::Named(NamedKey::Space),
            "Right" => Key::Named(NamedKey::ArrowRight),
            _ => Key::Character(name.into()),
        };
        let mut press = chord(&key, ctrl, false);
        press.shift = shift;
        if !ctrl { press.text = Some(name); }
        editor.key(&press, rect(), &metrics(), &Mono);
    }

    #[test]
    fn presets_separate_save_search_paste_and_page_movement() {
        let text = "a\n".repeat(40);
        let mut editor = EditorView::new(String::new(), &text);
        send(&mut editor, "s", true, false);
        assert!(editor.take_save_request());
        assert!(!editor.searching());
        send(&mut editor, "f", true, false);
        assert!(editor.searching());
        send(&mut editor, "Escape", false, false);
        editor.map = EditorMap::Emacs;
        send(&mut editor, "v", true, false);
        assert!(editor.row > 0);
        send(&mut editor, "s", true, false);
        assert!(editor.searching());
        assert!(!editor.take_save_request());
        send(&mut editor, "Enter", false, false);
        send(&mut editor, "x", true, false);
        send(&mut editor, "s", true, false);
        assert!(editor.take_save_request());
        let v = Key::Character("v".into());
        assert_eq!(EditorMap::Standard.clip_action(&chord(&v, true, false)), Some(ClipAction::Paste));
        assert_eq!(EditorMap::Emacs.clip_action(&chord(&v, true, false)), None);
    }

    #[test]
    fn search_is_incremental_unicode_literal_and_smart_case() {
        let mut editor = EditorView::new(String::new(), "Żółć [a]\nżółć [a]\nother");
        send(&mut editor, "f", true, false);
        send(&mut editor, "żółć", false, false);
        assert_eq!(editor.prompt.as_ref().unwrap().matches.len(), 2);
        assert_eq!(editor.selected_text().as_deref(), Some("Żółć"));
        assert_eq!((editor.row, editor.col), (0, 4));
        send(&mut editor, "Enter", false, false);
        assert_eq!(editor.row, 1);
        send(&mut editor, "Enter", false, false);
        assert_eq!(editor.row, 0);
        assert!(editor.prompt.as_ref().unwrap().wrapped);
        send(&mut editor, "Enter", false, true);
        assert_eq!(editor.row, 1);
        send(&mut editor, "Escape", false, false);
        assert!(!editor.searching());
        assert!(editor.selected_text().is_none());
        send(&mut editor, "f", true, false);
        send(&mut editor, "Żółć", false, false);
        assert_eq!(editor.prompt.as_ref().unwrap().matches.len(), 1);
        send(&mut editor, "Escape", false, false);
        send(&mut editor, "f", true, false);
        send(&mut editor, "[a]", false, false);
        assert_eq!(editor.prompt.as_ref().unwrap().matches.len(), 2);
        assert!(!editor.dirty);
        assert_eq!(editor.undo(rect(), &metrics(), &Mono), KeyFlow::Pass);
    }

    #[test]
    fn failed_search_backspace_and_cancel_restore_the_original_view() {
        let mut editor = EditorView::new(String::new(), &format!("{}\nneedle", "line\n".repeat(50)));
        editor.col = 2;
        editor.anchor = Some((0, 0));
        editor.map = EditorMap::Emacs;
        send(&mut editor, "s", true, false);
        send(&mut editor, "needle", false, false);
        assert!(editor.scroll > 0.0);
        send(&mut editor, "x", false, false);
        assert!(editor.prompt.as_ref().unwrap().matches.is_empty());
        assert!(editor.backend.status.as_ref().unwrap()[0].text.contains("No matches"));
        send(&mut editor, "Backspace", false, false);
        assert_eq!(editor.selected_text().as_deref(), Some("needle"));
        send(&mut editor, "g", true, false);
        assert_eq!((editor.row, editor.col), (0, 2));
        assert_eq!(editor.anchor, Some((0, 0)));
        assert_eq!(editor.scroll, 0.0);
        assert!(!editor.dirty);
        assert!(editor.search.is_none());
        send(&mut editor, "s", true, false);
        send(&mut editor, "s", true, false);
        assert_eq!(editor.selected_text().as_deref(), Some("needle"));
        send(&mut editor, "Enter", false, false);
        assert!(!editor.searching());
        send(&mut editor, "!", false, false);
        assert!(editor.text().contains("needle!"));
    }

    #[test]
    fn standard_shift_selection_and_emacs_mark_extend_over_motion() {
        let mut editor = EditorView::new(String::new(), "abc");
        send(&mut editor, "Right", false, true);
        send(&mut editor, "Right", false, true);
        assert_eq!(editor.selected_text().as_deref(), Some("ab"));
        editor.anchor = None;
        editor.col = 0;
        editor.map = EditorMap::Emacs;
        send(&mut editor, "Space", true, false);
        send(&mut editor, "f", true, false);
        send(&mut editor, "f", true, false);
        assert_eq!(editor.selected_text().as_deref(), Some("ab"));
        send(&mut editor, "g", true, false);
        assert!(editor.selected_text().is_none());
    }

    #[test]
    fn backward_search_and_empty_search_leave_the_buffer_unchanged() {
        let mut editor = EditorView::new(String::new(), "cat\ndog\ncat");
        editor.map = EditorMap::Emacs;
        editor.row = 1;
        send(&mut editor, "r", true, false);
        send(&mut editor, "cat", false, false);
        assert_eq!(editor.row, 0);
        send(&mut editor, "r", true, false);
        assert_eq!(editor.row, 2);
        send(&mut editor, "Escape", false, false);
        assert_eq!((editor.row, editor.col), (1, 0));
        send(&mut editor, "s", true, false);
        send(&mut editor, "Enter", false, false);
        assert_eq!(editor.text(), "cat\ndog\ncat\n");
        assert!(!editor.dirty);
    }

    #[test]
    #[ignore = "Run only on runner@Proxima.local"]
    fn editor_search_latency() {
        use std::time::Instant;
        let source = "sender contains example -> tag important\n".repeat(10_000);
        let mut editor = EditorView::new(String::new(), &source);
        let mut samples = Vec::new();
        editor.layout(rect(), &metrics(), &Mono);
        for _ in 0..30 {
            send(&mut editor, "f", true, false);
            let start = Instant::now();
            send(&mut editor, "example", false, false);
            samples.push(start.elapsed().as_secs_f64() * 1000.0);
            assert_eq!(editor.prompt.as_ref().unwrap().matches.len(), 10_000);
            send(&mut editor, "Escape", false, false);
        }
        samples.sort_by(f64::total_cmp);
        eprintln!("search 400KB/10000 matches: median {:.3}ms, worst {:.3}ms", samples[15], samples[29]);
        send(&mut editor, "f", true, false);
        send(&mut editor, "example", false, false);
        let start = Instant::now();
        for _ in 0..1000 { send(&mut editor, "Enter", false, false); }
        eprintln!("next match: mean {:.3}ms", start.elapsed().as_secs_f64());
        let mut renderer = TextRenderer::load(&[]).unwrap();
        let mut canvas = Canvas::new(1000, 800);
        let area = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 800.0 };
        let m = UiMetrics::new(&renderer, 14.0, 1.0);
        editor.scroll_to_cursor = true;
        editor.draw(&mut canvas, &mut renderer, &m, area);
        if let Some(path) = std::env::var_os("INBOXCTL_EDITOR_SEARCH_SHOT") {
            canvas.save_png(std::path::Path::new(&path)).unwrap();
        }
        for active in [true, false] {
            if !active { editor.finish_search(false); }
            let mut samples = Vec::new();
            for _ in 0..100 {
                let start = Instant::now();
                editor.draw(&mut canvas, &mut renderer, &m, area);
                samples.push(start.elapsed().as_secs_f64() * 1000.0);
            }
            samples.sort_by(f64::total_cmp);
            eprintln!("paint search={active}: median {:.3}ms, worst {:.3}ms", samples[50], samples[99]);
        }
    }

}

