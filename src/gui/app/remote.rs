//! The window's end of the control socket.
//!
//! The socket's threads never work the interface. They send an
//! [`Action`](crate::control::Action) through the event loop, and it
//! arrives here, on the one thread allowed to work the window, in the
//! same queue a worker's result arrives in.
//!

use serde_json::json;

use crate::control::{Action, Envelope};

use crate::gui::{App, Dialog};
use crate::gui::widgets::tree::TreeRow;

/// How many rows of a sidebar carry a number, ignoring the structural rows
/// that stand for no folder and the folders every rule left alone.
fn counted_rows(rows: &[TreeRow]) -> usize {
    rows.iter()
        .filter(|row| row.counts.as_ref().is_some_and(|counts| counts.iter().any(|n| *n > 0)))
        .count()
}

impl App {
    /// Answers one request from the control socket.
    pub(super) fn control(&mut self, envelope: Envelope) {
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
        }
    }

    /// What the window is showing, in the shape a script can branch on.
    fn control_status(&self) -> serde_json::Value {
        let selected = self
            .list.messages
            .selected
            .and_then(|id| self.list.messages.rows.iter().find(|row| row.id == id));
        json!({
            "version": env!("CARGO_PKG_VERSION"),
            "theme": self.config.ui.theme,
            "frame": { "width": self.surface.canvas.width, "height": self.surface.canvas.height },
            "scale": self.surface.scale,
            "view": {
                "title": self.list.messages.title,
                "rows": self.list.messages.rows.len(),
                "marked": self.list.messages.marked.len(),
                "threaded": self.list.messages.threaded,
                // Folders with a number a `count` rule put there: a script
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
                // while they are up, so a script that types a recipient and
                // walks on has to know whether they are.
                "completing": self.reader.compose.as_ref().is_some_and(|c| c.state.completing()),
                "editing": self.reader.editors.inline.is_some(),
                "links": self.reader.links.is_some(),
                "picker": self.dialog.as_ref().is_some_and(Dialog::is_picker),
                "windows": self.aux.len(),
            },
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
}
