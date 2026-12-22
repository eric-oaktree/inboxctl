//! The window's end of the control socket.
//!
//! The socket's threads never work the interface. They send an
//! [`Action`](crate::control::Action) through the event loop, and it
//! arrives here, on the one thread allowed to work the window, in the
//! same queue a worker's result arrives in.
//!
//! Reading the window is always here. Working it is the demo half, which a
//! release build does not compile: a synthetic press goes through the same
//! `KeyPress` the keyboard produces and a synthetic click through the same
//! handler a mouse button reaches, so a demo exercises the interface
//! itself and never a second copy of it.

use serde_json::json;

use crate::control::{Action, Envelope};

use crate::gui::{App, Dialog};
use crate::gui::widgets::tree::TreeRow;

/// What only a demo build carries: the overlay, the recording, and the
/// presses being worked through.
#[cfg(demo)]
#[derive(Default)]
pub(crate) struct Demo {
    /// The presses and clicks the control socket has put on screen, and
    /// whether it is marking them unasked. See `gui::overlay`.
    pub(crate) overlay: crate::gui::overlay::Overlay,
    /// The recording the control socket started, while one is running.
    pub(crate) recorder: Option<crate::gui::recorder::Recorder>,
    /// When the HTML pane was last pictured for a recording.
    pub(crate) html_still_at: Option<std::time::Instant>,
    /// The line of presses the window is working through, if one arrived.
    pub(crate) run: Option<crate::control::demo::KeyRun>,
}

/// How many rows of a sidebar carry a number, ignoring the structural rows
/// that stand for no folder and the folders every rule left alone.
fn counted_rows(rows: &[TreeRow]) -> usize {
    rows.iter()
        .filter(|row| row.counts.as_ref().is_some_and(|counts| counts.iter().any(|n| *n > 0)))
        .count()
}

impl App {
    /// Answers one request from the control socket.
    pub(super) fn control(
        &mut self,
        event_loop: &winit::event_loop::ActiveEventLoop,
        envelope: Envelope,
    ) {
        let Envelope { action, reply } = envelope;
        match action {
            Action::Ping => reply.ok(json!("pong")),
            Action::Status => {
                let status = self.control_status();
                reply.ok(status);
            }
            Action::MailChanged => {
                // What the end of a run of marks does: the push thread
                // carries the change to the server, the rules see it, and
                // the lists and counts are read again.
                let _ = self.workers.mark.send(crate::gui::workers::MarkCommand::Nudge);
                self.queue_reclassify();
                self.queue_settled_read(true);
                reply.done();
            }
            #[cfg(demo)]
            Action::Demo(action) => self.demo_action(event_loop, action, reply),
        }
        // Without this, a release build has no use for the event loop here
        // and says so.
        let _ = event_loop;
    }

    /// What the window is showing, in the shape a script can branch on.
    fn control_status(&self) -> serde_json::Value {
        let selected = self
            .list.messages
            .selected
            .and_then(|id| self.list.messages.rows.iter().find(|row| row.id == id));
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "demo": cfg!(demo),
            "theme": self.config.ui.theme,
            "frame": { "width": self.surface.canvas.width, "height": self.surface.canvas.height },
            "scale": self.surface.scale,
            "view": {
                "title": self.list.messages.title,
                "rows": self.list.messages.rows.len(),
                "marked": self.list.messages.marked.len(),
                "threaded": self.list.messages.threaded,
                // Folders with a number a `count` rule put there: a take
                // that writes such a rule waits for the pass behind it to
                // reach the sidebar.
                "counted": counted_rows(&self.sidebar.folders.rows),
                "sidebar": match self.sidebar.focus {
                    super::SidebarFocus::Folders => "folders",
                    super::SidebarFocus::Tags => "tags",
                },
            },
            "selected": selected.map(|row| json!({
                "id": row.id,
                "subject": row.subject,
                "from": row.from_addr,
            })),
            // What is over the message pane, so a script knows whether its
            // last keystroke opened what it meant to open.
            "open": {
                "searching": self.list.search.input.is_some(),
                "composing": self.reader.compose.is_some(),
                "stashed": self.reader.stashed.is_some(),
                // The address suggestions take Tab and Enter for their own
                // while they are up, so a take that types a recipient and
                // walks on has to know whether they are.
                "completing": self.reader.compose.as_ref().is_some_and(|c| c.state.completing()),
                "editing": self.reader.editors.inline.is_some(),
                "links": self.reader.links.is_some(),
                "picker": self.dialog.as_ref().is_some_and(Dialog::is_picker),
                "windows": self.aux.len(),
            },
            "recording": self.control_recording(),
            "editing": self.control_editing(),
        })
    }

    /// Where the cursor is in the file open over the message pane, if one
    /// is open.
    ///
    /// A script that walks to a line cannot count key presses to get
    /// there: the editor's Down moves by wrapped row, so a long line takes
    /// several presses and a short one takes a single press. Reading the
    /// line back after each press is what makes the walk exact whatever
    /// the text does, and it is the only thing a script cannot work out
    /// for itself from the file on disk.
    fn control_editing(&self) -> serde_json::Value {
        let Some(inline) = &self.reader.editors.inline else { return serde_json::Value::Null };
        json!({
            "file": inline.file.as_ref().map(super::EditedFile::name),
            "line": inline.editor.row + 1,
            "column": inline.editor.col + 1,
            "lines": inline.editor.line_count(),
            // The header, which a failed save replaces with the parse
            // error: how a script learns that its Cmd-S was refused
            // without reading the file back and guessing.
            "title": inline.editor.title,
            "edited": inline.editor.dirty,
        })
    }

    #[cfg(not(demo))]
    fn control_recording(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    #[cfg(demo)]
    fn control_recording(&self) -> serde_json::Value {
        match &self.demo.recorder {
            Some(_) => json!(true),
            None => json!(false),
        }
    }
}

#[cfg(demo)]
mod demo {
    use std::time::Instant;

    use winit::event::{MouseScrollDelta, TouchPhase};
    use winit::event_loop::ActiveEventLoop;
    use winit::keyboard::{Key, NamedKey, SmolStr};

    use crate::control::Reply;
    use crate::control::demo::{DemoAction, KeyRun, KeySpec, NamedKey as SpecKey};
    use crate::gui::keys::KeyPress;
    use crate::gui::recorder::Recorder;

    use crate::gui::{App, Capture};

    impl App {
        pub(in crate::gui) fn demo_action(
            &mut self,
            event_loop: &ActiveEventLoop,
            action: DemoAction,
            reply: Reply,
        ) {
            let now = Instant::now();
            match action {
                DemoAction::SetOverlay(on) => {
                    self.demo.overlay.standing = on;
                    reply.done();
                }
                DemoAction::Key { spec, overlay } => {
                    if overlay.shown(self.demo.overlay.standing) {
                        self.demo.overlay.press(spec.label(), now);
                    }
                    match self.demo_press(event_loop, &spec) {
                        Ok(()) => reply.done(),
                        Err(error) => reply.failed(error.to_string()),
                    }
                    self.request_redraw();
                }
                DemoAction::Run { presses, overlay } => {
                    // The connection is answered when the last press has
                    // been made, so a script still knows its line is in.
                    self.demo.run = Some(KeyRun {
                        presses: presses.into(),
                        overlay,
                        due: now,
                        reply: Some(reply),
                    });
                    self.drive_demo_run(event_loop, now);
                }
                DemoAction::Move { x, y } => {
                    self.demo_pointer(x, y);
                    reply.done();
                }
                DemoAction::Click { x, y, overlay } => {
                    self.demo_pointer(x, y);
                    if overlay.shown(self.demo.overlay.standing) {
                        self.demo.overlay.click(x * self.surface.scale, y * self.surface.scale, now);
                    }
                    // The same two handlers a mouse button reaches, in the
                    // order a hand reaches them in.
                    match self.pressed() {
                        Ok(()) => {
                            self.left_released();
                            reply.done();
                        }
                        Err(error) => reply.failed(error.to_string()),
                    }
                    self.request_redraw();
                }
                DemoAction::Scroll { dx, dy } => {
                    self.scrolled(
                        MouseScrollDelta::PixelDelta(winit::dpi::PhysicalPosition::new(dx, dy)),
                        TouchPhase::Moved,
                    );
                    reply.done();
                }
                DemoAction::Screenshot { path } => {
                    // Answered from the paint path: the file is promised
                    // once a frame has been shown, and never merely once
                    // one has been asked for.
                    self.surface.capture_to = Some(Capture { path, reply: Some(reply) });
                    self.request_redraw();
                }
                DemoAction::RecordStart { path, fps } => {
                    if self.demo.recorder.is_some() {
                        return reply.failed("a recording is already running");
                    }
                    match Recorder::start(
                        path,
                        self.surface.canvas.width as u32,
                        self.surface.canvas.height as u32,
                        fps,
                    ) {
                        Ok(recorder) => {
                            self.demo.recorder = Some(recorder);
                            reply.done();
                        }
                        Err(error) => reply.failed(error.to_string()),
                    }
                }
                DemoAction::RecordStop => match self.demo.recorder.take() {
                    Some(recorder) => match recorder.finish() {
                        Ok(summary) => reply.ok(summary),
                        Err(error) => reply.failed(error),
                    },
                    None => reply.failed("nothing is being recorded"),
                },
            }
        }

        /// Presses one key on whichever window has the keyboard.
        ///
        /// The press is built, never replayed: winit's own key event
        /// carries platform fields nothing outside winit can fill in. What
        /// it reaches is the same `KeyPress` a real press produces, so
        /// every binding, sequence and text field behaves identically.
        /// Makes every press of the run that is due, and says when the
        /// next one is.
        ///
        /// Called when the run arrives and again from `about_to_wait`,
        /// which is where the window paints: a press that fell due while
        /// the last frame was being painted is made on this pass, so the
        /// run keeps the pace it was written at whatever a frame costs.
        /// The rests are added to the time the press was *due*, never to
        /// the time it was made, so a slow frame is caught up with instead
        /// of being paid twice.
        pub(in crate::gui) fn drive_demo_run(
            &mut self,
            event_loop: &ActiveEventLoop,
            now: Instant,
        ) -> Option<Instant> {
            let mut run = self.demo.run.take()?;
            while run.due <= now {
                let Some((spec, rest)) = run.presses.pop_front() else { break };
                if run.overlay.shown(self.demo.overlay.standing) {
                    self.demo.overlay.press(spec.label(), now);
                }
                if let Err(error) = self.demo_press(event_loop, &spec) {
                    if let Some(reply) = run.reply.take() {
                        reply.failed(error.to_string());
                    }
                    self.surface.owed.mark_main();
                    return None;
                }
                run.due += rest;
            }
            self.surface.owed.mark_main();
            if run.presses.is_empty() && run.due <= now {
                if let Some(reply) = run.reply.take() {
                    reply.done();
                }
                return None;
            }
            let due = run.due;
            self.demo.run = Some(run);
            Some(due)
        }

        fn demo_press(
            &mut self,
            event_loop: &ActiveEventLoop,
            spec: &KeySpec,
        ) -> Result<(), Box<dyn std::error::Error>> {
            let key = winit_key(spec);
            let typed = spec.typed_text();
            let press = KeyPress {
                key: &key,
                key_unmodified: None,
                text: typed.as_deref(),
                cmd: spec.cmd,
                shift: spec.shift,
                ctrl: spec.ctrl,
                alt: spec.alt,
            };
            // A composer or an editor in a window of its own owns the
            // keyboard while it is focused, the same as under a real hand.
            let focused = self
                .aux
                .iter()
                .find(|(_, aux)| aux.window.has_focus())
                .map(|(id, _)| *id);
            match focused {
                Some(window_id) => self.aux_key_press(window_id, press),
                None => self.key_press(event_loop, press),
            }
        }

        /// Puts the pointer at a logical point in the window and lets the
        /// window react to it, so a hover is a hover and a drag is a drag.
        fn demo_pointer(&mut self, x: f64, y: f64) {
            let position = winit::dpi::PhysicalPosition::new(x * self.surface.scale, y * self.surface.scale);
            self.cursor_moved(position);
            self.request_redraw();
        }
    }

    /// The winit key one spec names.
    fn winit_key(spec: &KeySpec) -> Key {
        if let Some(named) = spec.named {
            return Key::Named(match named {
                SpecKey::Enter => NamedKey::Enter,
                SpecKey::Escape => NamedKey::Escape,
                SpecKey::Tab => NamedKey::Tab,
                SpecKey::Backspace => NamedKey::Backspace,
                SpecKey::Delete => NamedKey::Delete,
                SpecKey::Space => NamedKey::Space,
                SpecKey::Up => NamedKey::ArrowUp,
                SpecKey::Down => NamedKey::ArrowDown,
                SpecKey::Left => NamedKey::ArrowLeft,
                SpecKey::Right => NamedKey::ArrowRight,
                SpecKey::Home => NamedKey::Home,
                SpecKey::End => NamedKey::End,
                SpecKey::PageUp => NamedKey::PageUp,
                SpecKey::PageDown => NamedKey::PageDown,
                SpecKey::Function(n) => return Key::Named(function_key(n)),
            });
        }
        match spec.character {
            Some(c) => Key::Character(SmolStr::new(c.to_string())),
            None => Key::Named(NamedKey::Space),
        }
    }

    fn function_key(number: u8) -> NamedKey {
        match number {
            1 => NamedKey::F1,
            2 => NamedKey::F2,
            3 => NamedKey::F3,
            4 => NamedKey::F4,
            5 => NamedKey::F5,
            6 => NamedKey::F6,
            7 => NamedKey::F7,
            8 => NamedKey::F8,
            9 => NamedKey::F9,
            10 => NamedKey::F10,
            11 => NamedKey::F11,
            _ => NamedKey::F12,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn a_named_key_becomes_the_key_winit_would_have_reported() {
            let escape = winit_key(&KeySpec::parse("escape").expect("parses"));
            assert_eq!(escape, Key::Named(NamedKey::Escape));
            let up = winit_key(&KeySpec::parse("up").expect("parses"));
            assert_eq!(up, Key::Named(NamedKey::ArrowUp));
        }

        #[test]
        fn a_character_key_carries_the_character_a_hand_would_have_typed() {
            let upper = KeySpec::parse("M").expect("parses");
            assert_eq!(winit_key(&upper), Key::Character(SmolStr::new("M")));
            assert_eq!(upper.typed_text().as_deref(), Some("M"));

            // A chord names its key in the case it was written in, and
            // types nothing whatever letter that is.
            let chord = KeySpec::parse("cmd-s").expect("parses");
            assert_eq!(winit_key(&chord), Key::Character(SmolStr::new("s")));
            assert!(chord.typed_text().is_none());
            let shifted = KeySpec::parse("cmd-shift-s").expect("parses");
            assert_eq!(winit_key(&shifted), Key::Character(SmolStr::new("S")));
        }

        #[test]
        fn a_function_key_keeps_its_number() {
            assert_eq!(winit_key(&KeySpec::parse("f5").expect("parses")), Key::Named(NamedKey::F5));
        }
    }
}

#[cfg(test)]
mod status_tests {
    use super::*;

    fn row(counts: Option<Vec<u64>>) -> TreeRow {
        TreeRow {
            depth: 0,
            label: "INBOX".to_string(),
            path: "INBOX".to_string(),
            counts,
            has_children: false,
            collapsed: false,
            separator: false,
            paint: Default::default(),
        }
    }

    #[test]
    fn a_sidebar_no_rule_counted_reports_no_counted_folders() {
        let rows = [row(None), row(Some(vec![0])), row(Some(Vec::new()))];
        assert_eq!(counted_rows(&rows), 0);
    }

    #[test]
    fn a_folder_with_a_number_beside_it_is_counted_once() {
        let rows = [row(Some(vec![0, 12])), row(Some(vec![3])), row(None)];
        assert_eq!(counted_rows(&rows), 2);
    }
}
