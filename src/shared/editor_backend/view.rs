//! A running child editor and the [`EditorView`] that draws it.
//!
//! The view keeps a copy of the child's buffer to draw and hit-test, and
//! the child owns the real one. These calls carry each half to the other:
//! a report into the view, a press and the view's size and mouse selection
//! into the child, and an edit a panel over the view made back to the
//! buffer it belongs in.

use super::super::clipboard;
use super::super::draw::Rect;
use super::super::keys::KeyPress;
use super::super::widgets::editor::{EditorView, Measure};
use super::super::widgets::text_input::{ClipAction, EmacsMap};
use super::super::widgets::UiMetrics;
use super::Backend;

impl Backend {
    /// Draws what the child last reported in `view`.
    pub fn show_in(&self, view: &mut EditorView) {
        let state = self.state.clone();
        view.set_driven(state.lines, state.carets, state.status, &state.search);
        view.set_popup(state.popup);
        view.set_prompt(state.status_cursor, state.prompt_menu, state.prompt_info);
        view.set_backend_selections(state.selections);
    }

    /// Hands a press to the child. The system clipboard's paste and copy
    /// chords are answered here: the child pastes as one undo step, and
    /// copies what it has selected.
    pub fn take_press(&self, press: &KeyPress) {
        if EmacsMap.clip_action(press) == Some(ClipAction::Paste) {
            if let Some(text) = clipboard::read_text() {
                self.paste(&text);
            }
            return;
        }
        if press.cmd && press.key_is('c') {
            clipboard::write_text(&self.selected_text());
            return;
        }
        self.send(press);
    }

    /// Lays the child's buffer out in the rows and columns `view` has in
    /// `rect`, and hands it a selection the mouse made in the view.
    pub fn fit(&self, view: &mut EditorView, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let (rows, columns) = view.backend_dimensions(rect, m, text);
        self.resize(rows, columns);
        if let Some(caret) = view.take_selection() {
            self.select(caret);
        }
    }

    /// Makes in the child's buffer an edit a panel over `view` made in the
    /// view's copy of it.
    pub fn take_panel_edit(&self, view: &mut EditorView) {
        if let Some(edit) = view.take_edit() {
            self.edit(&edit);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::widgets::fixtures::press_key as press;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Mutex};

    use winit::keyboard::Key;

    use super::super::{BackendState, Channels, Kind, KeySender};
    use super::*;

    type Log = Arc<Mutex<Vec<String>>>;

    fn backend(state: BackendState, log: &Log) -> Backend {
        let (keys, _keys_out) = std::sync::mpsc::channel();
        let (_states_in, states) = std::sync::mpsc::channel();
        let resized = log.clone();
        let pasted = log.clone();
        let channels = Channels {
            resize: Some(Box::new(move |rows, columns| {
                resized.lock().expect("log").push(format!("resize {rows}x{columns}"))
            })),
            select: None,
            keys: KeySender::queue(keys),
            states,
            alive: Arc::new(AtomicBool::new(true)),
            stop: None,
            edit: None,
            paste: Some(Box::new(move |text, _mode| {
                pasted.lock().expect("log").push(format!("paste {text}"))
            })),
            write: None,
        };
        Backend {
            kind: Kind::Kakoune,
            channels,
            state,
            finished: false,
            dimensions: std::cell::Cell::new((0, 0)),
        }
    }

    #[test]
    fn a_report_replaces_the_views_buffer() {
        let state = BackendState { lines: vec!["one".into(), "two".into()], ..BackendState::default() };
        let log = Log::default();
        let child = backend(state, &log);
        let mut view = EditorView::new("File".into(), "before");
        child.show_in(&mut view);
        assert_eq!(view.text(), "one\ntwo\n");
    }

    #[test]
    fn a_paste_chord_puts_the_clipboard_into_the_child() {
        let log = Log::default();
        let child = backend(BackendState::default(), &log);
        clipboard::write_text("clipped");
        let key = Key::Character("y".into());
        let mut chord = press(&key);
        chord.ctrl = true;
        child.take_press(&chord);
        assert_eq!(*log.lock().expect("log"), vec!["paste clipped".to_string()]);
    }

    #[test]
    fn fitting_tells_the_child_the_size_the_view_draws_at() {
        struct Mono;
        impl Measure for Mono {
            fn measure_str(&self, text: &str, _size: f32) -> f64 {
                text.chars().count() as f64 * 8.0
            }
        }
        let m = UiMetrics {
            font_size: 12.0,
            line_height: 12.0,
            ascent: 9.0,
            ink_height: 12.0,
            scale: 1.0,
            row_height: 20.0,
            header_height: 24.0,
            pad: 8.0,
        };
        let log = Log::default();
        let child = backend(BackendState::default(), &log);
        let mut view = EditorView::new("File".into(), "");
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 300.0 };
        child.fit(&mut view, rect, &m, &Mono);
        let (rows, columns) = view.backend_dimensions(rect, &m, &Mono);
        assert!(rows > 0 && columns > 0);
        assert_eq!(*log.lock().expect("log"), vec![format!("resize {rows}x{columns}")]);
    }
}
