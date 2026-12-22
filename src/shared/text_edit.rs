//! What an editing pane and the editor behind it exchange: where the
//! cursors are, what the status line says, and an edit made through a
//! panel over text that belongs to someone else.

use std::ops::Range;

/// One cursor and the text it has selected, in buffer coordinates:
/// 0-based line, 0-based character column. `anchor == head` is a bare
/// cursor. The block is drawn at `head`, and the run between the two is
/// filled, so `head` is outside the fill and inside the selection.
///
/// The editor's own editing keeps one of these; an editor driven by a
/// child process hands over as many as that editor has.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caret {
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

/// One run of an editor's status line: text, and whether the editor drew
/// it bold. Kakoune marks the key of a hint that way, and a hint whose
/// keys read like its prose is no hint.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRun {
    pub text: String,
    pub bold: bool,
}

/// An edit made through a panel over the text, for a buffer whose owner
/// is elsewhere. The child editor is told to make it; nothing is written
/// here, since the next report from the child would write over it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEdit {
    /// 0-based line, and the byte range on it the text replaces.
    pub row: usize,
    pub bytes: Range<usize>,
    pub text: String,
}

impl StatusRun {
    pub fn plain(text: impl Into<String>) -> Self {
        StatusRun { text: text.into(), bold: false }
    }
}

/// A selected stretch as (start, end), each a (line, column) pair.
pub type Selection = ((usize, usize), (usize, usize));

impl Caret {
    pub fn at(row: usize, col: usize) -> Self {
        Caret { anchor: (row, col), head: (row, col) }
    }

    /// The selected span as (start, end), in reading order. `None` when
    /// the caret has selected nothing.
    pub fn span(&self) -> Option<Selection> {
        match self.anchor.cmp(&self.head) {
            std::cmp::Ordering::Less => Some((self.anchor, self.head)),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some((self.head, self.anchor)),
        }
    }
}

