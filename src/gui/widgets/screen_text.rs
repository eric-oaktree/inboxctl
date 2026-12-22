//! Selecting any text on screen.
//!
//! The panes each know how to draw themselves and nothing about each other,
//! so a selection that runs from a folder name through a list row into a
//! message header cannot live in any one of them. It lives here instead,
//! over the runs the frame recorded as it drew them (`font::DrawnText`):
//! whatever the window painted, a drag can take.
//!
//! The selection is held as two window points rather than offsets into a
//! document, because there is no document — there are panes that scroll
//! independently. Points mean the highlight always marks what is under
//! them in the frame being painted, so what is copied is what is shown.
//!
//! Widgets that own their own selection (the body text, the editor, the
//! help topic) keep it: the window only arms this one when no widget
//! claimed the press, and asks them first when Cmd-C is pressed.

use std::ops::Range;

use super::super::draw::{Canvas, Rect};
use super::super::font::{DrawnText, TextRenderer};
use super::editor::Measure;
use super::style;

/// How far the pointer must travel with the button down before a press
/// becomes a selection. Below it a press is a click — on a list row, a
/// folder, a button — and must stay one.
const DRAG_SLOP: f64 = 3.0;

/// The selection highlight is laid over text that is already painted, so
/// it is translucent enough to read through.
const HIGHLIGHT_ALPHA: u8 = 96;

pub struct ScreenSelection {
    /// Where the button went down, and where the pointer is now. Both are
    /// window points; `cursor` is None until the drag passes the slop.
    anchor: Option<(f64, f64)>,
    cursor: Option<(f64, f64)>,
    /// True while the button that set `anchor` is down. A finished
    /// selection keeps its ends but no longer follows the pointer.
    held: bool,
    /// What this window's last frame drew, taken from the renderer as the
    /// frame ended.
    runs: Vec<DrawnText>,
}

/// A point resolved against the drawn runs: which run in reading order,
/// and the byte offset within it.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
struct Spot {
    run: usize,
    offset: usize,
}

impl ScreenSelection {
    pub fn new() -> Self {
        ScreenSelection { anchor: None, cursor: None, held: false, runs: Vec::new() }
    }

    /// Takes the frame just painted; called by the window that painted it,
    /// before the highlight goes on.
    pub fn captured(&mut self, text: &mut TextRenderer) {
        text.take_capture(&mut self.runs);
    }

    /// Arms a selection at a press that no widget claimed for a drag of its
    /// own. The press itself selects nothing — that would swallow clicks —
    /// it only marks where a drag would start from.
    pub fn armed_at(&mut self, x: f64, y: f64) {
        self.anchor = Some((x, y));
        self.cursor = None;
        self.held = true;
    }

    /// Drops both the selection and the armed press.
    pub fn clear(&mut self) -> bool {
        let had = self.cursor.is_some();
        self.anchor = None;
        self.cursor = None;
        self.held = false;
        had
    }

    /// True once a drag has passed the slop and until the button comes up,
    /// so the window knows the pointer is selecting rather than clicking.
    pub fn selecting(&self) -> bool {
        self.held && self.cursor.is_some()
    }

    /// Extends the selection to the pointer. True when the frame has to be
    /// redrawn.
    pub fn drag_to(&mut self, x: f64, y: f64) -> bool {
        let Some((from_x, from_y)) = self.anchor.filter(|_| self.held) else { return false };
        if self.cursor.is_none() && (x - from_x).abs() < DRAG_SLOP && (y - from_y).abs() < DRAG_SLOP
        {
            return false;
        }
        if self.cursor == Some((x, y)) {
            return false;
        }
        self.cursor = Some((x, y));
        true
    }

    /// Ends the drag. The selection stays on screen for the Cmd-C that
    /// usually follows; the next press replaces it.
    pub fn released(&mut self) {
        self.held = false;
        if self.cursor.is_none() {
            self.anchor = None;
        }
    }

    /// The selected text: runs joined by a space along a row and by a line
    /// break between rows, which is how the rows read on screen.
    pub fn text(&self, text: &dyn Measure) -> Option<String> {
        self.cursor?;
        let runs = &self.runs;
        let order = reading_order(runs);
        let (from, to) = self.span(&order, runs, text)?;
        let mut out = String::new();
        let mut previous: Option<&DrawnText> = None;
        for index in from.run..=to.run {
            let run = &runs[order[index]];
            let start = if index == from.run { from.offset } else { 0 };
            let end = if index == to.run { to.offset } else { run.text.len() };
            let Some(piece) = run.text.get(start..end).filter(|piece| !piece.is_empty()) else {
                continue;
            };
            match previous {
                // Two runs a column apart read as two words; two drawn
                // end to end are one string the colors cut in three, and
                // a space between them would not be in what was shown.
                Some(before) if same_row(before.line_top, run) => {
                    let gap = run.x - (before.x + before.width);
                    if gap > text.measure_str(" ", run.size) / 2.0 {
                        out.push(' ');
                    }
                }
                Some(_) => out.push('\n'),
                None => {}
            }
            out.push_str(piece);
            previous = Some(run);
        }
        (!out.is_empty()).then_some(out)
    }

    /// Lays the highlight over the frame, after every pane has drawn.
    pub fn draw(&self, canvas: &mut Canvas, text: &dyn Measure) {
        if self.cursor.is_none() {
            return;
        }
        let runs = &self.runs;
        let order = reading_order(runs);
        let Some((from, to)) = self.span(&order, runs, text) else { return };
        for index in from.run..=to.run {
            let run = &runs[order[index]];
            let start = if index == from.run { from.offset } else { 0 };
            let end = if index == to.run { to.offset } else { run.text.len() };
            let (Some(head), Some(piece)) = (run.text.get(..start), run.text.get(start..end)) else {
                continue;
            };
            let x = run.x + text.measure_str(head, run.size);
            let width = text.measure_str(piece, run.size);
            // The last run of a row inside the selection shows one cell
            // past its end, so a selection running down short rows reads
            // as one block rather than a ragged column.
            let ends_row = index < to.run
                && !same_row(run.line_top, &runs[order[index + 1]]);
            let width = if ends_row { width + text.measure_str(" ", run.size) } else { width };
            if width <= 0.0 {
                continue;
            }
            canvas.blend_rect(
                Rect { x, y: run.top, w: width, h: run.height },
                style().selected_bg,
                HIGHLIGHT_ALPHA,
            );
        }
    }

    /// The selection's two ends as spots in reading order, ordered.
    fn span(
        &self,
        order: &[usize],
        runs: &[DrawnText],
        text: &dyn Measure,
    ) -> Option<(Spot, Spot)> {
        let anchor = self.anchor?;
        let cursor = self.cursor?;
        if order.is_empty() {
            return None;
        }
        let anchor = spot_at(anchor.0, anchor.1, order, runs, text);
        let cursor = spot_at(cursor.0, cursor.1, order, runs, text);
        (anchor != cursor).then(|| (anchor.min(cursor), anchor.max(cursor)))
    }
}

/// Two runs share a row when their line boxes sit at the same height. The
/// runs of one row are drawn from one baseline, so this is an equality with
/// room for the rounding a scaled layout leaves. It reads the line box
/// rather than the visible band: a row the pane cut in half is drawn as a
/// sliver a few pixels from the row below it, and is still not part of it.
fn same_row(line_top: f64, run: &DrawnText) -> bool {
    (line_top - run.line_top).abs() < run.line_height / 2.0
}

/// The drawn runs in the order they read: rows down the window, and within
/// a row left to right. Draw order is close to this already — a pane draws
/// its rows in order — but the panes themselves are drawn one after
/// another, so a selection across two of them would otherwise take one
/// pane's rows before the other's.
fn reading_order(runs: &[DrawnText]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..runs.len()).collect();
    order.sort_by(|&a, &b| {
        let (a, b) = (&runs[a], &runs[b]);
        if same_row(a.line_top, b) {
            a.x.total_cmp(&b.x)
        } else {
            a.line_top.total_cmp(&b.line_top)
        }
    });
    order
}

/// The rows of the ordered runs, as ranges over `order`.
fn rows(order: &[usize], runs: &[DrawnText]) -> Vec<Range<usize>> {
    let mut rows: Vec<Range<usize>> = Vec::new();
    for (index, &run) in order.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if same_row(runs[order[row.start]].line_top, &runs[run]) => {
                row.end = index + 1
            }
            _ => rows.push(index..index + 1),
        }
    }
    rows
}

/// The spot a window point falls on: the run under it, or — for a point in
/// a margin, between panes, or past the last row — the nearest place in
/// reading order, so a drag off the edge of the text still selects up to
/// it.
fn spot_at(x: f64, y: f64, order: &[usize], runs: &[DrawnText], text: &dyn Measure) -> Spot {
    let end = |index: usize| Spot { run: index, offset: runs[order[index]].text.len() };
    let rows = rows(order, runs);
    let Some(last) = rows.last() else { return Spot { run: 0, offset: 0 } };
    let Some(row) = rows
        .iter()
        .find(|row| y < runs[order[row.start]].top + runs[order[row.start]].height)
    else {
        // Below the last row: the point is past all of it.
        return end(last.end - 1);
    };
    if y < runs[order[row.start]].top {
        // In the gap above this row, or above the first: before its text.
        return Spot { run: row.start, offset: 0 };
    }
    for index in row.clone() {
        let run = &runs[order[index]];
        if x < run.x {
            return Spot { run: index, offset: 0 };
        }
        if x <= run.x + run.width {
            return Spot { run: index, offset: offset_in_run(&run.text, run.x, x, text, run.size) };
        }
    }
    end(row.end - 1)
}

/// The byte offset in a run drawn from `run_x` that is nearest to `x`.
/// Character midpoints decide, so the right half of a glyph lands after it.
fn offset_in_run(run: &str, run_x: f64, x: f64, text: &dyn Measure, size: f32) -> usize {
    let mut pen = run_x;
    for (offset, character) in run.char_indices() {
        let advance = text.measure_str(character.encode_utf8(&mut [0; 4]), size);
        if x < pen + advance / 2.0 {
            return offset;
        }
        pen += advance;
    }
    run.len()
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::Mono;
    use super::*;

    /// Fixed-width measurement: every character is 8 px wide.
    fn run(text: &str, x: f64, top: f64) -> DrawnText {
        DrawnText {
            text: text.to_string(),
            x,
            top,
            width: text.chars().count() as f64 * 8.0,
            height: 16.0,
            line_top: top,
            line_height: 16.0,
            size: 14.0,
        }
    }

    /// A row the pane cut in half: drawn as a sliver at the pane's edge,
    /// still a row of its own.
    fn clipped(text: &str, x: f64, top: f64, shown: f64) -> DrawnText {
        DrawnText { top: top + (16.0 - shown), height: shown, ..run(text, x, top) }
    }

    /// A window like the real one: a folder pane on the left and a message
    /// list beside it, each drawing its own rows.
    fn window() -> Vec<DrawnText> {
        vec![
            run("Inbox", 8.0, 32.0),
            run("Archive", 8.0, 48.0),
            run("Ann Kaminski", 200.0, 32.0),
            run("Invoice 41", 360.0, 32.0),
            run("Bo Lind", 200.0, 48.0),
            run("Re: lunch", 360.0, 48.0),
        ]
    }

    fn selection_over_window() -> ScreenSelection {
        let mut selection = ScreenSelection::new();
        selection.runs = window();
        selection
    }

    fn selected(from: (f64, f64), to: (f64, f64)) -> Option<String> {
        let mut selection = selection_over_window();
        selection.armed_at(from.0, from.1);
        assert!(selection.drag_to(to.0, to.1));
        selection.text(&Mono)
    }

    #[test]
    fn a_drag_takes_the_text_under_it() {
        // Across one run: the middle of a sender's name.
        assert_eq!(selected((200.0, 40.0), (232.0, 40.0)).as_deref(), Some("Ann "));
        // Across a whole row, both of its columns.
        assert_eq!(
            selected((200.0, 40.0), (440.0, 40.0)).as_deref(),
            Some("Ann Kaminski Invoice 41"),
        );
    }

    #[test]
    fn a_selection_reads_down_the_window_and_across_the_panes() {
        // From the folder pane into the second row of the list: the runs
        // come out in reading order, not in the order the panes drew them.
        assert_eq!(
            selected((8.0, 40.0), (440.0, 56.0)).as_deref(),
            Some("Inbox Ann Kaminski Invoice 41\nArchive Bo Lind Re: lunch"),
        );
    }

    #[test]
    fn a_drag_off_the_edge_takes_the_rows_it_passed() {
        // Past the right edge of everything, and below the last row.
        assert_eq!(
            selected((360.0, 40.0), (900.0, 900.0)).as_deref(),
            Some("Invoice 41\nArchive Bo Lind Re: lunch"),
        );
    }

    #[test]
    fn a_press_alone_selects_nothing() {
        let mut selection = selection_over_window();
        selection.armed_at(200.0, 40.0);
        assert_eq!(selection.text(&Mono), None);
        // A twitch under the slop is still a click, not a drag.
        assert!(!selection.drag_to(201.0, 41.0));
        assert!(!selection.selecting());
        assert!(selection.drag_to(220.0, 40.0));
        assert!(selection.selecting());
        // The next press drops it.
        assert!(selection.clear());
        assert_eq!(selection.text(&Mono), None);
    }

    #[test]
    fn a_release_ends_the_drag_and_keeps_the_selection() {
        let mut selection = selection_over_window();
        selection.armed_at(200.0, 40.0);
        assert!(selection.drag_to(232.0, 40.0));
        selection.released();
        assert!(!selection.selecting());
        // The pointer wanders off with the button up: nothing follows it.
        assert!(!selection.drag_to(440.0, 56.0));
        assert_eq!(selection.text(&Mono).as_deref(), Some("Ann "));
    }

    #[test]
    fn one_string_drawn_in_several_colors_copies_as_one_word() {
        // What a display rule does to a subject: the match is its own run,
        // drawn hard against the runs either side of it.
        let mut selection = ScreenSelection::new();
        selection.runs = vec![
            run("Invoice ", 200.0, 32.0),
            run("41", 264.0, 32.0),
            run(" is due", 280.0, 32.0),
        ];
        selection.armed_at(200.0, 40.0);
        assert!(selection.drag_to(400.0, 40.0));
        assert_eq!(selection.text(&Mono).as_deref(), Some("Invoice 41 is due"));
    }

    #[test]
    fn a_row_the_pane_cut_in_half_stays_its_own_row() {
        // The list's top row, scrolled until four pixels of it show, and
        // the whole row under it. Drawn four pixels apart; two rows.
        let mut selection = ScreenSelection::new();
        selection.runs = vec![
            clipped("Ann Kaminski", 200.0, 32.0, 4.0),
            run("Bo Lind", 200.0, 48.0),
        ];
        selection.armed_at(200.0, 46.0);
        assert!(selection.drag_to(400.0, 56.0));
        assert_eq!(selection.text(&Mono).as_deref(), Some("Ann Kaminski\nBo Lind"));
    }

    #[test]
    fn a_backwards_drag_reads_the_same_way() {
        let forwards = selected((200.0, 40.0), (440.0, 56.0));
        let backwards = selected((440.0, 56.0), (200.0, 40.0));
        assert_eq!(forwards, backwards);
        // Everything between the two ends in reading order, the folder
        // pane's row included — the same sweep a browser makes.
        assert_eq!(
            forwards.as_deref(),
            Some("Ann Kaminski Invoice 41\nArchive Bo Lind Re: lunch"),
        );
    }
}
