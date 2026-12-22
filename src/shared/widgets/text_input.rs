//! Single-line text input with Emacs-style editing commands, and the
//! editing vocabulary the multi-line editor shares with it: the key map,
//! and the undo history both keep.

use std::borrow::Cow;

use winit::keyboard::NamedKey;

use super::super::clipboard;
use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::super::keys::KeyPress;
use super::UiMetrics;

/// The colors a field is drawn in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextInputStyle {
    pub text: Color,
    pub field_bg: Color,
    pub cursor_bg: Color,
    pub cursor_text: Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextInputAction {
    Changed,
    Moved,
    Submit,
    Cancel,
    Pass,
}

/// Editing map used by [`TextInput`] and the multi-line editor. In
/// addition to arrows/Home/End/PageUp/PageDown it provides the familiar
/// Emacs controls (C-a/e/b/f, C-n/p, C-h/d, C-w/u/k, M-v by the page,
/// M-< and M-> to the ends of the buffer) and Option/Alt word editing.
/// The clipboard and history chords are [`EmacsMap::clip_action`].
#[derive(Debug, Default)]
pub struct EmacsMap;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditAction {
    Start,
    End,
    BufferStart,
    BufferEnd,
    Backward,
    Forward,
    Up,
    Down,
    PageUp,
    PageDown,
    WordBackward,
    WordForward,
    Backspace,
    Delete,
    KillBackwardWord,
    KillToStart,
    KillToEnd,
}

/// A chord that reaches past the text to the clipboard or the undo
/// history. Every text field answers these the same way, so what a hand
/// learned in one field it knows in all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ClipAction {
    Copy,
    Cut,
    Paste,
    Undo,
    Redo,
}

/// How an edit joins the undo history. A run of typed characters takes
/// back in one step, and so does a run of deletions; everything else
/// stands alone, and anything that only moves the cursor ends the run
/// open at the time, so what is typed after it undoes separately.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditKind {
    Insert,
    Delete,
    Other,
    Motion,
}

/// Steps a widget keeps beyond the current one. Reached only by holding
/// Cmd-Z, and each step is a whole copy of the value, so the depth is
/// what a session plausibly walks back rather than everything it typed.
const HISTORY_LIMIT: usize = 200;

/// Undo and redo stacks over whole-value snapshots — `T` is whatever the
/// widget has to put back: a line and a cursor, or a buffer and a cursor.
/// Copying the value per step beats tracking edited ranges: the values
/// here are one input line or one rules file, and a wrong range is a
/// corrupted buffer.
#[derive(Debug)]
pub struct History<T> {
    undo: Vec<T>,
    redo: Vec<T>,
    /// The kind of the last recorded edit while its run is still open;
    /// None once anything has ended the run.
    run: Option<EditKind>,
}

impl<T> Default for History<T> {
    fn default() -> Self {
        History { undo: Vec::new(), redo: Vec::new(), run: None }
    }
}

impl<T> History<T> {
    /// Drops every step: the value was replaced wholesale (a reload),
    /// and no snapshot here describes the text on screen any more.
    pub fn clear(&mut self) {
        *self = History::default();
    }

    /// Ends the run in progress without recording anything.
    pub fn end_run(&mut self) {
        self.run = None;
    }

    /// True when an edit of this kind starts a step of its own, rather
    /// than extending the run already open — which is what the caller
    /// asks before paying for a snapshot.
    pub fn opens_step(&self, kind: EditKind) -> bool {
        kind != EditKind::Motion && (kind == EditKind::Other || self.run != Some(kind))
    }

    /// Files a completed edit. `before` is the snapshot [`opens_step`]
    /// asked for, absent when the edit extends the open run. Editing
    /// always abandons the redo stack: what it redid no longer follows.
    ///
    /// [`opens_step`]: History::opens_step
    pub fn record(&mut self, before: Option<T>, kind: EditKind) {
        self.redo.clear();
        if let Some(before) = before {
            self.undo.push(before);
            if self.undo.len() > HISTORY_LIMIT {
                self.undo.remove(0);
            }
        }
        self.run = Some(kind);
    }

    /// Moves one step back (or forward), handing back the state to put
    /// on screen; `current` goes on the opposite stack. None when that
    /// stack is empty.
    pub fn step(&mut self, forward: bool, current: T) -> Option<T> {
        let restored = if forward { self.redo.pop() } else { self.undo.pop() }?;
        if forward {
            self.undo.push(current);
        } else {
            self.redo.push(current);
        }
        // A step is a jump, not typing: the next edit starts a new one.
        self.run = None;
        Some(restored)
    }
}

/// How an action joins the history when it is not applied over a
/// selection: single-character deletions run together, the kills each
/// stand alone, and the rest only move the cursor.
pub fn kind_of(action: EditAction) -> EditKind {
    match action {
        EditAction::Backspace | EditAction::Delete => EditKind::Delete,
        EditAction::KillBackwardWord | EditAction::KillToStart | EditAction::KillToEnd => {
            EditKind::Other
        }
        EditAction::Start
        | EditAction::End
        | EditAction::BufferStart
        | EditAction::BufferEnd
        | EditAction::Backward
        | EditAction::Forward
        | EditAction::Up
        | EditAction::Down
        | EditAction::PageUp
        | EditAction::PageDown
        | EditAction::WordBackward
        | EditAction::WordForward => EditKind::Motion,
    }
}

impl EmacsMap {
    /// The clipboard and history chords. Command and Control are one
    /// accelerator here — C-c copies and C-v pastes as Cmd-C and Cmd-V do
    /// — and the Emacs pair sits beside them: C-y yanks what a kill took,
    /// M-w copies, and C-/ (or C-_) takes back the last edit.
    pub fn clip_action(&self, press: &KeyPress) -> Option<ClipAction> {
        if press.alt && !press.cmd && !press.ctrl {
            return press.key_is('w').then_some(ClipAction::Copy);
        }
        if press.ctrl && !press.cmd && !press.alt {
            if press.key_is('y') {
                return Some(ClipAction::Paste);
            }
            if press.key_is('/') || press.key_is('_') {
                return Some(ClipAction::Undo);
            }
        }
        if press.accel('z') {
            Some(ClipAction::Undo)
        } else if press.accel('Z') {
            Some(ClipAction::Redo)
        } else if press.accel('c') {
            Some(ClipAction::Copy)
        } else if press.accel('x') {
            Some(ClipAction::Cut)
        } else if press.accel('v') {
            Some(ClipAction::Paste)
        } else {
            None
        }
    }

    pub fn action(&self, press: &KeyPress) -> Option<EditAction> {
        if press.alt && !press.cmd && !press.ctrl {
            return if press.key_is('b') {
                Some(EditAction::WordBackward)
            } else if press.key_is('f') {
                Some(EditAction::WordForward)
            } else if press.key_is('v') {
                Some(EditAction::PageUp)
            } else if press.key_is('<') {
                Some(EditAction::BufferStart)
            } else if press.key_is('>') {
                Some(EditAction::BufferEnd)
            } else if press.named() == Some(NamedKey::Backspace) {
                Some(EditAction::KillBackwardWord)
            } else {
                None
            };
        }
        if press.ctrl && !press.cmd && !press.alt {
            return if press.key_is('a') {
                Some(EditAction::Start)
            } else if press.key_is('e') {
                Some(EditAction::End)
            } else if press.key_is('b') {
                Some(EditAction::Backward)
            } else if press.key_is('f') {
                Some(EditAction::Forward)
            } else if press.key_is('p') {
                Some(EditAction::Up)
            } else if press.key_is('n') {
                Some(EditAction::Down)
            } else if press.key_is('h') {
                Some(EditAction::Backspace)
            } else if press.key_is('d') {
                Some(EditAction::Delete)
            } else if press.key_is('w') {
                Some(EditAction::KillBackwardWord)
            } else if press.key_is('u') {
                Some(EditAction::KillToStart)
            } else if press.key_is('k') {
                Some(EditAction::KillToEnd)
            } else {
                None
            };
        }
        match press.named() {
            Some(NamedKey::Home) => Some(EditAction::Start),
            Some(NamedKey::End) => Some(EditAction::End),
            Some(NamedKey::PageUp) => Some(EditAction::PageUp),
            Some(NamedKey::PageDown) => Some(EditAction::PageDown),
            Some(NamedKey::ArrowUp) => Some(EditAction::Up),
            Some(NamedKey::ArrowDown) => Some(EditAction::Down),
            Some(NamedKey::ArrowLeft) => Some(EditAction::Backward),
            Some(NamedKey::ArrowRight) => Some(EditAction::Forward),
            Some(NamedKey::Backspace) => Some(EditAction::Backspace),
            Some(NamedKey::Delete) => Some(EditAction::Delete),
            _ => None,
        }
    }
}

/// The input's whole state, as one undo step.
#[derive(Debug)]
pub struct InputState {
    value: String,
    cursor: usize,
}

pub struct TextInput {
    value: String,
    /// Cursor position in characters, never bytes.
    cursor: usize,
    pub map: EmacsMap,
    history: History<InputState>,
    /// Draw a bullet per character instead of the character. A password
    /// typed into a form is still edited and moved through as text; only
    /// what reaches the screen changes.
    masked: bool,
}

impl TextInput {
    pub fn new(value: String) -> Self {
        let cursor = value.chars().count();
        Self {
            value,
            cursor,
            map: EmacsMap,
            history: History::default(),
            masked: false,
        }
    }

    /// Draws bullets in place of the characters from here on.
    pub fn mask(mut self) -> Self {
        self.masked = true;
        self
    }

    /// What the field puts on screen: the value, or one bullet per
    /// character of it.
    pub fn display_text(&self) -> Cow<'_, str> {
        if self.masked {
            Cow::Owned("\u{2022}".repeat(self.value.chars().count()))
        } else {
            Cow::Borrowed(&self.value)
        }
    }

    pub fn text(&self) -> &str {
        &self.value
    }

    /// Replaces the whole value, leaving the cursor at the end.
    pub fn set_text(&mut self, value: String) {
        self.cursor = value.chars().count();
        self.value = value;
        self.history.clear();
    }

    /// Empties the input as one undoable edit. False when it was empty.
    pub fn clear(&mut self) -> bool {
        if self.value.is_empty() {
            return false;
        }
        let before = self.state();
        self.value.clear();
        self.cursor = 0;
        self.record(before, EditKind::Other);
        true
    }

    /// Cursor position in characters.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    /// Replaces a character range with `text`, leaving the cursor after
    /// it. One undo step of its own, like a paste.
    pub fn replace(&mut self, start: usize, end: usize, text: &str) {
        let before = self.state();
        let bytes = self.byte_at(start)..self.byte_at(end);
        self.value.replace_range(bytes, text);
        self.cursor = start + text.chars().count();
        self.record(before, EditKind::Other);
    }

    fn state(&self) -> InputState {
        InputState { value: self.value.clone(), cursor: self.cursor }
    }

    /// Files an edit that has already been applied. An edit that left the
    /// value alone records nothing and ends the run in progress.
    fn record(&mut self, before: InputState, kind: EditKind) {
        if before.value == self.value {
            self.history.end_run();
            return;
        }
        let opens = self.history.opens_step(kind);
        self.history.record(opens.then_some(before), kind);
    }

    /// Steps back (or forward) through the edit history. False when
    /// there is nothing left in that direction.
    fn step(&mut self, forward: bool) -> bool {
        let current = self.state();
        match self.history.step(forward, current) {
            Some(state) => {
                self.value = state.value;
                self.cursor = state.cursor;
                true
            }
            None => false,
        }
    }

    /// Takes back the last edit, or the last run of typing. False when
    /// there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.step(false)
    }

    pub fn redo(&mut self) -> bool {
        self.step(true)
    }

    /// Inserts at the cursor, dropping control characters (the paste
    /// path). True when anything was inserted. A paste undoes on its
    /// own, however much typing preceded it.
    pub fn insert(&mut self, s: &str) -> bool {
        self.insert_kind(s, EditKind::Other)
    }

    fn insert_kind(&mut self, s: &str, kind: EditKind) -> bool {
        let inserted: String = s.chars().filter(|c| !c.is_control()).collect();
        if inserted.is_empty() {
            return false;
        }
        let before = self.state();
        let at = self.byte_at(self.cursor);
        self.value.insert_str(at, &inserted);
        self.cursor += inserted.chars().count();
        self.record(before, kind);
        true
    }

    fn byte_at(&self, char_index: usize) -> usize {
        self.value
            .char_indices()
            .nth(char_index)
            .map_or(self.value.len(), |(index, _)| index)
    }

    /// Removes a range and puts what it took on the clipboard. A kill is
    /// a cut: C-w, C-u and C-k all feed the clipboard C-y reads back.
    fn kill_chars(&mut self, start: usize, end: usize) {
        let killed = self.value[self.byte_at(start)..self.byte_at(end)].to_string();
        if killed.is_empty() {
            return;
        }
        clipboard::write_text(&killed);
        self.remove_chars(start, end);
    }

    fn remove_chars(&mut self, start: usize, end: usize) {
        let bytes = self.byte_at(start)..self.byte_at(end);
        self.value.replace_range(bytes, "");
        self.cursor = start;
    }

    fn word_start(&self) -> usize {
        let chars: Vec<char> = self.value.chars().collect();
        let mut start = self.cursor;
        while start > 0 && chars[start - 1].is_whitespace() {
            start -= 1;
        }
        while start > 0 && !chars[start - 1].is_whitespace() {
            start -= 1;
        }
        start
    }

    fn word_end(&self) -> usize {
        let chars: Vec<char> = self.value.chars().collect();
        let mut end = self.cursor;
        while end < chars.len() && !chars[end].is_whitespace() {
            end += 1;
        }
        while end < chars.len() && chars[end].is_whitespace() {
            end += 1;
        }
        end
    }

    fn apply(&mut self, action: EditAction) {
        let len = self.value.chars().count();
        match action {
            // A single line has neither vertical motion nor pages, and is
            // the whole buffer; all of those land on its ends.
            EditAction::Start
            | EditAction::Up
            | EditAction::PageUp
            | EditAction::BufferStart => self.cursor = 0,
            EditAction::End | EditAction::Down | EditAction::PageDown | EditAction::BufferEnd => {
                self.cursor = len
            }
            EditAction::Backward => self.cursor = self.cursor.saturating_sub(1),
            EditAction::Forward => self.cursor = (self.cursor + 1).min(len),
            EditAction::WordBackward => self.cursor = self.word_start(),
            EditAction::WordForward => self.cursor = self.word_end(),
            EditAction::Backspace if self.cursor > 0 => {
                self.remove_chars(self.cursor - 1, self.cursor)
            }
            EditAction::Delete if self.cursor < len => {
                self.remove_chars(self.cursor, self.cursor + 1)
            }
            EditAction::KillBackwardWord => {
                self.kill_chars(self.word_start(), self.cursor);
            }
            EditAction::KillToStart => self.kill_chars(0, self.cursor),
            EditAction::KillToEnd => self.kill_chars(self.cursor, len),
            _ => {}
        }
    }

    /// Answers a clipboard or history chord. A single line has no
    /// selection of its own, so the whole value is what copy takes and
    /// what cut leaves behind.
    fn clip(&mut self, action: ClipAction) -> TextInputAction {
        match action {
            ClipAction::Copy => {
                if !self.value.is_empty() {
                    clipboard::write_text(&self.value);
                }
                TextInputAction::Pass
            }
            ClipAction::Cut => {
                if self.value.is_empty() {
                    return TextInputAction::Pass;
                }
                clipboard::write_text(&self.value);
                let before = self.state();
                self.value.clear();
                self.cursor = 0;
                self.record(before, EditKind::Other);
                TextInputAction::Changed
            }
            ClipAction::Paste => match clipboard::read_text() {
                Some(text) if self.insert(&text) => TextInputAction::Changed,
                _ => TextInputAction::Pass,
            },
            ClipAction::Undo | ClipAction::Redo => {
                let stepped =
                    if action == ClipAction::Redo { self.redo() } else { self.undo() };
                if stepped {
                    TextInputAction::Changed
                } else {
                    TextInputAction::Pass
                }
            }
        }
    }

    pub fn key(&mut self, press: &KeyPress) -> TextInputAction {
        if let Some(action) = self.map.clip_action(press) {
            return self.clip(action);
        }
        match press.named() {
            // Escape first clears a non-empty input; a second press cancels.
            Some(NamedKey::Escape) => {
                return if self.clear() { TextInputAction::Changed } else { TextInputAction::Cancel };
            }
            Some(NamedKey::Enter) => return TextInputAction::Submit,
            _ => {}
        }

        if let Some(action) = self.map.action(press) {
            let before = self.state();
            self.apply(action);
            let changed = self.value != before.value;
            let moved = self.cursor != before.cursor;
            self.record(before, kind_of(action));
            return if changed {
                TextInputAction::Changed
            } else if moved {
                TextInputAction::Moved
            } else {
                TextInputAction::Pass
            };
        }
        if !press.plain() {
            return TextInputAction::Pass;
        }
        let Some(typed) = press.text else {
            return TextInputAction::Pass;
        };
        if self.insert_kind(typed, EditKind::Insert) {
            TextInputAction::Changed
        } else {
            TextInputAction::Pass
        }
    }

    /// Draws the input over a pane header. The cursor occupies a full
    /// character cell (including an empty cell at end of input).
    pub fn draw(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
        style: &TextInputStyle,
    ) {
        self.draw_on(canvas, text, m, rect, style.field_bg, style);
    }

    /// The same, over a background of the caller's choosing — for an input
    /// that sits in a row rather than filling one, and reads as a field by
    /// being darker than what surrounds it.
    pub fn draw_on(
        &self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
        background: Color,
        style: &TextInputStyle,
    ) {
        canvas.fill_rect(rect, background);
        let shown = self.display_text();
        let byte_at = |char_index: usize| {
            shown.char_indices().nth(char_index).map_or(shown.len(), |(index, _)| index)
        };
        let x = rect.x + m.pad;
        let baseline = rect.y + (rect.h - m.line_height) / 2.0 + m.ascent;
        let cursor_byte = byte_at(self.cursor);
        let cursor_width = shown[cursor_byte..]
            .chars()
            .next()
            .map(|c| text.measure(&c.to_string(), m.font_size))
            .unwrap_or_else(|| text.measure(" ", m.font_size))
            .max(2.0 * m.scale);
        // Keep the cursor inside the header by dropping complete characters
        // from the left; draw_text clips the remaining tail at the right.
        let available = (rect.w - 2.0 * m.pad - cursor_width).max(0.0);
        let mut visible_char = 0;
        while visible_char < self.cursor {
            let start = byte_at(visible_char);
            if text.measure(&shown[start..cursor_byte], m.font_size) <= available {
                break;
            }
            visible_char += 1;
        }
        let visible_byte = byte_at(visible_char);
        let prefix = &shown[visible_byte..cursor_byte];
        let cursor_x = x + text.measure(prefix, m.font_size);
        // The block hugs the text's line box, not the full header height.
        canvas.fill_rect(
            Rect {
                x: cursor_x,
                y: rect.y + (rect.h - m.line_height) / 2.0,
                w: cursor_width,
                h: m.line_height,
            },
            style.cursor_bg,
        );
        // The glyph under the block cursor is inverted.
        let cursor_end = shown[cursor_byte..]
            .chars()
            .next()
            .map_or(cursor_byte, |c| cursor_byte + c.len_utf8());
        text.draw_text(canvas, prefix, x, baseline, m.font_size, style.text, rect);
        let pen = text.draw_text(
            canvas,
            &shown[cursor_byte..cursor_end],
            cursor_x,
            baseline,
            m.font_size,
            style.cursor_text,
            rect,
        );
        text.draw_text(
            canvas,
            &shown[cursor_end..],
            pen,
            baseline,
            m.font_size,
            style.text,
            rect,
        );
    }
}

#[cfg(test)]
mod tests {
    use winit::keyboard::Key;

    use super::*;

    fn press<'a>(key: &'a Key, text: Option<&'a str>, ctrl: bool) -> KeyPress<'a> {
        modified_press(key, text, ctrl, false)
    }

    fn modified_press<'a>(
        key: &'a Key,
        text: Option<&'a str>,
        ctrl: bool,
        alt: bool,
    ) -> KeyPress<'a> {
        KeyPress {
            key,
            key_unmodified: None,
            text,
            cmd: false,
            shift: false,
            ctrl,
            alt,
        }
    }

    #[test]
    fn emacs_movement_edits_at_the_cursor() {
        let mut input = TextInput::new("ab".into());
        let backward = Key::Character("b".into());
        assert_eq!(
            input.key(&press(&backward, None, true)),
            TextInputAction::Moved
        );

        let inserted = Key::Character("X".into());
        assert_eq!(
            input.key(&press(&inserted, Some("X"), false)),
            TextInputAction::Changed
        );
        assert_eq!(input.text(), "aXb");
    }

    #[test]
    fn a_character_the_layout_types_under_option_goes_into_the_field() {
        let mut input = TextInput::new("me".into());
        let at = Key::Character("@".into());
        let option = winit::event::Modifiers::from(winit::keyboard::ModifiersState::ALT);
        assert_eq!(input.key(&KeyPress::typed(&at, "@", &option)), TextInputAction::Changed);
        assert_eq!(input.text(), "me@");
    }

    #[test]
    fn alt_moves_by_word_and_removes_the_previous_word() {
        let mut input = TextInput::new("one two  three".into());
        let backward = Key::Character("b".into());
        assert_eq!(
            input.key(&modified_press(&backward, None, false, true)),
            TextInputAction::Moved
        );

        let backspace = Key::Named(NamedKey::Backspace);
        assert_eq!(
            input.key(&modified_press(&backspace, None, false, true)),
            TextInputAction::Changed
        );
        assert_eq!(input.text(), "one three");

        let forward = Key::Character("f".into());
        assert_eq!(
            input.key(&modified_press(&forward, None, false, true)),
            TextInputAction::Moved
        );
        let inserted = Key::Character("!".into());
        input.key(&press(&inserted, Some("!"), false));
        assert_eq!(input.text(), "one three!");
    }

    #[test]
    fn buffer_and_page_keys_land_on_the_ends_of_the_line() {
        let mut input = TextInput::new("folder:Race".into());
        let page_up = Key::Character("v".into());
        assert_eq!(
            input.key(&modified_press(&page_up, None, false, true)),
            TextInputAction::Moved
        );
        assert_eq!(input.cursor(), 0);

        // M-> arrives as the character the layout types with Shift.
        let greater = Key::Character(">".into());
        let mut buffer_end = modified_press(&greater, None, false, true);
        buffer_end.shift = true;
        assert_eq!(input.key(&buffer_end), TextInputAction::Moved);
        assert_eq!(input.cursor(), 11);
    }

    #[test]
    fn ctrl_c_copies_and_ctrl_v_pastes() {
        let mut input = TextInput::new("folder:Race".into());
        let copy = Key::Character("c".into());
        assert_eq!(input.key(&press(&copy, None, true)), TextInputAction::Pass);
        assert_eq!(input.text(), "folder:Race");

        let paste = Key::Character("v".into());
        assert_eq!(input.key(&press(&paste, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "folder:Racefolder:Race");
    }

    #[test]
    fn a_kill_cuts_and_ctrl_y_yanks_it_back() {
        let mut input = TextInput::new("folder:Race/Ads".into());
        let start = Key::Character("a".into());
        input.key(&press(&start, None, true));
        // C-k takes the line and leaves it on the clipboard.
        let kill = Key::Character("k".into());
        assert_eq!(input.key(&press(&kill, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "");

        let yank = Key::Character("y".into());
        assert_eq!(input.key(&press(&yank, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "folder:Race/Ads");
    }

    #[test]
    fn alt_w_copies_and_ctrl_w_cuts_the_word_before_the_cursor() {
        let mut input = TextInput::new("one two".into());
        let copy = Key::Character("w".into());
        assert_eq!(
            input.key(&modified_press(&copy, None, false, true)),
            TextInputAction::Pass
        );

        let cut = Key::Character("w".into());
        assert_eq!(input.key(&press(&cut, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "one ");
        // The kill replaced what M-w had copied, and C-y puts it back.
        let yank = Key::Character("y".into());
        input.key(&press(&yank, None, true));
        assert_eq!(input.text(), "one two");
    }

    #[test]
    fn ctrl_z_and_ctrl_slash_both_take_back_the_last_edit() {
        let mut input = TextInput::new(String::new());
        for typed in ["a", "b"] {
            let key = Key::Character(typed.into());
            input.key(&press(&key, Some(typed), false));
        }
        let kill = Key::Character("u".into());
        input.key(&press(&kill, None, true));
        assert_eq!(input.text(), "");

        let undo = Key::Character("z".into());
        assert_eq!(input.key(&press(&undo, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "ab");

        let undo = Key::Character("/".into());
        assert_eq!(input.key(&press(&undo, None, true)), TextInputAction::Changed);
        assert_eq!(input.text(), "");

        let key = Key::Character("z".into());
        let mut redo = press(&key, None, true);
        redo.shift = true;
        assert_eq!(input.key(&redo), TextInputAction::Changed);
        assert_eq!(input.text(), "ab");
    }

    #[test]
    fn german_ctrl_slash_undoes() {
        let mut input = TextInput::new(String::new());
        let a = Key::Character("a".into());
        input.key(&press(&a, Some("a"), false));
        // German types "/" as Shift-7, so C-/ holds Shift.
        let slash = Key::Character("/".into());
        let mut undo = press(&slash, None, true);
        undo.shift = true;
        assert_eq!(input.key(&undo), TextInputAction::Changed);
        assert_eq!(input.text(), "");
    }

    #[test]
    fn typing_undoes_as_one_run_and_a_paste_on_its_own() {
        let mut input = TextInput::new(String::new());
        for typed in ["a", "b"] {
            let key = Key::Character(typed.into());
            input.key(&press(&key, Some(typed), false));
        }
        input.insert("Z");
        assert_eq!(input.text(), "abZ");

        assert!(input.undo());
        assert_eq!(input.text(), "ab");
        assert!(input.undo());
        assert_eq!(input.text(), "");
        assert!(!input.undo());

        assert!(input.redo());
        assert_eq!(input.text(), "ab");
        assert!(input.redo());
        assert_eq!(input.text(), "abZ");
        assert!(!input.redo());
    }

    #[test]
    fn undo_puts_back_a_cleared_input_and_its_cursor() {
        let mut input = TextInput::new("folder:Race/Ads".into());
        let kill = Key::Character("u".into());
        input.key(&press(&kill, None, true));
        assert_eq!(input.text(), "");

        assert!(input.undo());
        assert_eq!(input.text(), "folder:Race/Ads");
        // The cursor comes back where the clear was typed, at the end.
        let inserted = Key::Character("!".into());
        input.key(&press(&inserted, Some("!"), false));
        assert_eq!(input.text(), "folder:Race/Ads!");
    }

#[test]
fn clearing_takes_the_text_in_one_undoable_step() {
    let mut input = TextInput::new("from:me".into());
    assert!(input.clear());
    assert_eq!(input.text(), "");
    assert!(!input.clear());
    assert!(input.undo());
    assert_eq!(input.text(), "from:me");
}

#[test]
fn escape_clears_first_and_cancels_when_empty() {
        let mut input = TextInput::new("folder:Race/Ads ".into());
        let escape = Key::Named(NamedKey::Escape);
        assert_eq!(
            input.key(&press(&escape, None, false)),
            TextInputAction::Changed
        );
        assert_eq!(input.text(), "");
        assert_eq!(
            input.key(&press(&escape, None, false)),
            TextInputAction::Cancel
        );
    }
}
