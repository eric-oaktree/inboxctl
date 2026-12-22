//! The message list: one row per message — unread/flag indicators, date, sender, subject.
//! Rows come pre-sorted (newest first) from the store; the threaded view
//! reorders them into conversations without going back to it.

use std::borrow::Cow;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::time::{Duration, Instant};

use chrono::TimeZone;

use crate::rules::display_rules::{AlignEdge, Part, Rewrite};
use crate::store::ListedRow;
use crate::settings::config::MessageListColumn;

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::super::keys::{KeyFlow, ListAction};
use super::super::theme::paper;
use super::editor::Measure;
use super::scrollbar::Scrollbar;
use super::sync_status::{draw_pane_note, SyncStatuses};
use crate::labels::panes as lb;
use super::{
    clamp_scroll, clip_x, draw_pane_frame_badged, draw_pane_frame_written, draw_text_with_spans, Marker,
    draw_rsuffix, pane_content, part_alignment, part_display, part_rsuffix, reveal_row, rgb, row_at,
    rsuffix_reserve, HeaderTail, UiMetrics,
};

/// A backstop on indentation for threads that fork over and over. Real
/// mail rarely reaches it now that a linear exchange stays in one column.
const MAX_DEPTH: u8 = 6;

/// How much larger than the row's text the unread mark is drawn. A filled
/// circle at body size sits at the weight of a full stop; a quarter up is
/// what makes a column of them scan as marks.
const DOT_SCALE: f32 = 1.25;

/// What an `align` display rule does to the rows on screen: per message
/// and part, the byte offset the stretch opens at and how wide it is.
type AlignGaps = HashMap<(i64, Part), (usize, f64)>;

/// How much wider an `align` action leaves a row's part.
fn gap_width(gaps: &AlignGaps, id: i64, part: Part) -> f64 {
    gaps.get(&(id, part)).map_or(0.0, |&(_, width)| width)
}

/// The room between a subject and the note drawn after it.
fn note_gap(text: &dyn Measure, m: &UiMetrics) -> f64 {
    text.measure_str("  ", m.font_size)
}

/// How far a row's note reaches past its subject, gap included; 0 for a
/// row without one, which shapes nothing.
fn note_width(row: &ListedRow, text: &dyn Measure, m: &UiMetrics) -> f64 {
    row.note.as_deref().map_or(0.0, |note| note_gap(text, m) + text.measure_str(note, m.font_size))
}

/// Where the fold `lines[start]` heads ends: the first line after it
/// drawn no deeper than it. `start + 1` when it heads none.
fn fold_end(lines: &[Line], start: usize) -> usize {
    let depth = lines[start].depth;
    start + 1 + lines[start + 1..].iter().take_while(|line| line.depth > depth).count()
}

/// The count a closed fold writes after its line: how many it hides.
fn fold_width(line: &Line, text: &dyn Measure, m: &UiMetrics) -> f64 {
    if line.folded == 0 {
        return 0.0;
    }
    note_gap(text, m) + text.measure_str(&lb::folded(line.folded), m.font_size)
}

/// One stretchable part found on screen, before the columns are known: the
/// row and part it belongs to, the shared column it lines up on (none for
/// a stretch measured off the right edge), the byte offset the gap opens
/// at, where that lands in the pane, and how wide the text after it is —
/// the room an `rsuffix` run keeps off the right edge counted in, so an
/// `ralign` ends short of the run.
struct Stretchable {
    key: (i64, Part),
    column: Option<usize>,
    at: usize,
    end: f64,
    after: f64,
}

/// Half the width of the strip around a column boundary that grabs the
/// pointer, in logical points.
const COLUMN_GRAB_POINTS: f64 = 4.0;
/// The narrowest a dragged column gets, in logical points.
const MIN_COLUMN_POINTS: f64 = 32.0;
/// A dragged column stops here, so the subject keeps a foothold in the pane.
const MAX_COLUMN_FRACTION: f64 = 0.9;

/// How far a gesture travels, in logical points, before its axis is settled.
const AXIS_SAMPLE_POINTS: f64 = 12.0;
/// A quiet spell this long ends a gesture; the wheel event after it samples
/// afresh. Trackpad momentum arrives in a steady stream well inside this.
const GESTURE_GAP: Duration = Duration::from_millis(180);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Axis {
    Vertical,
    Horizontal,
}

/// A trackpad flick is never pure: a swipe up carries some sideways drift,
/// and following that drift makes the subject column wander while the list
/// moves. So the opening of a gesture is a sample: the deltas accumulate on
/// both axes until there is enough travel to tell the two apart, and from
/// there the larger one holds for the rest of the gesture.
///
/// The sample itself moves both axes. Dropping the smaller one drops real
/// motion — a gesture whose losing axis has nowhere to go would spend its
/// opening events doing nothing at all, which reads as a scroll that starts
/// sluggish — and a sample this short lets only a few pixels of drift by.
struct AxisLock {
    /// Travel so far this gesture, in physical pixels, vertical then
    /// horizontal. Both stop growing once the axis is settled.
    sampled: (f64, f64),
    settled: Option<Axis>,
    /// When the last wheel event arrived, for spotting the gap between one
    /// gesture and the next.
    seen: Option<Instant>,
}

impl AxisLock {
    fn new() -> Self {
        AxisLock { sampled: (0.0, 0.0), settled: None, seen: None }
    }

    /// The pair `(vertical, horizontal)` to apply, with the losing axis
    /// zeroed. `started` is the platform saying fingers just went down.
    fn apply(
        &mut self,
        vertical: f64,
        horizontal: f64,
        started: bool,
        now: Instant,
        m: &UiMetrics,
    ) -> (f64, f64) {
        let quiet =
            self.seen.is_some_and(|seen| now.saturating_duration_since(seen) >= GESTURE_GAP);
        if started || quiet {
            *self = AxisLock::new();
        }
        self.seen = Some(now);
        if self.settled.is_none() {
            self.sampled.0 += vertical.abs();
            self.sampled.1 += horizontal.abs();
            let (up, across) = self.sampled;
            if up.max(across) >= AXIS_SAMPLE_POINTS * m.scale {
                self.settled =
                    Some(if up >= across { Axis::Vertical } else { Axis::Horizontal });
            }
        }
        match self.settled {
            None => (vertical, horizontal),
            Some(Axis::Vertical) => (vertical, 0.0),
            Some(Axis::Horizontal) => (0.0, horizontal),
        }
    }
}

/// The columns whose right edge the reader can drag. The indicators are
/// sized by their glyphs, and the subject takes whatever is left — running
/// past the pane's edge, where horizontal scrolling reaches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Column {
    Date,
    From,
}

impl Column {
    fn field(self) -> Field {
        match self { Self::Date => Field::Date, Self::From => Field::From }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Unread,
    Flag,
    Date,
    From,
    Subject,
    Folder,
    Attachment,
    /// The row id the store keeps the message under.
    DbId,
    /// A column the configuration named `:something`, addressed by its
    /// place in [`MessagesList::customs`]. What it holds per row comes
    /// from the display rules.
    Custom(usize),
}

/// How many fields the message itself answers; the custom columns are
/// numbered from here on.
const BUILTIN_FIELDS: usize = 8;

impl Field {
    fn parse(name: &str, customs: &[String]) -> Self {
        let name = name.trim_start_matches('-');
        if let Some(custom) = crate::settings::config::custom_column_name(name) {
            let index = customs
                .iter()
                .position(|column| *column == custom)
                .expect("custom columns are read off the same format");
            return Self::Custom(index);
        }
        match name {
            "unread" => Self::Unread,
            "flag" => Self::Flag,
            "date" => Self::Date,
            "from" => Self::From,
            "subject" => Self::Subject,
            "folder" => Self::Folder,
            "attachment" => Self::Attachment,
            "db_id" => Self::DbId,
            _ => unreachable!("validated message-list field"),
        }
    }

    /// Where the field's cell is in [`Widths::cells`].
    fn index(self) -> usize {
        match self {
            Self::Unread => 0,
            Self::Flag => 1,
            Self::Date => 2,
            Self::From => 3,
            Self::Subject => 4,
            Self::Folder => 5,
            Self::Attachment => 6,
            Self::DbId => 7,
            Self::Custom(index) => BUILTIN_FIELDS + index,
        }
    }
}

#[derive(Clone, Copy, Debug, Default)]
struct Cell {
    x: f64,
    width: f64,
    gap: f64,
    right: bool,
    present: bool,
}

impl Cell {
    fn text_x(self, width: f64) -> f64 {
        self.x + if self.right { self.width - width } else { 0.0 }
    }
}

struct Widths {
    from: f64,
    cells: Vec<Cell>,
}

impl Widths {
    fn cell(&self, field: Field) -> Cell {
        self.cells[field.index()]
    }
}

/// One painted line: which row it shows, how far it is indented, and what
/// the guide lines around it look like.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Line {
    pub row: usize,
    pub depth: u8,
    /// The branch this line sits on continues below it, so its vertical
    /// guide runs the full height of the row instead of stopping halfway.
    pub branch_continues: bool,
    /// Draw the tick into the subject: this line either steps in from the
    /// message it answers, or is the last one on its branch.
    pub tick: bool,
    /// One bit per ancestor column whose branch continues past this line —
    /// the columns that need a vertical guide drawn through it.
    pub trunks: u8,
    /// How many lines a closed fold hides under this one; 0 when none.
    pub folded: u32,
}

pub struct MessagesList {
    /// Pane title; names the source ("folder Work/Clients").
    pub title: String,
    /// True when `title` is a query the reader typed rather than a name the
    /// window chose for a folder, an account or a tag. A query is written
    /// into the bar as typed: upcasing it would show a query that is not
    /// the one running.
    pub title_as_written: bool,
    pub rows: Vec<ListedRow>,
    /// Conversation grouping (`o t`). Off, every row is its own line in the
    /// order the store returned.
    pub threaded: bool,
    /// Title-bar width the window keeps for itself beside the count.
    header_reserved: f64,
    /// The painted lines, as positions into `rows`. Rebuilt when the rows or
    /// the threading toggle change, so a frame only ever reads it.
    lines: Vec<Line>,
    /// Every line, closed folds included: what [`Self::lines`] is cut from
    /// when a fold opens or closes, without arranging the threads again.
    arranged: Vec<Line>,
    /// `z r` and `z m`: a fold whose line sits this deep or deeper is
    /// closed. `None` leaves every fold open.
    fold_level: Option<u8>,
    /// The folds `z c`, `z o` and `z z` closed (true) or opened (false)
    /// against `fold_level`, by the id of the message heading them.
    fold_overrides: HashMap<i64, bool>,
    pub selected: Option<i64>,
    /// Space-marked message ids; a non-empty set narrows `M` actions
    /// from the whole view to the marked messages.
    pub marked: HashSet<i64>,
    pub scroll: f64,
    /// How far the subject column is scrolled left, for subjects that outrun
    /// the pane. The columns left of it stay where they are.
    pub h_scroll: f64,
    pub scrollbar: Scrollbar,
    /// Where each account's synchronization has got to. A first pass and a
    /// failure are otherwise indistinguishable from quiet mail, so the
    /// foremost of them stays in the pane title, and stands in for the row
    /// list while there are no rows.
    pub sync: SyncStatuses,
    /// Address-book colors (lowercased address -> color) for senders.
    pub address_colors: HashMap<String, Color>,
    /// Display-rule rewrites for the loaded rows (message id -> rewrite),
    /// computed by the app when rows or rules change.
    rewrites: HashMap<i64, Rewrite>,
    /// Dragged column widths, as fractions of the pane's content width so
    /// they survive a resize. A column left unset keeps its measured width.
    date_fraction: Option<f64>,
    from_fraction: Option<f64>,
    /// The column boundary the pointer is dragging.
    dragging: Option<Column>,
    /// Each painted line's subject width past the subject's left edge, indent
    /// included, or `NAN` where it has not been measured yet. Shaping a
    /// subject is the costly part of a frame, so a line is measured the first
    /// time it is needed and kept until the lines or the font size change.
    subject_widths: Vec<f64>,
    /// The part of each of `subject_widths` the row's note takes, its gap
    /// from the subject included; 0 for a row without a note.
    note_widths: Vec<f64>,
    /// The font size `subject_widths` holds measurements for.
    measured_at: f32,
    /// The axis the gesture in progress moves along.
    axis: AxisLock,
    format: Vec<MessageListColumn>,
    /// The custom columns `format` names, in drawing order. A row's text
    /// for one of them comes from a `column` display rule.
    customs: Vec<String>,
    /// The widest text each custom column holds across the loaded rows,
    /// and the font size it was measured at. Shaping every row's columns
    /// afresh on each frame is the cost this avoids; the values only move
    /// when the rewrites, the rows, the format or the font size do.
    custom_widths: RefCell<Option<(f32, Vec<f64>)>>,
    date_format: String,
    date_probe: String,
}

impl MessagesList {
    pub fn new() -> Self {
        MessagesList {
            title: lb::MESSAGES_TITLE.to_string(),
            title_as_written: false,
            rows: Vec::new(),
            threaded: false,
            header_reserved: 0.0,
            lines: Vec::new(),
            arranged: Vec::new(),
            fold_level: None,
            fold_overrides: HashMap::new(),
            selected: None,
            marked: HashSet::new(),
            scroll: 0.0,
            h_scroll: 0.0,
            scrollbar: Scrollbar::new(),
            sync: SyncStatuses::new(),
            address_colors: HashMap::new(),
            rewrites: HashMap::new(),
            date_fraction: None,
            from_fraction: None,
            dragging: None,
            subject_widths: Vec::new(),
            note_widths: Vec::new(),
            measured_at: 0.0,
            axis: AxisLock::new(),
            format: vec![
                MessageListColumn::Group(vec!["unread".into(), "flag".into()]),
                MessageListColumn::Field("date".into()),
                MessageListColumn::Field("from".into()),
                MessageListColumn::Field("subject".into()),
            ],
            customs: Vec::new(),
            custom_widths: RefCell::new(None),
            date_format: "%Y-%m-%d %H:%M".into(),
            date_probe: "0000-00-00 00:00".into(),
        }
    }

    fn content_height(&self, m: &UiMetrics) -> f64 {
        self.lines.len() as f64 * m.row_height
    }

    /// The rewrite for a message, for panes that show the same row.
    pub fn rewrite(&self, id: i64) -> Option<&Rewrite> {
        self.rewrites.get(&id)
    }

    pub fn set_rewrites(&mut self, rewrites: HashMap<i64, Rewrite>) {
        self.rewrites = rewrites;
        // Prefixes and suffixes change how wide the rows are.
        self.subject_widths.clear();
        // So does the text the rules put in the custom columns.
        self.custom_widths.replace(None);
    }

    pub fn configure(&mut self, ui: &crate::settings::config::Ui) {
        if self.format == ui.message_list_format
            && self.date_format == ui.message_list_date_format
        {
            return;
        }
        self.format.clone_from(&ui.message_list_format);
        self.customs = ui.custom_columns();
        self.custom_widths.replace(None);
        self.date_format.clone_from(&ui.message_list_date_format);
        self.date_probe = format_date(978220740, &self.date_format);
        self.h_scroll = 0.0;
        self.dragging = None;
    }

    fn widths(&self, content: Rect, text: &dyn Measure, m: &UiMetrics) -> Widths {
        let minimum = MIN_COLUMN_POINTS * m.scale;
        let dragged = |fraction: Option<f64>, measured: f64| match fraction {
            Some(fraction) => (fraction * content.w).max(minimum),
            None => measured,
        };
        let date = text.measure_str(&self.date_probe, m.font_size) + m.pad;
        let date_width = dragged(self.date_fraction, date);
        let from_width = dragged(self.from_fraction, (content.w * 0.28).max(date));
        let custom = self.custom_widths(text, m);
        let slots = BUILTIN_FIELDS + self.customs.len();
        let mut cells = vec![Cell::default(); slots];
        let mut entries = Vec::with_capacity(slots);
        let mut after_bar = false;
        for column in &self.format {
            if matches!(column, MessageListColumn::Field(field) if field == "|") {
                after_bar = true;
                continue;
            }
            let fields = column.fields();
            let opened = entries.len();
            for name in fields {
                let field = Field::parse(name, &self.customs);
                let width = match field {
                    Field::Unread => text.measure_str("● ", m.font_size),
                    Field::Flag => text.measure_str("⚑", m.font_size),
                    Field::Attachment => text.measure_str("📎", m.font_size),
                    Field::Date => (date_width - m.pad).max(0.0),
                    Field::From => (from_width - m.pad).max(0.0),
                    Field::Folder => (content.w * 0.2).max(minimum),
                    // Digits share one advance in the list font, so the
                    // widest id is as many zeros as it has digits.
                    Field::DbId => {
                        let widest = self.rows.iter().map(|row| row.id).max().unwrap_or(0);
                        text.measure_str(&"0".repeat(widest.to_string().len()), m.font_size)
                    }
                    Field::Subject => 0.0,
                    // A custom column is as wide as the widest text the
                    // rules put in it.
                    Field::Custom(index) => custom[index],
                };
                // No rule filled this column for anything on screen, so
                // there is nothing to make room for: a column the current
                // view never uses takes none of its width.
                if matches!(field, Field::Custom(_)) && width <= 0.0 {
                    continue;
                }
                entries.push((field, width, 0.0, after_bar));
                cells[field.index()] = Cell {
                    right: name.starts_with('-'),
                    present: true,
                    ..Cell::default()
                };
            }
            // The fields of one column share their space; the padding gap
            // goes after the last of them that is drawn at all.
            if let Some((_, _, gap, _)) = entries[opened..].last_mut() {
                *gap = m.pad;
            }
        }
        let fixed: f64 = entries.iter().map(|(_, width, gap, _)| width + gap).sum();
        let available = (content.w - m.pad).max(0.0);
        if fixed > available {
            let ratio = available / fixed;
            for (_, width, gap, _) in &mut entries {
                *width *= ratio;
                *gap *= ratio;
            }
        }
        let room = (available - fixed).max(0.0);

        for (field, width, _, _) in &mut entries {
            if *field == Field::Subject {
                *width = room;
            }
        }
        let trailing: f64 = entries.iter()
            .filter(|entry| entry.3)
            .map(|entry| entry.1 + entry.2)
            .sum();
        let mut x = content.x + m.pad;
        let mut started_right = false;
        for (field, width, gap, right) in entries {
            if right && !started_right {
                x = x.max(content.right() - trailing);
                started_right = true;
            }
            cells[field.index()].x = x;
            cells[field.index()].width = width;
            cells[field.index()].gap = gap;
            x += width + gap;
        }
        Widths {
            from: cells[Field::From.index()].width + m.pad,
            cells,
        }
    }

    /// The widest text each custom column holds across the loaded rows,
    /// measured once per set of rewrites and font size.
    fn custom_widths(&self, text: &dyn Measure, m: &UiMetrics) -> Vec<f64> {
        let mut cached = self.custom_widths.borrow_mut();
        if let Some((size, widths)) = cached.as_ref()
            && *size == m.font_size && widths.len() == self.customs.len() {
                return widths.clone();
            }
        let mut widths = vec![0.0_f64; self.customs.len()];
        if !self.customs.is_empty() {
            // A column holds a handful of distinct texts over a folder of
            // thousands of rows, so each one is shaped once.
            let mut measured: HashMap<&str, f64> = HashMap::new();
            for row in &self.rows {
                let Some(rewrite) = self.rewrites.get(&row.id) else { continue };
                for (index, name) in self.customs.iter().enumerate() {
                    let Some(value) = rewrite.column(name) else { continue };
                    let width = *measured
                        .entry(value.text.as_str())
                        .or_insert_with(|| text.measure_str(&value.text, m.font_size));
                    widths[index] = widths[index].max(width);
                }
            }
        }
        *cached = Some((m.font_size, widths.clone()));
        widths
    }

    fn column_x(&self, _content: Rect, widths: &Widths, column: Column, _m: &UiMetrics) -> f64 {
        widths.cell(column.field()).x
    }

    /// Where a column's boundary is drawn and grabbed: down the middle of
    /// the padding gap that separates it from the next column.
    fn boundary_x(&self, content: Rect, widths: &Widths, column: Column, m: &UiMetrics) -> f64 {
        let _ = (content, m);
        let cell = widths.cell(column.field());
        cell.x + cell.width + cell.gap / 2.0
    }

    /// The lines the pane is showing at the current vertical scroll, with a
    /// row of slack at each end for the ones half in view.
    fn visible_lines(&self, view: f64, m: &UiMetrics) -> Range<usize> {
        if m.row_height <= 0.0 {
            return 0..self.lines.len();
        }
        let first = (self.scroll / m.row_height).floor().max(0.0) as usize;
        let last = ((self.scroll + view) / m.row_height).ceil().max(0.0) as usize;
        let end = last.min(self.lines.len());
        first.min(end)..end
    }

    /// The band the display rules are measured over: the rows on screen with
    /// a screenful of them either side. An `align` column taken off the
    /// visible band alone moves on every scroll tick, as the row that sets
    /// the column slides in and out of view; over three screens it holds
    /// still until the reader has left the row a whole screen behind.
    fn context_lines(&self, view: f64, m: &UiMetrics) -> Range<usize> {
        let visible = self.visible_lines(view, m);
        let span = visible.end - visible.start;
        let start = visible.start.saturating_sub(span);
        let end = visible.end.saturating_add(span).min(self.lines.len());
        start..end
    }

    /// The lines the pane can draw a rewrite for: the band on screen with a
    /// screenful either side, the same one an `align` column is measured
    /// over. Display rules are evaluated over this and no further, so a
    /// folder of ten thousand rows costs the rules a screenful of work.
    pub fn context_band(&self, rect: Rect, m: &UiMetrics) -> Range<usize> {
        self.context_lines(pane_content(rect, m).h, m)
    }

    /// The lines on screen, with the row of slack at each end that the
    /// half-visible ones need.
    pub fn visible_band(&self, rect: Rect, m: &UiMetrics) -> Range<usize> {
        self.visible_lines(pane_content(rect, m).h, m)
    }

    /// The message ids in `band`, for the rules to be evaluated over.
    pub fn band_ids(&self, band: Range<usize>) -> Vec<i64> {
        let band = band.start.min(self.lines.len())..band.end.min(self.lines.len());
        self.lines[band].iter().map(|line| self.rows[line.row].id).collect()
    }

    /// Measures whatever of `lines` has not been measured yet, so the callers
    /// that follow read [`Self::subject_widths`] without shaping anything. A
    /// frame asks for the band it is about to paint, which leaves one subject
    /// to shape per row newly scrolled into view.
    fn measure_subjects(&mut self, lines: Range<usize>, text: &dyn Measure, m: &UiMetrics) {
        if self.measured_at != m.font_size || self.subject_widths.len() != self.lines.len() {
            self.subject_widths = vec![f64::NAN; self.lines.len()];
            self.note_widths = vec![0.0; self.lines.len()];
            self.measured_at = m.font_size;
        }
        // Measured on the first row that needs it, so a frame whose band is
        // already measured shapes nothing at all.
        let mut indent_step = None;
        for index in lines {
            if !self.subject_widths[index].is_nan() {
                continue;
            }
            let step = *indent_step.get_or_insert_with(|| text.measure_str("  ", m.font_size));
            let line = self.lines[index];
            let row = &self.rows[line.row];
            let (subject, ..) = part_display(self.rewrites.get(&row.id), Part::Msg, &row.subject);
            let note = note_width(row, text, m) + fold_width(&line, text, m);
            self.note_widths[index] = note;
            self.subject_widths[index] =
                f64::from(line.depth) * step + text.measure_str(&subject, m.font_size) + note;
        }
    }

    /// The widest of `lines` past the subject's left edge — indent, any
    /// `align` stretch and the room an `rsuffix` run keeps off the right
    /// included. Only the rows on screen count: one long subject a
    /// thousand rows down should not open up sideways room over the rows
    /// the reader is on. The stretch is added on top of the memoized
    /// widths rather than baked into them: it is measured over the band
    /// on screen, so it moves when the band does.
    fn subject_extent(
        &mut self,
        lines: Range<usize>,
        gaps: &AlignGaps,
        text: &dyn Measure,
        m: &UiMetrics,
    ) -> f64 {
        self.measure_subjects(lines.clone(), text, m);
        self.lines[lines.clone()]
            .iter()
            .zip(&self.subject_widths[lines])
            .map(|(line, width)| {
                let id = self.rows[line.row].id;
                let run = part_rsuffix(self.rewrites.get(&id), Part::Msg);
                width + gap_width(gaps, id, Part::Msg) + rsuffix_reserve(run, text, m)
            })
            .fold(0.0, f64::max)
    }

    /// How much every row on screen stretches its `align` gap, and where.
    /// An `align` column is the rightmost gap end among the rows the same
    /// action matched over [`Self::context_lines`] — the screen and a
    /// screenful either side, so the column survives a scroll — while
    /// `ralign` measures back from the right edge of the part's own column,
    /// so the text after the gap ends there — or at the left edge of the
    /// row's `rsuffix` run, where the part has one.
    fn align_gaps(
        &self,
        content: Rect,
        widths: &Widths,
        text: &dyn Measure,
        m: &UiMetrics,
    ) -> AlignGaps {
        let mut gaps = AlignGaps::new();
        if self.rewrites.is_empty() {
            return gaps;
        }
        let from_x = self.column_x(content, widths, Column::From, m);
        let subject_x = widths.cell(Field::Subject).x;
        let indent_step = text.measure_str("  ", m.font_size);
        let mut found: Vec<Stretchable> = Vec::new();
        let mut columns: HashMap<(usize, Part), f64> = HashMap::new();
        for line in &self.lines[self.context_lines(content.h, m)] {
            let row = &self.rows[line.row];
            let Some(rewrite) = self.rewrites.get(&row.id) else { continue };
            let from = row.from_name.as_deref().unwrap_or(&row.from_addr);
            let subject_origin = subject_x + f64::from(line.depth) * indent_step;
            for (part, value, origin) in
                [(Part::From, from, from_x), (Part::Msg, row.subject.as_str(), subject_origin)]
            {
                let (display, ..) = part_display(Some(rewrite), part, value);
                let Some((alignment, at)) = part_alignment(Some(rewrite), part, &display) else {
                    continue;
                };
                let column_id =
                    (alignment.edge() == AlignEdge::Column).then(|| alignment.id());
                let end = origin + text.measure_str(&display[..at], m.font_size);
                let after = text.measure_str(&display[at..], m.font_size);
                if let Some(id) = column_id {
                    let column = columns.entry((id, part)).or_insert(end);
                    *column = column.max(end);
                }
                let reserve = rsuffix_reserve(part_rsuffix(Some(rewrite), part), text, m);
                found.push(Stretchable {
                    key: (row.id, part),
                    column: column_id,
                    at,
                    end,
                    after: after + reserve,
                });
            }
        }
        for found in found {
            let (_, part) = found.key;
            let target = match found.column {
                Some(id) => columns.get(&(id, part)).copied().unwrap_or(found.end),
                None => {
                    let right = match part {
                        Part::From => from_x + widths.from,
                        Part::Msg => widths.cell(Field::Subject).x + widths.cell(Field::Subject).width + m.pad,
                    };
                    right - m.pad - found.after
                }
            };
            gaps.insert(found.key, (found.at, (target - found.end).max(0.0)));
        }
        gaps
    }

    /// The space a row's subject has before it reaches the pane's edge.
    fn subject_room(&self, content: Rect, widths: &Widths, m: &UiMetrics) -> f64 {
        let _ = (content, m);
        widths.cell(Field::Subject).width + m.pad
    }

    /// How far a subject `width` wide moves left under the current
    /// horizontal scroll: no further than it overruns the room left for it,
    /// so a row that already fits stays where it is while a longer one
    /// beside it slides.
    fn subject_shift(&self, width: f64, room: f64, m: &UiMetrics) -> f64 {
        self.h_scroll.min((width + m.pad - room).max(0.0))
    }

    /// How wide the rows on screen are altogether; past the pane's width,
    /// the difference is what horizontal scrolling covers.
    fn content_width(
        &mut self,
        content: Rect,
        widths: &Widths,
        gaps: &AlignGaps,
        text: &dyn Measure,
        m: &UiMetrics,
    ) -> f64 {
        let lines = self.visible_lines(content.h, m);
        if !widths.cell(Field::Subject).present || widths.cell(Field::Subject).right {
            return content.w;
        }
        content.w + (self.subject_extent(lines, gaps, text, m) - widths.cell(Field::Subject).width).max(0.0)
    }

    /// The column boundary at `(x, y)`, if the pointer is over one.
    pub fn column_at(
        &self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> Option<Column> {
        let content = pane_content(rect, m);
        if !content.contains(x, y) {
            return None;
        }
        let widths = self.widths(content, text, m);
        let grab = COLUMN_GRAB_POINTS * m.scale;
        [Column::Date, Column::From]
            .into_iter()
            .find(|&column| widths.cell(column.field()).present && (x - self.boundary_x(content, &widths, column, m)).abs() <= grab)
    }

    /// True when the press landed on a column boundary and started a drag.
    pub fn column_pressed(
        &mut self,
        x: f64,
        y: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) -> bool {
        self.dragging = self.column_at(x, y, rect, m, text);
        self.dragging.is_some()
    }

    pub fn dragging_column(&self) -> bool {
        self.dragging.is_some()
    }

    /// Resizes the column being dragged so its boundary follows the pointer.
    pub fn column_dragged(&mut self, x: f64, rect: Rect, m: &UiMetrics, text: &dyn Measure) {
        let Some(column) = self.dragging else { return };
        let content = pane_content(rect, m);
        if content.w <= 0.0 {
            return;
        }
        let widths = self.widths(content, text, m);
        let left = self.column_x(content, &widths, column, m);
        let gap = widths.cell(column.field()).gap;
        let width = (x + m.pad - gap / 2.0 - left).max(MIN_COLUMN_POINTS * m.scale);
        let fraction = (width / content.w).min(MAX_COLUMN_FRACTION);
        match column {
            Column::Date => self.date_fraction = Some(fraction),
            Column::From => self.from_fraction = Some(fraction),
        }
    }

    /// The dragged column widths, as `(date, from)` fractions of the pane's
    /// content width. A column the reader never dragged is `None`.
    pub fn column_fractions(&self) -> (Option<f64>, Option<f64>) {
        (self.date_fraction, self.from_fraction)
    }

    /// Puts back widths dragged in an earlier session.
    pub fn set_column_fractions(&mut self, date: Option<f64>, from: Option<f64>) {
        self.date_fraction = date;
        self.from_fraction = from;
    }

    /// True when a column drag ended here.
    pub fn column_released(&mut self) -> bool {
        self.dragging.take().is_some()
    }

    /// `o t`: flips conversation grouping and keeps the reader on the same
    /// message, wherever grouping moved it.
    pub fn toggle_threading(&mut self, rect: Rect, m: &UiMetrics) {
        self.threaded = !self.threaded;
        self.rebuild_lines();
        if let Some(position) = self.selected_line() {
            self.scroll_line_into_view(position, rect, m);
        }
    }

    /// Recomputes [`Self::lines`] from `rows`. Flat, that is the rows as the
    /// store returned them; threaded, conversations in the order of their
    /// newest message, each walked as a reply tree from the message that
    /// opened it.
    fn rebuild_lines(&mut self) {
        self.subject_widths.clear();
        self.custom_widths.replace(None);
        self.lines.clear();
        self.arranged.clear();
        self.lines.reserve(self.rows.len());
        if !self.threaded {
            self.lines.extend((0..self.rows.len()).map(|row| Line {
                row,
                depth: 0,
                branch_continues: false,
                tick: false,
                trunks: 0,
                folded: 0,
            }));
            return;
        }
        // Rows arrive newest first, so where a thread is first seen is where
        // its newest message sat: grouping in place keeps conversations in
        // the order the flat list would have shown their newest messages in.
        let mut threads: Vec<Vec<usize>> = Vec::new();
        let mut thread_of: HashMap<i64, usize> = HashMap::new();
        for (index, row) in self.rows.iter().enumerate() {
            match thread_of.get(&row.thread_id) {
                Some(&thread) => threads[thread].push(index),
                None => {
                    thread_of.insert(row.thread_id, threads.len());
                    threads.push(vec![index]);
                }
            }
        }
        for thread in &mut threads {
            thread.sort_by_key(|&index| (self.rows[index].date, self.rows[index].id));
            self.push_thread(thread);
        }
        self.arranged = std::mem::take(&mut self.lines);
        self.cut_folds();
    }

    /// Cuts [`Self::lines`] from [`Self::arranged`], leaving out what the
    /// closed folds hide, and traces the guides over what is left. A
    /// selection inside a closed fold moves to the line heading it.
    fn cut_folds(&mut self) {
        self.subject_widths.clear();
        self.lines.clear();
        if self.fold_level.is_none() && self.fold_overrides.is_empty() {
            self.lines.extend_from_slice(&self.arranged);
        } else {
            let mut index = 0;
            while index < self.arranged.len() {
                let mut line = self.arranged[index];
                index += 1;
                if self.fold_closed(&line) {
                    let end = fold_end(&self.arranged, index - 1);
                    let hidden = &self.arranged[index..end];
                    let id = self.rows[line.row].id;
                    if hidden.iter().any(|inner| Some(self.rows[inner.row].id) == self.selected) {
                        self.selected = Some(id);
                    }
                    line.folded = hidden.len() as u32;
                    index = end;
                }
                self.lines.push(line);
            }
        }
        self.trace_guides();
    }

    /// Whether the fold `line` heads is closed, if it heads one.
    fn fold_closed(&self, line: &Line) -> bool {
        match self.fold_overrides.get(&self.rows[line.row].id) {
            Some(&closed) => closed,
            None => self.fold_level.is_some_and(|level| line.depth >= level),
        }
    }

    /// Where the selected message sits among all the lines, folded or not.
    fn selected_arranged(&self) -> Option<usize> {
        let id = self.selected?;
        self.arranged.iter().position(|line| self.rows[line.row].id == id)
    }

    /// The fold `z c` closes from `position`: the one it heads while that
    /// is open, or else the innermost one around it.
    fn fold_around(&self, position: usize) -> Option<usize> {
        let line = &self.arranged[position];
        if fold_end(&self.arranged, position) > position + 1 && !self.fold_closed(line) {
            return Some(position);
        }
        self.arranged[..position].iter().rposition(|outer| outer.depth < line.depth)
    }

    /// Sets the fold heading `position` closed or open, and cuts the lines
    /// again. False when nothing changed.
    fn set_fold(&mut self, position: usize, closed: bool, rect: Rect, m: &UiMetrics) -> bool {
        let heads = fold_end(&self.arranged, position) > position + 1;
        if !heads || self.fold_closed(&self.arranged[position]) == closed {
            return false;
        }
        self.fold_overrides.insert(self.rows[self.arranged[position].row].id, closed);
        self.refold(rect, m);
        true
    }

    fn refold(&mut self, rect: Rect, m: &UiMetrics) {
        self.cut_folds();
        if let Some(position) = self.selected_line() {
            self.scroll_line_into_view(position, rect, m);
        }
    }

    /// `z c`: closes the fold the selected message heads, or the one it
    /// sits in.
    pub fn close_fold(&mut self, rect: Rect, m: &UiMetrics) -> bool {
        let Some(position) = self.selected_arranged() else { return false };
        let Some(head) = self.fold_around(position) else { return false };
        self.set_fold(head, true, rect, m)
    }

    /// `z o`: opens the closed fold the selected message heads.
    pub fn open_fold(&mut self, rect: Rect, m: &UiMetrics) -> bool {
        let Some(position) = self.selected_arranged() else { return false };
        self.set_fold(position, false, rect, m)
    }

    /// `z z`: opens the selected fold when it is closed, and otherwise
    /// closes what `z c` would.
    pub fn toggle_fold(&mut self, rect: Rect, m: &UiMetrics) -> bool {
        let Some(position) = self.selected_arranged() else { return false };
        let heads = fold_end(&self.arranged, position) > position + 1;
        if heads && self.fold_closed(&self.arranged[position]) {
            return self.set_fold(position, false, rect, m);
        }
        self.close_fold(rect, m)
    }

    /// The depth of the deepest line that heads a fold, if any does.
    fn deepest_fold(&self) -> Option<u8> {
        self.arranged
            .windows(2)
            .filter(|pair| pair[1].depth > pair[0].depth)
            .map(|pair| pair[0].depth)
            .max()
    }

    /// `z r`: opens one more level of folds everywhere, dropping what
    /// `z c` and `z o` did one fold at a time.
    pub fn reduce_folding(&mut self, rect: Rect, m: &UiMetrics) -> bool {
        let level = match (self.fold_level, self.deepest_fold()) {
            (Some(level), Some(deepest)) if level < deepest => Some(level + 1),
            _ => None,
        };
        self.set_fold_level(level, rect, m)
    }

    /// `z m`: closes one more level of folds everywhere, starting from the
    /// deepest, dropping what `z c` and `z o` did one fold at a time.
    pub fn increase_folding(&mut self, rect: Rect, m: &UiMetrics) -> bool {
        let level = match (self.fold_level, self.deepest_fold()) {
            (Some(level), _) => Some(level.saturating_sub(1)),
            (None, Some(deepest)) => Some(deepest),
            (None, None) => None,
        };
        self.set_fold_level(level, rect, m)
    }

    fn set_fold_level(&mut self, level: Option<u8>, rect: Rect, m: &UiMetrics) -> bool {
        if level == self.fold_level && self.fold_overrides.is_empty() {
            return false;
        }
        self.fold_level = level;
        self.fold_overrides.clear();
        self.refold(rect, m);
        true
    }

    /// Emits one conversation as a reply tree. A message whose parent is not
    /// in this view (filtered out, or never fetched) hangs under the oldest
    /// such message, in date order: one line per conversation sits at the
    /// top level, so where one conversation ends and the next begins stays
    /// visible.
    ///
    /// Only a fork steps in: where a message drew a single reply — two
    /// thirds of the links in a mailing-list archive — that reply continues
    /// in its parent's column, so a long back-and-forth reads as one run
    /// instead of marching off the right edge of the pane.
    fn push_thread(&mut self, thread: &[usize]) {
        let position: HashMap<i64, usize> = thread
            .iter()
            .enumerate()
            .map(|(order, &index)| (self.rows[index].id, order))
            .collect();
        // Children per parent, and the root, all already in date order
        // because `thread` is.
        let mut children: Vec<Vec<usize>> = vec![Vec::new(); thread.len()];
        let mut roots: Vec<usize> = Vec::new();
        let mut first_root: Option<usize> = None;
        for (order, &index) in thread.iter().enumerate() {
            match position.get(&self.rows[index].parent_id) {
                // A message that names itself opens the thread instead.
                Some(&parent) if thread[parent] != index => children[parent].push(index),
                _ => match first_root {
                    Some(root) => children[root].push(index),
                    None => {
                        first_root = Some(order);
                        roots.push(index);
                    }
                },
            }
        }
        let start = self.lines.len();
        let mut stack: Vec<(usize, u8, bool)> = Vec::new();
        let push_level = |stack: &mut Vec<(usize, u8, bool)>,
                          items: &[usize],
                          depth: u8,
                          steps_in: bool| {
            // Reversed, so popping walks the level oldest-first.
            for &index in items.iter().rev() {
                stack.push((index, depth, steps_in));
            }
        };
        push_level(&mut stack, &roots, 0, false);
        let mut emitted = vec![false; thread.len()];
        while let Some((index, depth, steps_in)) = stack.pop() {
            let Some(&order) = position.get(&self.rows[index].id) else { continue };
            if std::mem::replace(&mut emitted[order], true) {
                continue;
            }
            self.lines.push(Line {
                row: index,
                depth,
                branch_continues: false,
                tick: steps_in,
                trunks: 0,
                folded: 0,
            });
            if children[order].is_empty() {
                continue;
            }
            // The opening message always gives its replies a column of their
            // own; below that, only a fork does.
            let child_depth = if depth == 0 || children[order].len() > 1 {
                (depth + 1).min(MAX_DEPTH)
            } else {
                depth
            };
            let level = std::mem::take(&mut children[order]);
            push_level(&mut stack, &level, child_depth, child_depth > depth);
        }
        // Reply links that form a loop leave their messages unreachable from
        // any root; they still belong in the list, under the conversation's
        // first line.
        for (order, &index) in thread.iter().enumerate() {
            if !emitted[order] {
                self.lines.push(Line {
                    row: index,
                    depth: u8::from(self.lines.len() > start),
                    branch_continues: false,
                    tick: false,
                    trunks: 0,
                    folded: 0,
                });
            }
        }
    }

    /// Fills in each line's guides from the lines actually emitted, walking
    /// them bottom-up. A column keeps its vertical guide while a line at
    /// that depth is still to come; the first shallower line closes it. That
    /// way the guides describe the list as drawn, and cannot disagree with
    /// it — the last line on a branch always ends in a tick.
    fn trace_guides(&mut self) {
        let mut open = [false; MAX_DEPTH as usize + 1];
        for line in self.lines.iter_mut().rev() {
            let depth = usize::from(line.depth);
            line.branch_continues = open[depth];
            line.tick |= !open[depth];
            // A line at depth `level` draws its own guide in column
            // `level - 1`, so an open level marks that column as a trunk.
            line.trunks = (1..depth)
                .filter(|&level| open[level])
                .fold(0u8, |bits, level| bits | 1 << (level - 1));
            open[depth] = true;
            for deeper in open.iter_mut().skip(depth + 1) {
                *deeper = false;
            }
        }
        // Nothing hangs off the top level; its lines carry no guide at all.
        for line in &mut self.lines {
            if line.depth == 0 {
                line.branch_continues = false;
                line.tick = false;
                line.trunks = 0;
            }
        }
    }

    /// Where the selected message sits among the painted lines.
    fn selected_line(&self) -> Option<usize> {
        let id = self.selected?;
        self.lines
            .iter()
            .position(|line| self.rows[line.row].id == id)
    }

    /// True when the press landed on the scrollbar (and was handled).
    pub fn scrollbar_pressed(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> bool {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.press(&mut self.scroll, x, y, view, height, m.scale)
    }

    pub fn scrollbar_dragged(&mut self, y: f64, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m);
        let height = self.content_height(m);
        self.scrollbar.drag(&mut self.scroll, y, view, height, m.scale);
    }

    pub fn scrollbar_released(&mut self) {
        self.scrollbar.release();
    }

    pub fn set_rows(&mut self, title: String, rows: Vec<ListedRow>) {
        self.title = title;
        self.rows = rows;
        self.scroll = 0.0;
        self.h_scroll = 0.0;
        if let Some(id) = self.selected
            && !self.rows.iter().any(|row| row.id == id) {
                self.selected = None;
            }
        let present: HashSet<i64> = self.rows.iter().map(|row| row.id).collect();
        self.marked.retain(|id| present.contains(id));
        self.rebuild_lines();
    }

    /// The same rows read again: a mark committing, a sync landing, a
    /// reclassify chunk. The reader is looking at this list, so their place
    /// in it is kept — the scroll where they left it, and the selection on
    /// the nearest surviving row when the read dropped the one they were on,
    /// which is what `is:flagged` does to a message just unflagged.
    pub fn refresh_rows(&mut self, title: String, rows: Vec<ListedRow>) {
        let present: HashSet<i64> = rows.iter().map(|row| row.id).collect();
        let successor = self.nearest_surviving(|id| present.contains(&id));
        self.title = title;
        self.rows = rows;
        if !self.selected.is_some_and(|id| present.contains(&id)) {
            self.selected = successor;
        }
        self.marked.retain(|id| present.contains(id));
        self.rebuild_lines();
    }

    /// The id of the row nearest the selection that `survives` — down from
    /// it first, then back up, which in a threaded view is the conversation
    /// order rather than the order the rows arrived in.
    fn nearest_surviving(&self, survives: impl Fn(i64) -> bool) -> Option<i64> {
        let position = self.selected_line()?;
        self.lines[position..]
            .iter()
            .chain(self.lines[..position].iter().rev())
            .map(|line| &self.rows[line.row])
            .find(|row| survives(row.id))
            .map(|row| row.id)
    }

    /// Puts `note` on the listed rows among `ids` ahead of the store's
    /// write, so the row answers the keystroke. Blank text takes it off.
    pub fn set_notes(&mut self, ids: &[i64], note: &str) {
        let note = note.trim();
        for row in self.rows.iter_mut().filter(|row| ids.contains(&row.id)) {
            row.note = (!note.is_empty()).then(|| note.to_string());
        }
        self.subject_widths.clear();
    }

    /// Space: flips the selected message's mark.
    pub fn toggle_marked(&mut self) -> bool {
        let Some(id) = self.selected else { return false };
        if !self.marked.remove(&id) {
            self.marked.insert(id);
        }
        true
    }

    /// Shift-Space: marks every message in the selected conversation, or
    /// unmarks them when all are marked. Ungrouped, the conversation is not
    /// drawn together and only the selected message is flipped.
    pub fn toggle_thread_marked(&mut self) -> bool {
        if !self.threaded {
            return self.toggle_marked();
        }
        let Some(thread) = self.selected_thread() else { return false };
        let ids: Vec<i64> = self.rows.iter().filter(|row| row.thread_id == thread).map(|row| row.id).collect();
        if ids.iter().all(|id| self.marked.contains(id)) {
            for id in &ids {
                self.marked.remove(id);
            }
        } else {
            self.marked.extend(ids);
        }
        true
    }

    fn selected_thread(&self) -> Option<i64> {
        let id = self.selected?;
        self.rows.iter().find(|row| row.id == id).map(|row| row.thread_id)
    }

    /// Selects the line after the selected conversation. Ungrouped, that is
    /// the next line. The last conversation has nowhere to go and keeps the
    /// selection.
    pub fn select_past_thread(&mut self, rect: Rect, m: &UiMetrics) -> KeyFlow {
        let (Some(start), Some(thread)) = (self.selected_line(), self.selected_thread()) else {
            return KeyFlow::Pass;
        };
        let past = if self.threaded {
            self.lines[start..]
                .iter()
                .position(|line| self.rows[line.row].thread_id != thread)
                .map(|offset| start + offset)
        } else {
            Some(start + 1).filter(|&next| next < self.lines.len())
        };
        let Some(index) = past else { return KeyFlow::Pass };
        self.selected = Some(self.rows[self.lines[index].row].id);
        self.scroll_line_into_view(index, rect, m);
        KeyFlow::Handled
    }

    /// Escape: drops all marks. True when there were any.
    pub fn unmark_all(&mut self) -> bool {
        if self.marked.is_empty() {
            return false;
        }
        self.marked.clear();
        true
    }

    /// Drops rows optimistically (deleted messages) and moves a removed
    /// selection to the nearest surviving row.
    pub fn remove_rows(&mut self, gone: &HashSet<i64>) {
        let selection_survives = self.selected.is_some_and(|id| !gone.contains(&id));
        let successor = self.nearest_surviving(|id| !gone.contains(&id));
        self.rows.retain(|row| !gone.contains(&row.id));
        self.marked.retain(|id| !gone.contains(id));
        if !selection_survives {
            self.selected = successor;
        }
        self.rebuild_lines();
    }

    /// What the title bar carries at its right end: how many messages the
    /// view holds. Grouping changes how the rows are arranged, never how
    /// many there are, so the number is the same either way; the marker
    /// ahead of it says which arrangement.
    fn badge(&self) -> String {
        self.rows.len().to_string()
    }

    /// How wide the count and its marker are drawn: what the window needs
    /// to set something of its own beside them.
    pub fn badge_width(&self, m: &UiMetrics, measure: &dyn Measure) -> f64 {
        measure.measure_str(&self.badge(), m.font_size) + Marker::width(m)
    }

    /// Keeps `width` of the title bar clear to the count's left.
    pub fn reserve_header(&mut self, width: f64) {
        self.header_reserved = width;
    }

    /// The figure drawn ahead of the count: a branching stem while
    /// conversations are grouped, a column of dots while they are not.
    fn marker(&self) -> Marker {
        if self.threaded { Marker::Threaded } else { Marker::Flat }
    }

    /// Puts the list in the grouping a previous run was left in. Rows
    /// arriving later are arranged the same way.
    pub fn set_threaded(&mut self, threaded: bool) {
        if self.threaded == threaded {
            return;
        }
        self.threaded = threaded;
        self.rebuild_lines();
    }

    pub fn draw(
        &mut self,
        canvas: &mut Canvas,
        text: &mut TextRenderer,
        m: &UiMetrics,
        rect: Rect,
    ) {
        let paper = paper();
        let badge = self.badge();
        // A sync failure has a strip of its own over the pane, which the
        // window draws (`SyncStatuses::failure_banner`).
        let tail = HeaderTail {
            note: None,
            badge: Some(badge.as_str()),
            marker: Some(self.marker()),
            reserved: self.header_reserved,
        };
        let title = self.title.as_str();
        let content = if self.title_as_written {
            draw_pane_frame_written(canvas, text, m, rect, title, tail, paper.bg)
        } else {
            draw_pane_frame_badged(canvas, text, m, rect, title, tail, paper.bg)
        };
        if self.rows.is_empty() {
            // A first pass with nothing committed yet, or an account that
            // cannot reach its server, says so where the rows would be.
            let note = self.sync.empty_note();
            draw_pane_note(canvas, text, m, content, &note, self.sync.empty_note_failed());
            return;
        }
        self.scroll = clamp_scroll(self.scroll, self.content_height(m), content.h);
        let widths = self.widths(content, text, m);
        // The alignment columns come off the unshifted rows, so a stretch
        // that widens a subject cannot feed back into where it is drawn.
        let gaps = self.align_gaps(content, &widths, text, m);
        // Measuring every subject is only worth it once the rows have been
        // pushed sideways; at rest there is nothing to clamp.
        if self.h_scroll > 0.0 {
            let content_width = self.content_width(content, &widths, &gaps, text, m);
            self.h_scroll = clamp_scroll(self.h_scroll, content_width, content.w);
        }

        // One read of the registry for the whole list, not one per row.
        let flag_colors = crate::flags::colors();
        let from_width = widths.from;
        let room = self.subject_room(content, &widths, m);
        // Replies step in by two character widths — enough room for the
        // guide line that ties a reply to what it answers.
        let indent_step = text.measure("  ", m.font_size);
        let rule = (m.scale).max(1.0).round();
        // The band about to be painted, measured up front: the loop reads the
        // widths and shapes nothing, and a folder of ten thousand rows costs
        // the same frame as a folder of twenty.
        let painted = self.visible_lines(content.h, m);
        self.measure_subjects(painted.clone(), text, m);
        for index in painted {
            let line = self.lines[index];
            let row = &self.rows[line.row];
            let indent = f64::from(line.depth) * indent_step;
            let top = content.y + index as f64 * m.row_height - self.scroll;
            let selected = self.selected == Some(row.id);
            let marked = self.marked.contains(&row.id);
            if selected || marked {
                canvas.fill_rect(
                    Rect { x: content.x, y: top.max(content.y), w: content.w, h: m.row_height },
                    if selected { paper.selected_bg } else { paper.marked_bg },
                );
            }
            if marked {
                canvas.fill_rect(
                    Rect {
                        x: content.x,
                        y: top.max(content.y),
                        w: (3.0 * m.scale).max(2.0),
                        h: m.row_height,
                    },
                    paper.marked_accent,
                );
            }
            let baseline = m.baseline_in(top, m.row_height);
            let text_color = if selected { paper.selected_text } else { paper.text };
            // Backgrounds fill this row's visible band under the text.
            let band_top = top.max(content.y);
            let band_h = ((top + m.row_height).min(content.bottom()) - band_top).max(0.0);
            // The surface a color lands on. The selected row is card stock
            // in a theme whose palette is mixed for the field around it, so
            // a rule's `red` is deepened against whatever is actually under
            // it rather than drawn as if every row were the pane.
            let row_bg = if selected {
                paper.selected_bg
            } else if marked {
                paper.marked_bg
            } else {
                paper.bg
            };

            if row.unread && widths.cell(Field::Unread).present {
                // The unread mark is the one thing in the row that is not
                // words, and at body size it reads as punctuation. It is
                // drawn a size up, in the accent the theme marks with, and
                // deepened if the row under it is too pale to carry it.
                let dot_size = m.font_size * DOT_SCALE;
                let dot_bg = if selected {
                    paper.selected_bg
                } else if marked {
                    paper.marked_bg
                } else {
                    paper.bg
                };
                text.draw_text(
                    canvas,
                    "●",
                    widths.cell(Field::Unread).text_x(text.measure("●", dot_size)),
                    baseline,
                    dot_size,
                    paper.marked_accent.readable_on(dot_bg),
                    clip_x(content, widths.cell(Field::Unread).x, widths.cell(Field::Unread).width),
                );
            }
            if row.flagged && widths.cell(Field::Flag).present {
                // A numbered flag is drawn in its own color; a plain one
                // takes the row's ink like the unread dot beside it.
                let flag_color = flag_colors
                    .get(row.flag_color.wrapping_sub(1) as usize)
                    .map(|(r, g, b)| Color::rgb(*r, *g, *b))
                    .unwrap_or(text_color);
                text.draw_text(
                    canvas,
                    "⚑",
                    widths.cell(Field::Flag).text_x(text.measure("⚑", m.font_size)),
                    baseline,
                    m.font_size,
                    flag_color,
                    clip_x(content, widths.cell(Field::Flag).x, widths.cell(Field::Flag).width),
                );
            }
            let fields = [Field::Date, Field::Folder, Field::Attachment, Field::DbId]
                .into_iter()
                .chain((0..self.customs.len()).map(Field::Custom));
            for field in fields {
                let cell = widths.cell(field);
                if !cell.present { continue; }
                // A custom column holds what the display rules put in it,
                // in the colors the rule gave the text; the others are
                // the row's own, drawn dim.
                let mut styled: Option<&crate::rules::display_rules::Styled> = None;
                let value = match field {
                    Field::Date => Cow::Owned(format_date(row.date, &self.date_format)),
                    Field::Folder => Cow::Borrowed(row.folder.as_str()),
                    Field::Attachment => Cow::Borrowed(if row.has_attachment { "📎" } else { "" }),
                    Field::DbId => Cow::Owned(row.id.to_string()),
                    // Nothing of the message is drawn here: a custom
                    // column stays empty on a row no rule matched.
                    Field::Custom(index) => {
                        styled = self
                            .rewrites
                            .get(&row.id)
                            .and_then(|rewrite| rewrite.column(&self.customs[index]));
                        Cow::Borrowed(styled.map_or("", |value| value.text.as_str()))
                    }
                    _ => unreachable!(),
                };
                let width = text.measure_weighted(&value, m.font_size, selected);
                let x = if cell.right { cell.text_x(width) } else { cell.x };
                let clip = clip_x(content, cell.x, cell.width);
                let background = styled.and_then(|value| value.background).map(rgb);
                if let Some(background) = background {
                    let fill = clip_x(clip, x, width);
                    canvas.fill_rect(Rect { x: fill.x, y: band_top, w: fill.w, h: band_h }, background);
                }
                let dim = if selected { paper.selected_dim_text } else { paper.dim_text };
                let color = styled
                    .and_then(|value| value.color)
                    .map_or(dim, |c| rgb(c).readable_on(background.unwrap_or(row_bg)));
                text.draw_text_weighted(canvas, &value, x, baseline, m.font_size, color, clip, selected);
            }
            let from = row.from_name.as_deref().unwrap_or(&row.from_addr);
            // Address-book color even when selected: identity beats highlight.
            let address_color = self
                .address_colors
                .get(&row.from_addr.to_ascii_lowercase())
                .copied();
            let from_x = self.column_x(content, &widths, Column::From, m);
            // Display-rule rewrite, if the row matched any rule; a rule
            // color overrides the per-address color.
            let rewrite = self.rewrites.get(&row.id);
            // An `rsuffix` run is pinned to the right edge of its column and
            // keeps that room off the text: the text is clipped short of
            // the run, and under a sideways scroll it moves while the run
            // stays. Measured per row, so a row without one loses nothing.
            let from_run = part_rsuffix(rewrite, Part::From);
            let from_reserve = rsuffix_reserve(from_run, text, m);
            let from_edge = from_x + from_width - m.pad;
            let from_column = if widths.cell(Field::From).present { from_width - m.pad } else { 0.0 };
            let from_clip = clip_x(content, from_x, (from_column - from_reserve).max(0.0));
            let from_run_clip = clip_x(content, from_x, from_column);
            let (from, from_spans, from_override, from_bg) =
                part_display(rewrite, Part::From, from);
            let from_gap = gaps.get(&(row.id, Part::From)).copied();
            let from_x = if widths.cell(Field::From).right {
                widths.cell(Field::From).text_x(text.measure_weighted(&from, m.font_size, selected)
                    + from_gap.map_or(0.0, |(_, width)| width))
            } else { from_x };

            let from_color = from_override
                .or(address_color)
                .map_or(text_color, |color| color.readable_on(from_bg.unwrap_or(row_bg)));
            if let Some(background) = from_bg {
                let width = text.measure_weighted(&from, m.font_size, selected)
                    + from_gap.map_or(0.0, |(_, width)| width);
                let band = clip_x(from_clip, from_x, width);
                canvas.fill_rect(
                    Rect { x: band.x, y: band_top, w: band.w, h: band_h },
                    background,
                );
            }
            let band = Rect { y: band_top, h: band_h, ..from_clip };
            draw_text_with_spans(
                canvas, text, m, &from, &from_spans, from_gap, from_x, baseline, from_color,
                band, from_clip, selected,
            );
            draw_rsuffix(
                canvas, text, m, from_run, from_edge, baseline, from_color, from_bg, row_bg,
                Rect { y: band_top, h: band_h, ..from_run_clip }, from_run_clip, selected,
            );
            // The subject is the one column that moves sideways, and each row
            // moves only as far as its own subject overruns the room it has:
            // the rows that fit stay put under a scroll meant for a longer
            // one. It is clipped to its own band so it never runs under the
            // columns left of it.
            let (subject, subject_spans, subject_override, subject_bg) =
                part_display(rewrite, Part::Msg, &row.subject);
            let subject_gap = gaps.get(&(row.id, Part::Msg)).copied();
            let subject_run = part_rsuffix(rewrite, Part::Msg);
            let subject_reserve = rsuffix_reserve(subject_run, text, m);
            let note_extent = self.note_widths[index];
            let subject_width = if widths.cell(Field::Subject).right {
                indent + text.measure_weighted(&subject, m.font_size, selected) + note_extent
            } else {
                self.subject_widths[index]
            } + subject_gap.map_or(0.0, |(_, width)| width);
            // The run takes its room off the right of the subject's column,
            // so a subject scrolls as far as it overruns what is left.
            let subject_room = room - subject_reserve;
            let subject_origin =
                widths.cell(Field::Subject).text_x(subject_width + subject_reserve)
                    - if widths.cell(Field::Subject).right { 0.0 } else { self.subject_shift(subject_width, subject_room, m) };
            let subject_column = if widths.cell(Field::Subject).present { room - m.pad } else { 0.0 };
            let subject_clip = clip_x(content, widths.cell(Field::Subject).x, (subject_column - subject_reserve).max(0.0));
            let subject_run_clip = clip_x(content, widths.cell(Field::Subject).x, subject_column);
            let subject_edge = widths.cell(Field::Subject).x + subject_column;
            let subject_x = subject_origin + indent;
            // Guide lines: a vertical rule down each ancestor branch that
            // continues past this row, and an elbow from the parent's rule
            // into this reply's subject.
            if line.depth > 0 {
                let mut guide = |x: f64, from_y: f64, to_y: f64, w: f64| {
                    let y = from_y.max(content.y);
                    let h = to_y.min(content.bottom()) - y;
                    let band = clip_x(subject_clip, x, w);
                    if h > 0.0 && band.w > 0.0 {
                        canvas.fill_rect(
                            Rect { x: band.x, y, w: band.w, h },
                            paper.thread_guide,
                        );
                    }
                };
                let column_x =
                    |column: u8| subject_origin + (f64::from(column) + 0.5) * indent_step;
                for column in 0..line.depth.saturating_sub(1) {
                    if line.trunks & (1 << column) != 0 {
                        guide(column_x(column).round(), top, top + m.row_height, rule);
                    }
                }
                let branch_x = column_x(line.depth - 1).round();
                let mid = (top + m.row_height / 2.0).round();
                // The vertical runs the height of the row while the branch
                // has more messages below, and stops at this one otherwise.
                let bottom =
                    if line.branch_continues { top + m.row_height } else { mid + rule };
                guide(branch_x, top, bottom, rule);
                if line.tick {
                    guide(branch_x, mid, mid + rule, (subject_x - branch_x - rule).max(0.0));
                }
            }
            let subject_color = subject_override
                .map_or(text_color, |color| color.readable_on(subject_bg.unwrap_or(row_bg)));
            if let Some(background) = subject_bg {
                let band = clip_x(subject_clip, subject_x, subject_width - indent - note_extent);
                canvas.fill_rect(
                    Rect { x: band.x, y: band_top, w: band.w, h: band_h },
                    background,
                );
            }
            let band = Rect { y: band_top, h: band_h, ..subject_clip };
            let subject_end = draw_text_with_spans(
                canvas, text, m, &subject, &subject_spans, subject_gap, subject_x, baseline,
                subject_color, band, subject_clip, selected,
            );
            // Placed off the drawn subject, not the measured one: a selected
            // row draws it heavier, and so wider.
            let dim = if selected { paper.selected_dim_text } else { paper.dim_text };
            let mut after_subject = subject_end;
            if let Some(note) = row.note.as_deref() {
                let note_x = after_subject + note_gap(text, m);
                after_subject =
                    text.draw_text_weighted(canvas, note, note_x, baseline, m.font_size, dim, band, selected);
            }
            if line.folded > 0 {
                let count_x = after_subject + note_gap(text, m);
                let count = lb::folded(line.folded);
                text.draw_text_weighted(canvas, &count, count_x, baseline, m.font_size, dim, band, selected);
            }
            draw_rsuffix(
                canvas, text, m, subject_run, subject_edge, baseline, subject_color, subject_bg,
                row_bg, Rect { y: band_top, h: band_h, ..subject_run_clip }, subject_run_clip,
                selected,
            );
        }
        // The column boundaries, over the rows: they are what the pointer
        // grabs to resize a column.
        for column in [Column::Date, Column::From] {
            if !widths.cell(column.field()).present { continue; }
            let band = clip_x(
                content,
                (self.boundary_x(content, &widths, column, m) - rule / 2.0).round(),
                rule,
            );
            if band.w > 0.0 {
                canvas.fill_rect(band, paper.column_rule);
            }
        }
        self.scrollbar.draw(canvas, content, self.scroll, self.content_height(m), m.scale);
    }

    /// True when the press landed on the title strip, where the search
    /// bar opens.
    pub fn title_pressed(&self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> bool {
        rect.contains(x, y) && y < rect.y + m.header_height
    }

    /// Selects the clicked row and returns its message id.
    pub fn click(&mut self, x: f64, y: f64, rect: Rect, m: &UiMetrics) -> Option<i64> {
        let content_top = rect.y + m.header_height;
        if y < content_top || !rect.contains(x, y) {
            return None;
        }
        let index = row_at(y, content_top, self.scroll, m.row_height, self.lines.len())?;
        let id = self.rows[self.lines[index].row].id;
        self.selected = Some(id);
        Some(id)
    }

    /// Moves the selection. Both the keymap's `j`/`k` and the Go menu ask
    /// for movements this way.
    pub fn select(&mut self, action: ListAction, rect: Rect, m: &UiMetrics) -> KeyFlow {
        if self.rows.is_empty() || self.lines.is_empty() {
            return KeyFlow::Pass;
        }
        let page = ((rect.h - m.header_height) / m.row_height).floor().max(1.0) as i64;
        let last = self.lines.len() - 1;
        let stepped = |step: i64| match self.selected_line() {
            Some(index) => (index as i64 + step).clamp(0, last as i64) as usize,
            None => 0,
        };
        let index = match action {
            ListAction::NextRow => stepped(1),
            ListAction::PrevRow => stepped(-1),
            ListAction::PageForward => stepped(page),
            ListAction::PageBack => stepped(-page),
            ListAction::FirstRow => 0,
            ListAction::LastRow => last,
        };
        self.selected = Some(self.rows[self.lines[index].row].id);
        self.scroll_line_into_view(index, rect, m);
        KeyFlow::Handled
    }

    /// Selects the message `id` and scrolls it into view. A closed fold
    /// hiding it hands the selection to the line heading the fold. False
    /// when the list has no such row.
    pub fn reveal(&mut self, id: i64, rect: Rect, m: &UiMetrics) -> bool {
        if !self.rows.iter().any(|row| row.id == id) {
            return false;
        }
        self.selected = Some(id);
        if self.selected_line().is_none() {
            self.cut_folds();
        }
        if let Some(index) = self.selected_line() {
            self.scroll_line_into_view(index, rect, m);
        }
        true
    }

    fn scroll_line_into_view(&mut self, index: usize, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m).h;
        self.scroll = reveal_row(self.scroll, index, m.row_height, view);
    }

    /// A wheel or trackpad gesture over the pane. The gesture snaps to one
    /// axis: a scroll that starts downwards stays downwards, however much
    /// the fingers drift sideways on the way.
    #[allow(clippy::too_many_arguments)]
    pub fn scroll_wheel(
        &mut self,
        vertical: f64,
        horizontal: f64,
        started: bool,
        now: Instant,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) {
        let (vertical, horizontal) = self.axis.apply(vertical, horizontal, started, now, m);
        if vertical != 0.0 {
            self.scroll_by(vertical, rect, m);
        }
        if horizontal != 0.0 {
            self.scroll_horizontally(horizontal, rect, m, text);
        }
    }

    pub fn scroll_by(&mut self, delta: f64, rect: Rect, m: &UiMetrics) {
        let view = pane_content(rect, m).h;
        self.scroll = clamp_scroll(self.scroll - delta, self.content_height(m), view);
    }

    /// Moves the subject column sideways, for subjects too long to fit.
    pub fn scroll_horizontally(
        &mut self,
        delta: f64,
        rect: Rect,
        m: &UiMetrics,
        text: &dyn Measure,
    ) {
        let target = self.h_scroll - delta;
        // A vertical wheel tick carries no sideways delta, and neither does
        // scrolling back at the left edge: neither is worth a measuring pass.
        if target <= 0.0 {
            self.h_scroll = 0.0;
            return;
        }
        let content = pane_content(rect, m);
        let widths = self.widths(content, text, m);
        let gaps = self.align_gaps(content, &widths, text, m);
        let width = self.content_width(content, &widths, &gaps, text, m);
        self.h_scroll = clamp_scroll(target, width, content.w);
    }
}

fn format_date(timestamp: i64, format: &str) -> String {
    match chrono::Local.timestamp_opt(timestamp, 0).single() {
        Some(date) => date.format(format).to_string(),
        None => "----------".to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::Mono;
    use super::*;
    use crate::gui::keys::ListAction;

    fn metrics() -> UiMetrics {
        UiMetrics {
            font_size: 12.0,
            line_height: 16.0,
            ascent: 12.0,
            // The fixture's face has no line gap, so its ink fills the line box.
            ink_height: 16.0,
            scale: 1.0,
            row_height: 20.0,
            header_height: 20.0,
            pad: 4.0,
        }
    }

    #[test]
    fn title_strip_press_is_the_search_bar_and_selects_no_row() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.into(), vec![row(1, 0, 1, 0)]);
        let m = metrics();
        let title_y = rect().y + m.header_height / 2.0;
        assert!(list.title_pressed(100.0, title_y, rect(), &m));
        assert_eq!(list.click(100.0, title_y, rect(), &m), None);
        let row_y = rect().y + m.header_height + m.row_height / 2.0;
        assert!(!list.title_pressed(100.0, row_y, rect(), &m));
        assert!(!list.title_pressed(900.0, title_y, rect(), &m));
    }

    #[test]
    fn rendered_fields_follow_configuration_and_attachment_presence() {
        let mut text = TextRenderer::load(&[]).expect("system font");
        let mut list = configured(r#"message_list_format = ["subject", "|", "attachment", "-folder"]"#);
        let mut message = row(1, 0, 1, 0);
        message.folder = "Archive".into();
        message.has_attachment = true;
        list.set_rows(lb::MESSAGES_TITLE.into(), vec![message]);
        let m = metrics();
        let mut canvas = Canvas::new(800, 420);
        let mut runs = Vec::new();
        text.begin_capture();
        list.draw(&mut canvas, &mut text, &m, rect());
        text.take_capture(&mut runs);
        let subject = runs.iter().find(|run| run.text == "message 1").unwrap();
        let attachment = runs.iter().find(|run| run.text == "📎").unwrap();
        let folder = runs.iter().find(|run| run.text == "Archive").unwrap();
        assert!(subject.x < attachment.x && attachment.x < folder.x);
        assert!((folder.x + folder.width - (rect().right() - m.pad)).abs() < 1.0);
        assert!(!runs.iter().any(|run| run.text.contains("sender@example.com")));
        list.rows[0].has_attachment = false;
        text.begin_capture();
        list.draw(&mut canvas, &mut text, &m, rect());
        text.take_capture(&mut runs);
        assert!(!runs.iter().any(|run| run.text == "📎"));
    }

    #[test]
    fn db_id_column_draws_each_row_id_within_its_width() {
        let mut text = TextRenderer::load(&[]).expect("system font");
        let mut list = configured(r#"message_list_format = ["-db_id", "subject"]"#);
        list.set_rows(lb::MESSAGES_TITLE.into(), vec![row(7, 0, 7, 0), row(12345, 0, 12345, 0)]);
        let m = metrics();
        let mut canvas = Canvas::new(800, 420);
        let mut runs = Vec::new();
        text.begin_capture();
        list.draw(&mut canvas, &mut text, &m, rect());
        text.take_capture(&mut runs);
        let short = runs.iter().find(|run| run.text == "7").unwrap();
        let long = runs.iter().find(|run| run.text == "12345").unwrap();
        let subject = runs.iter().find(|run| run.text == "message 12345").unwrap();
        assert!((short.x + short.width - (long.x + long.width)).abs() < 1.0);
        assert!(long.x + long.width <= subject.x);
    }

    fn configured(source: &str) -> MessagesList {
        let config = crate::settings::config::Config::from_user_toml(&format!("[ui]\n{source}")).unwrap();
        let mut list = MessagesList::new();
        list.configure(&config.ui);
        list
    }

    #[test]
    fn configured_columns_follow_order_and_right_edge_on_resize() {
        let list = configured(r#"message_list_format = ["-from", "subject", "|", "folder", "attachment", "date"]"#);
        for width in [500.0, 1200.0] {
            let content = Rect { x: 30.0, w: width, ..rect() };
            let m = metrics();
            let widths = list.widths(content, &Mono, &m);
            let from = widths.cell(Field::From);
            let subject = widths.cell(Field::Subject);
            let folder = widths.cell(Field::Folder);
            let attachment = widths.cell(Field::Attachment);
            let date = widths.cell(Field::Date);
            assert_eq!(from.x, content.x + m.pad);
            assert!(subject.x > from.x);
            assert!(folder.x >= subject.x + subject.width);
            assert!(attachment.x > folder.x);
            assert_eq!(date.x + date.width + m.pad, content.right());
            for text_width in [20.0, from.width + 50.0] {
                assert_eq!(from.text_x(text_width) + text_width, from.x + from.width);
            }
        }
    }

    #[test]
    fn right_columns_leave_a_gap_when_no_subject_fills_it() {
        let list = configured(r#"message_list_format = ["unread", "|", "date"]"#);
        let widths = list.widths(rect(), &Mono, &metrics());
        let unread = widths.cell(Field::Unread);
        let date = widths.cell(Field::Date);
        assert!(date.x > unread.x + unread.width + metrics().pad);
        assert_eq!(date.x + date.width + metrics().pad, rect().right());
        assert!(!widths.cell(Field::Subject).present);
    }

    /// A rewrite holding every action of `rules`, as the display-rules
    /// side builds one for a message all of them matched.
    fn rewrites_of(rules: &str, ids: &[i64]) -> HashMap<i64, Rewrite> {
        let rules = crate::rules::display_rules::parse_display_rules(rules).expect("display rules");
        ids.iter().map(|id| (*id, rules.rewrite_of_every_rule())).collect()
    }

    #[test]
    fn a_custom_column_is_as_wide_as_the_text_the_rules_put_in_it() {
        let mut list = configured(r#"message_list_format = ["subject", ":github"]"#);
        list.set_rows(lb::MESSAGES_TITLE.into(), vec![row(1, 0, 1, 0), row(2, 0, 2, 0)]);
        // Nothing has filled the column, so it takes no room at all.
        let empty = list.widths(rect(), &Mono, &metrics());
        assert!(!empty.cell(Field::Custom(0)).present);
        // The rules file writes the name the way the format does, in
        // whatever capitals; both sides read it the same.
        list.set_rewrites(rewrites_of("message -> column :GitHub failed", &[1]));
        let filled = list.widths(rect(), &Mono, &metrics());
        let cell = filled.cell(Field::Custom(0));
        assert!(cell.present);
        assert_eq!(cell.width, Mono.measure_str("failed", metrics().font_size));
        assert!(cell.x > filled.cell(Field::Subject).x);
    }

    #[test]
    fn a_custom_column_draws_what_each_row_matched() {
        let mut text = TextRenderer::load(&[]).expect("system font");
        let mut list = configured(r#"message_list_format = ["subject", "-:build"]"#);
        list.set_rows(lb::MESSAGES_TITLE.into(), vec![row(1, 0, 1, 0), row(2, 0, 2, 0)]);
        list.set_rewrites(rewrites_of("message -> column :build ok", &[1]));
        let m = metrics();
        let mut canvas = Canvas::new(800, 420);
        let mut runs = Vec::new();
        text.begin_capture();
        list.draw(&mut canvas, &mut text, &m, rect());
        text.take_capture(&mut runs);
        // One row matched, so the column is drawn once, and against its
        // own right edge because the format asked for that.
        let drawn: Vec<_> = runs.iter().filter(|run| run.text == "ok").collect();
        assert_eq!(drawn.len(), 1);
        let cell = list.widths(pane_content(rect(), &m), &Mono, &m).cell(Field::Custom(0));
        assert!(drawn[0].x + drawn[0].width <= cell.x + cell.width + 1.0);
    }

    #[test]
    fn grouped_fields_remove_only_the_internal_gap() {
        let grouped = configured(r#"message_list_format = [["unread", "flag"], "date"]"#);
        let separate = configured(r#"message_list_format = ["unread", "flag", "date"]"#);
        let a = grouped.widths(rect(), &Mono, &metrics());
        let b = separate.widths(rect(), &Mono, &metrics());
        assert_eq!(a.cell(Field::Flag).x, a.cell(Field::Unread).x + a.cell(Field::Unread).width);
        assert_eq!(b.cell(Field::Date).x - a.cell(Field::Date).x, metrics().pad);
    }

    #[test]
    fn hidden_columns_have_no_drag_handles_or_horizontal_scroll() {
        let mut list = configured("message_list_format = []");
        list.set_rows(lb::MESSAGES_TITLE.into(), long_subject());
        assert!(list.widths(rect(), &Mono, &metrics()).cells.iter().all(|cell| !cell.present));
        assert_eq!(list.column_at(0.0, ROW_Y, rect(), &metrics(), &Mono), None);
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 0.0);
    }

    #[test]
    fn narrow_panes_keep_columns_inside_the_pane() {
        let list = configured(r#"message_list_format = ["from", "subject", "|", "folder", "date", "attachment"]"#);
        let content = Rect { x: 20.0, w: 50.0, ..rect() };
        let widths = list.widths(content, &Mono, &metrics());
        for cell in widths.cells.iter().filter(|cell| cell.present) {
            assert!(cell.x >= content.x);
            assert!(cell.x + cell.width <= content.right() + 0.001);
        }
    }

    #[test]
    fn changed_date_format_resizes_its_column() {
        let short = configured("message_list_date_format = \"%H:%M\"");
        let long = MessagesList::new();
        assert!(short.widths(rect(), &Mono, &metrics()).cell(Field::Date).width < long.widths(rect(), &Mono, &metrics()).cell(Field::Date).width);
        assert_eq!(format_date(0, "%s"), "0");
        assert_eq!(format_date(0, ""), "");
        assert_eq!(format_date(i64::MAX, "%Y"), "----------");
    }

    fn rect() -> Rect {
        Rect { x: 0.0, y: 0.0, w: 800.0, h: 420.0 }
    }

    /// Fixed-width measurement: every character is 8 px wide.
    /// A row in the middle of the list, for pointer tests.
    const ROW_Y: f64 = 100.0;

    /// A row in thread `thread_id`, replying to `parent_id` (0 = opens the
    /// thread).
    /// The bar sets a title the window chose in capitals and a written
    /// title as given: `is:unread` upcased is a term the search does not
    /// take.
    #[test]
    fn the_bar_upcases_a_chosen_title_and_leaves_a_written_one_alone() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let mut list = MessagesList::new();
        let m = metrics();
        let mut drawn = |list: &mut MessagesList| {
            let mut canvas = Canvas::new(800, 420);
            text.begin_capture();
            list.draw(&mut canvas, &mut text, &m, rect());
            let mut runs = Vec::new();
            text.take_capture(&mut runs);
            runs.into_iter().map(|run| run.text).collect::<Vec<String>>()
        };

        list.set_rows("tag:Clients".to_string(), Vec::new());
        list.title_as_written = false;
        let written = drawn(&mut list);
        assert!(written.iter().any(|run| run == "TAG:CLIENTS"), "drew {written:?}");

        list.set_rows("is:unread from:Ann".to_string(), Vec::new());
        list.title_as_written = true;
        let written = drawn(&mut list);
        assert!(written.iter().any(|run| run == "is:unread from:Ann"), "drew {written:?}");
    }

    /// The bar counts what the view holds, and the marker beside the count
    /// says how the rows are arranged: grouping changes the arrangement,
    /// never how many there are.
    #[test]
    fn the_bar_counts_the_messages_in_the_view() {
        let mut list = MessagesList::new();
        assert_eq!(list.badge(), "0");
        assert_eq!(list.marker(), Marker::Flat);

        let rows = interleaved();
        let count = rows.len();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), rows);
        assert_eq!(list.badge(), count.to_string());

        list.toggle_threading(rect(), &metrics());
        assert_eq!(list.badge(), count.to_string());
        assert_eq!(list.marker(), Marker::Threaded);
    }

    /// A grouping restored from the last run arranges the rows that arrive
    /// after it the way a toggle would have.
    #[test]
    fn a_restored_grouping_arranges_the_rows_that_come_later() {
        let mut restored = MessagesList::new();
        restored.set_threaded(true);
        restored.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());

        let mut toggled = MessagesList::new();
        toggled.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        toggled.toggle_threading(rect(), &metrics());

        assert_eq!(restored.marker(), Marker::Threaded);
        let order =
            |list: &MessagesList| list.lines.iter().map(|line| list.rows[line.row].id).collect::<Vec<_>>();
        let flat = |list: &MessagesList| list.rows.iter().map(|row| row.id).collect::<Vec<_>>();
        assert_eq!(order(&restored), order(&toggled));
        assert_ne!(order(&restored), flat(&restored));

        restored.set_threaded(false);
        assert_eq!(order(&restored), flat(&restored));
    }

    /// The rules are offered the rows the pane can draw, not every row the
    /// view holds: the band is the screen with a screenful either side, so
    /// a list of thousands hands over a band of tens.
    #[test]
    fn the_band_offered_to_the_rules_is_the_screen_and_a_screenful_of_slack() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(3000, 0));
        let m = metrics();
        let visible = list.visible_band(rect(), &m);
        let band = list.context_band(rect(), &m);

        assert!(band.start <= visible.start && visible.end <= band.end);
        // A screenful of slack past each edge of the pane, clamped at the
        // ends of the list — this band sits at the top, so it opens there.
        assert_eq!(band.start, 0);
        assert!(band.end >= visible.end + (visible.end - visible.start));

        let ids = list.band_ids(band.clone());
        assert_eq!(ids.len(), band.end - band.start);
        assert!(ids.len() * 10 < list.rows.len(), "band of {} over {}", ids.len(), list.rows.len());
        // The ids are the rows those lines draw, in the order they are drawn.
        let drawn: Vec<i64> =
            list.lines[band].iter().map(|line| list.rows[line.row].id).collect();
        assert_eq!(ids, drawn);
    }

    /// The slack is what makes scrolling cheap: the window asks the rules
    /// for more only once the rows on screen have left the band it asked
    /// about, which is a screenful of travel and not a wheel tick.
    #[test]
    fn the_rows_on_screen_stay_inside_the_band_until_a_screenful_is_scrolled() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(3000, 0));
        let m = metrics();
        let band = list.context_band(rect(), &m);
        let screen = pane_content(rect(), &m).h;

        // Down the list: the wheel delta and the scroll offset run opposite ways.
        list.scroll_by(-m.row_height * 3.0, rect(), &m);
        let visible = list.visible_band(rect(), &m);
        assert!(band.start <= visible.start && visible.end <= band.end);

        list.scroll_by(-screen, rect(), &m);
        let visible = list.visible_band(rect(), &m);
        assert!(visible.end > band.end, "{visible:?} still inside {band:?}");

        // And the band that answers it has moved with the pane.
        let moved = list.context_band(rect(), &m);
        assert!(moved.start > band.start && moved.end > band.end);
    }

    /// A band past the end of the lines is clipped rather than panicking:
    /// the rows can be replaced by a shorter read between the frame that
    /// measured the band and the one that asks for its ids.
    #[test]
    fn a_band_wider_than_the_lines_gives_the_ids_there_are() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(10, 0));
        assert_eq!(list.band_ids(0..500).len(), list.rows.len());
        assert!(list.band_ids(500..900).is_empty());
    }

    fn row(id: i64, date: i64, thread_id: i64, parent_id: i64) -> ListedRow {
        ListedRow {
            folder: String::new(),
            has_attachment: false,
            note: None,
            id,
            date,
            from_name: None,
            from_addr: "sender@example.com".to_string(),
            subject: format!("message {id}"),
            unread: false,
            flagged: false,
            flag_color: 0,
            thread_id,
            parent_id,
        }
    }

    /// Two conversations interleaved in time, newest first as the store
    /// returns them: 3 replies to 1, 4 replies to 2.
    fn interleaved() -> Vec<ListedRow> {
        vec![row(4, 400, 2, 2), row(3, 300, 1, 1), row(2, 200, 2, 0), row(1, 100, 1, 0)]
    }

    fn ids(list: &MessagesList) -> Vec<i64> {
        list.lines.iter().map(|line| list.rows[line.row].id).collect()
    }

    fn depths(list: &MessagesList) -> Vec<u8> {
        list.lines.iter().map(|line| line.depth).collect()
    }

    /// Two subjects ending in the same tag, the way an `align` rule is
    /// meant to be used: the gap in front of the tag is what stretches.
    fn tagged() -> MessagesList {
        let mut list = MessagesList::new();
        let mut rows = vec![row(1, 100, 1, 0), row(2, 200, 2, 0)];
        rows[0].subject = "This is email about [MY PROJECT]".to_string();
        rows[1].subject = "Other [MY PROJECT]".to_string();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), rows);
        list
    }

    /// Every row rewritten by `rules`, as though each one matched.
    fn rewrite_all(list: &mut MessagesList, rules: &str) {
        let rules = crate::rules::display_rules::parse_display_rules(rules).expect("rules parse");
        let rewrite = rules.rewrite_of_every_rule();
        list.set_rewrites(
            list.rows.iter().map(|row| (row.id, rewrite.clone())).collect(),
        );
    }

    #[test]
    fn align_pulls_every_matched_row_out_to_the_widest_gap() {
        let mut list = tagged();
        rewrite_all(&mut list, r"x -> align:msg /\S/ /\[MY PROJECT\]/");
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        let gaps = list.align_gaps(content, &widths, &Mono, &m);
        // The subject column opens at 388 px; the tag sits 20 characters
        // into the long subject and 6 into the short one, so the long row
        // sets the column and the short one makes up the 14-character
        // difference.
        assert_eq!(gaps.get(&(1, Part::Msg)), Some(&(20, 0.0)));
        assert_eq!(gaps.get(&(2, Part::Msg)), Some(&(6, 112.0)));
        // `:msg` keeps the From part out of it.
        assert_eq!(gaps.get(&(1, Part::From)), None);
    }

    #[test]
    fn ralign_puts_the_second_match_against_the_right_edge() {
        let mut list = tagged();
        rewrite_all(&mut list, r"x -> ralign:msg /\S/ /\[MY PROJECT\]/");
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        let gaps = list.align_gaps(content, &widths, &Mono, &m);
        // Both tags are 12 characters wide and end a pad short of the
        // pane's right edge at 800, so both start at 700 whatever came
        // before them.
        let end = |id: i64, before: usize| {
            let (_, gap) = gaps[&(id, Part::Msg)];
            388.0 + before as f64 * 8.0 + gap + 96.0
        };
        assert_eq!(end(1, 20), 796.0);
        assert_eq!(end(2, 6), 796.0);
    }

    #[test]
    fn an_rsuffix_leaves_the_subject_text_alone() {
        let mut list = tagged();
        rewrite_all(&mut list, "x -> rsuffix:msg PR-1, rsuffix:msg ok");
        let rewrite = list.rewrites.get(&1);
        // The run is drawn off the column's edge, not appended to the
        // text, so the subject measures as itself and no stretch opens.
        let (subject, ..) = part_display(rewrite, Part::Msg, &list.rows[0].subject);
        assert_eq!(subject, list.rows[0].subject);
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        assert!(list.align_gaps(content, &widths, &Mono, &m).is_empty());
        // "PR-1 ok" is 7 characters, plus the pad that holds the text off it.
        assert_eq!(rsuffix_reserve(part_rsuffix(rewrite, Part::Msg), &Mono, &m), 60.0);
        assert_eq!(rsuffix_reserve(part_rsuffix(rewrite, Part::From), &Mono, &m), 0.0);
    }

    #[test]
    fn an_ralign_ends_short_of_the_rsuffix_run() {
        let mut list = tagged();
        rewrite_all(&mut list, r"x -> ralign:msg /\S/ /\[MY PROJECT\]/, rsuffix:msg PR-1");
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        let gaps = list.align_gaps(content, &widths, &Mono, &m);
        // Without the run the tag would end at 796; the run is 4 characters
        // and a pad, so the tag ends 36 px earlier on both rows.
        let end = |id: i64, before: usize| {
            let (_, gap) = gaps[&(id, Part::Msg)];
            388.0 + before as f64 * 8.0 + gap + 96.0
        };
        assert_eq!(end(1, 20), 760.0);
        assert_eq!(end(2, 6), 760.0);
    }

    #[test]
    fn an_rsuffix_widens_what_the_subject_column_scrolls_over() {
        let mut list = tagged();
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        let lines = list.visible_lines(content.h, &m);
        let gaps = AlignGaps::new();
        let plain = list.subject_extent(lines.clone(), &gaps, &Mono, &m);
        rewrite_all(&mut list, "x -> rsuffix:msg PR-1");
        let widened = list.subject_extent(lines, &gaps, &Mono, &m);
        // The run's room comes off the column, so a subject that fit
        // before needs that much more before it stops scrolling.
        assert_eq!(widened - plain, 4.0 * 8.0 + m.pad);
        let _ = widths;
    }

    #[test]
    fn a_note_follows_the_subject_and_widens_what_it_scrolls_over() {
        let mut list = tagged();
        let m = metrics();
        let content = pane_content(rect(), &m);
        let lines = list.visible_lines(content.h, &m);
        let gaps = AlignGaps::new();
        let ids: Vec<i64> = list.rows.iter().map(|row| row.id).collect();
        let plain = list.subject_extent(lines.clone(), &gaps, &Mono, &m);

        // Every row gets the same note, so the widest row widens by exactly
        // the gap and the note.
        list.set_notes(&ids, " paid ");
        assert!(list.rows.iter().all(|row| row.note.as_deref() == Some("paid")));
        let noted = list.subject_extent(lines.clone(), &gaps, &Mono, &m);
        assert_eq!(noted - plain, (2.0 + 4.0) * 8.0);

        list.set_notes(&ids, "");
        assert!(list.rows.iter().all(|row| row.note.is_none()));
        assert_eq!(list.subject_extent(lines, &gaps, &Mono, &m), plain);
    }

    #[test]
    fn a_note_is_put_only_on_the_rows_asked_for() {
        let mut list = tagged();
        let first = list.rows[0].id;
        list.set_notes(&[first], "call back");
        assert_eq!(list.rows[0].note.as_deref(), Some("call back"));
        assert!(list.rows[1..].iter().all(|row| row.note.is_none()));
    }

    #[test]
    fn a_row_the_rule_misses_is_left_where_it_was() {
        let mut list = tagged();
        rewrite_all(&mut list, r"x -> align:msg /\S/ /\[OTHER\]/");
        let m = metrics();
        let content = pane_content(rect(), &m);
        let widths = list.widths(content, &Mono, &m);
        assert!(list.align_gaps(content, &widths, &Mono, &m).is_empty());
    }

    /// `count` rows carrying the same tag, the longest of them first, so
    /// scrolling decides whether the row that sets the column is still
    /// being measured.
    fn tagged_run(count: usize) -> MessagesList {
        let mut list = MessagesList::new();
        let mut rows: Vec<ListedRow> = (0..count)
            .map(|index| row(index as i64 + 1, 1000 - index as i64, index as i64 + 1, 0))
            .collect();
        rows[0].subject = "This is email about [MY PROJECT]".to_string();
        for row in &mut rows[1..] {
            row.subject = "Other [MY PROJECT]".to_string();
        }
        list.set_rows(lb::MESSAGES_TITLE.to_string(), rows);
        list
    }

    #[test]
    fn a_row_a_screen_above_the_view_still_sets_the_column() {
        let mut list = tagged_run(45);
        rewrite_all(&mut list, r"x -> align:msg /\S/ /\[MY PROJECT\]/");
        let m = metrics();
        let content = pane_content(rect(), &m);
        // Twenty rows fit, so a screen down leaves rows 21 to 40 in view and
        // the long first row a screen above them — inside the band.
        list.scroll = 400.0;
        let widths = list.widths(content, &Mono, &m);
        let gaps = list.align_gaps(content, &widths, &Mono, &m);
        assert_eq!(gaps.get(&(21, Part::Msg)), Some(&(6, 112.0)));
    }

    #[test]
    fn a_row_further_off_than_the_band_stops_setting_the_column() {
        let mut list = tagged_run(90);
        rewrite_all(&mut list, r"x -> align:msg /\S/ /\[MY PROJECT\]/");
        let m = metrics();
        let content = pane_content(rect(), &m);
        // Rows 51 to 70 are in view, so the band starts at row 31: the long
        // row is out of it and the short rows left share their own column.
        list.scroll = 1000.0;
        let widths = list.widths(content, &Mono, &m);
        let gaps = list.align_gaps(content, &widths, &Mono, &m);
        assert_eq!(gaps.get(&(51, Part::Msg)), Some(&(6, 0.0)));
    }

/// A `match` rule that replaces text moves everything behind it, so an
/// offset taken off the raw text is not where the drawn row has it.
#[test]
fn an_align_gap_is_found_in_the_text_the_row_draws() {
    let mut list = tagged();
    for row in &mut list.rows {
        row.from_name = Some("Przemysław".to_string());
    }
    rewrite_all(
        &mut list,
        "x -> match:from /Przemysław/ replace \"\", ralign /[^(]*/ //",
    );
    let m = metrics();
    let content = pane_content(rect(), &m);
    let widths = list.widths(content, &Mono, &m);
    let gaps = list.align_gaps(content, &widths, &Mono, &m);
    // The From part draws empty, so its gap opens at the front of it;
    // the subject keeps every character it has.
    assert_eq!(gaps[&(1, Part::From)].0, 0);
    assert_eq!(gaps[&(1, Part::Msg)].0, "This is email about [MY PROJECT]".len());
}

    #[test]
    fn flat_view_paints_the_rows_the_store_returned_in_order() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        assert_eq!(ids(&list), vec![4, 3, 2, 1]);
        assert_eq!(depths(&list), vec![0, 0, 0, 0]);
    }

    #[test]
    fn threading_orders_conversations_by_their_newest_message() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        // Thread 2 leads because message 4 is the newest of all; inside each
        // conversation the opening message comes first and the reply is
        // indented under it.
        assert_eq!(ids(&list), vec![2, 4, 1, 3]);
        assert_eq!(depths(&list), vec![0, 1, 0, 1]);
    }

    fn marked(list: &MessagesList) -> Vec<i64> {
        let mut ids: Vec<i64> = list.marked.iter().copied().collect();
        ids.sort();
        ids
    }

    #[test]
    fn thread_mark_takes_the_whole_conversation_and_moves_past_it() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        // Lines are 2, 4, 1, 3: on the reply, the opening message comes too.
        list.selected = Some(4);
        assert!(list.toggle_thread_marked());
        assert_eq!(marked(&list), vec![2, 4]);
        assert_eq!(list.select_past_thread(rect(), &metrics()), KeyFlow::Handled);
        assert_eq!(list.selected, Some(1));
    }

    #[test]
    fn thread_mark_unmarks_a_fully_marked_conversation_and_completes_a_partial_one() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.selected = Some(1);
        list.toggle_marked();
        list.toggle_thread_marked();
        assert_eq!(marked(&list), vec![1, 3]);
        list.toggle_thread_marked();
        assert!(marked(&list).is_empty());
    }

    #[test]
    fn thread_mark_on_the_last_conversation_keeps_the_selection() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.selected = Some(1);
        list.toggle_thread_marked();
        assert_eq!(list.select_past_thread(rect(), &metrics()), KeyFlow::Pass);
        assert_eq!(list.selected, Some(1));
    }

    #[test]
    fn thread_mark_ungrouped_marks_only_the_selected_message() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.selected = Some(4);
        list.toggle_thread_marked();
        assert_eq!(marked(&list), vec![4]);
        list.select_past_thread(rect(), &metrics());
        assert_eq!(list.selected, Some(3));
    }

    fn trunks(list: &MessagesList) -> Vec<u8> {
        list.lines.iter().map(|line| line.trunks).collect()
    }

    /// Each line as the guide glyph it draws: `|` a vertical through the
    /// row, `+` one with a tick into the subject, `L` a tick that ends the
    /// branch, `.` no guide at all.
    fn guides(list: &MessagesList) -> String {
        list.lines
            .iter()
            .map(|line| match (line.depth, line.branch_continues, line.tick) {
                (0, _, _) => '.',
                (_, true, true) => '+',
                (_, true, false) => '|',
                (_, false, _) => 'L',
            })
            .collect()
    }

    #[test]
    fn replies_nest_under_the_message_they_answer() {
        let mut list = MessagesList::new();
        // 2 and 4 answer the opening message 1; 3 answers 2.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![
                row(4, 400, 1, 1),
                row(3, 300, 1, 2),
                row(2, 200, 1, 1),
                row(1, 100, 1, 0),
            ],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 2, 3, 4]);
        // 1 forks, so both its replies get a column and a tick; 3 is 2's
        // only reply, so it continues 2's column with a plain vertical.
        assert_eq!(depths(&list), vec![0, 1, 1, 1]);
        assert_eq!(guides(&list), ".+|L");
        assert_eq!(trunks(&list), vec![0, 0, 0, 0]);
    }

    #[test]
    fn a_fork_deeper_in_a_thread_steps_in_again() {
        let mut list = MessagesList::new();
        // 1 forks into 2 and 5; 2 forks again into 3 and 4.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![
                row(5, 500, 1, 1),
                row(4, 400, 1, 2),
                row(3, 300, 1, 2),
                row(2, 200, 1, 1),
                row(1, 100, 1, 0),
            ],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 2, 3, 4, 5]);
        assert_eq!(depths(&list), vec![0, 1, 2, 2, 1]);
        assert_eq!(guides(&list), ".++LL");
        // 5 is still to come at depth 1, so that column runs through both
        // of 2's replies.
        assert_eq!(trunks(&list), vec![0, 0, 0b1, 0b1, 0]);
    }

    #[test]
    fn a_single_reply_continues_in_its_parents_column() {
        let mut list = MessagesList::new();
        // A plain back-and-forth: each message answers the one before it.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![row(3, 300, 1, 2), row(2, 200, 1, 1), row(1, 100, 1, 0)],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 2, 3]);
        // Only the step off the opening message indents; the exchange then
        // runs down one column instead of marching right.
        assert_eq!(depths(&list), vec![0, 1, 1]);
        assert_eq!(guides(&list), ".+L");
    }

    #[test]
    fn a_reply_whose_parent_is_not_in_view_hangs_under_the_opening_message() {
        let mut list = MessagesList::new();
        // 3 answers message 9, which this view never loaded.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![row(3, 300, 1, 9), row(2, 200, 1, 1), row(1, 100, 1, 0)],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 2, 3]);
        assert_eq!(depths(&list), vec![0, 1, 1]);
        assert_eq!(guides(&list), ".+L");
    }

    /// Messages a `thread` rule joined reply to nothing. Drawn side by side
    /// at the top level they would read as separate conversations.
    #[test]
    fn messages_joined_without_reply_links_read_as_one_thread() {
        let mut list = MessagesList::new();
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![row(84318, 300, 84317, 0), row(84317, 200, 84317, 0), row(5, 250, 5, 0)],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![84317, 84318, 5]);
        assert_eq!(depths(&list), vec![0, 1, 0]);
        assert_eq!(guides(&list), ".L.");
    }

    #[test]
    fn a_thread_without_its_opening_message_still_reads_as_one_conversation() {
        let mut list = MessagesList::new();
        // Thread 1 is two notifications answering message 9, never loaded;
        // thread 2 is a lone message dated between them.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![row(3, 300, 1, 9), row(2, 200, 2, 0), row(1, 100, 1, 9)],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 3, 2]);
        assert_eq!(depths(&list), vec![0, 1, 0]);
        assert_eq!(guides(&list), ".L.");
    }

    #[test]
    fn a_loop_in_the_reply_links_still_lists_every_message() {
        let mut list = MessagesList::new();
        // 1 and 2 name each other as parent — no root to walk from.
        list.set_rows(
            lb::MESSAGES_TITLE.to_string(),
            vec![row(2, 200, 1, 1), row(1, 100, 1, 2)],
        );
        list.toggle_threading(rect(), &metrics());
        assert_eq!(ids(&list), vec![1, 2]);
        assert_eq!(depths(&list), vec![0, 1]);
    }

    #[test]
    fn nesting_stops_stepping_in_past_the_depth_limit() {
        let mut list = MessagesList::new();
        // Every message forks in two, so each level really does step in;
        // past the limit they share a column rather than run off the pane.
        let mut rows = vec![row(1, 100, 1, 0)];
        let mut frontier = vec![1i64];
        let mut next = 2i64;
        for _ in 0..=MAX_DEPTH {
            let mut children = Vec::new();
            for parent in frontier {
                for _ in 0..2 {
                    rows.push(row(next, 100 + next, 1, parent));
                    children.push(next);
                    next += 1;
                }
            }
            frontier = children;
        }
        rows.reverse();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), rows);
        list.toggle_threading(rect(), &metrics());
        assert_eq!(list.lines.len(), (next - 1) as usize);
        assert_eq!(depths(&list).into_iter().max(), Some(MAX_DEPTH));
    }

    #[test]
    fn a_refresh_leaves_the_reader_where_they_were_reading() {
        let mut list = MessagesList::new();
        list.set_rows("is:flagged".to_string(), many_rows(200, 3));
        list.scroll = 400.0;
        list.selected = Some(50);
        // The same query read again, a row shorter: the message the reader
        // just unflagged has left the results.
        let rows: Vec<ListedRow> =
            many_rows(200, 3).into_iter().filter(|row| row.id != 50).collect();
        list.refresh_rows("is:flagged".to_string(), rows);
        assert_eq!(list.scroll, 400.0);
        // The selection moves down one row rather than back to the top, so
        // `j` carries on from where the reader was.
        assert_eq!(list.selected, Some(51));
    }

    #[test]
    fn revealing_a_message_selects_it_and_scrolls_it_into_view() {
        let mut list = MessagesList::new();
        list.set_rows("Inbox".to_string(), many_rows(200, 3));
        assert!(!list.reveal(9999, rect(), &metrics()));
        assert_eq!(list.selected, None);
        assert!(list.reveal(150, rect(), &metrics()));
        assert_eq!(list.selected, Some(150));
        let index = list.selected_line().unwrap();
        let top = list.scroll;
        let bottom = top + pane_content(rect(), &metrics()).h;
        let row_top = index as f64 * metrics().row_height;
        assert!(row_top >= top && row_top + metrics().row_height <= bottom);
    }

    #[test]
    fn a_new_collection_starts_at_the_top() {
        let mut list = MessagesList::new();
        list.set_rows("is:flagged".to_string(), many_rows(200, 3));
        list.scroll = 400.0;
        list.selected = Some(50);
        list.set_rows("inbox".to_string(), many_rows(200, 3));
        assert_eq!(list.scroll, 0.0);
    }

    #[test]
    fn threading_survives_a_reload_of_the_rows() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        assert_eq!(ids(&list), vec![2, 4, 1, 3]);
    }

    #[test]
    fn toggling_threading_keeps_the_reader_on_the_same_message() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.selected = Some(3);
        list.toggle_threading(rect(), &metrics());
        assert_eq!(list.selected, Some(3));
        list.toggle_threading(rect(), &metrics());
        assert_eq!(list.selected, Some(3));
    }

    #[test]
    fn moving_down_follows_the_conversation_order() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.selected = Some(2);
        list.select(ListAction::NextRow, rect(), &metrics());
        // Flat, 4 sits two rows above 2; threaded, it is 2's reply.
        assert_eq!(list.selected, Some(4));
    }

    #[test]
    fn the_pointer_finds_the_column_boundaries() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        // Indicators (28) then the date (132) and the sender (28% of 800),
        // each boundary drawn in the middle of the padding after it.
        assert_eq!(list.column_at(162.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::Date));
        assert_eq!(list.column_at(386.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::From));
        assert_eq!(list.column_at(300.0, ROW_Y, rect(), &metrics(), &Mono), None);
        // The header bar is not the list.
        assert_eq!(list.column_at(386.0, 5.0, rect(), &metrics(), &Mono), None);
    }

    #[test]
    fn dragging_a_boundary_resizes_its_column() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        assert!(list.column_pressed(386.0, ROW_Y, rect(), &metrics(), &Mono));
        list.column_dragged(486.0, rect(), &metrics(), &Mono);
        assert!(list.column_released());
        assert_eq!(list.column_at(486.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::From));
        // Kept as a fraction of the pane, so a resize keeps the proportion.
        let wider = Rect { w: 1600.0, ..rect() };
        assert_eq!(list.column_at(812.0, ROW_Y, wider, &metrics(), &Mono), Some(Column::From));
    }

    #[test]
    fn a_column_never_drags_narrower_than_its_minimum() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        assert!(list.column_pressed(162.0, ROW_Y, rect(), &metrics(), &Mono));
        list.column_dragged(0.0, rect(), &metrics(), &Mono);
        // The date column stops at 32 px, so its boundary stops at 62.
        assert_eq!(list.column_at(62.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::Date));
    }

    #[test]
    fn a_press_off_the_boundaries_leaves_the_columns_alone() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        assert!(!list.column_pressed(300.0, ROW_Y, rect(), &metrics(), &Mono));
        list.column_dragged(486.0, rect(), &metrics(), &Mono);
        assert_eq!(list.column_at(386.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::From));
    }

    /// One row whose subject runs far past the pane's right edge.
    fn long_subject() -> Vec<ListedRow> {
        let mut rows = interleaved();
        rows[0].subject = "s".repeat(200);
        rows
    }

    /// Counts what gets measured, to keep the row-wide measuring pass off
    /// the paths that cannot need it.
    struct Counting(std::cell::Cell<usize>);

    impl Measure for Counting {
        fn measure_str(&self, text: &str, size: f32) -> f64 {
            self.0.set(self.0.get() + 1);
            Mono.measure_str(text, size)
        }
    }

    #[test]
    fn staying_at_the_left_edge_measures_no_subjects() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        let counting = Counting(std::cell::Cell::new(0));
        // A vertical wheel tick carries no sideways delta.
        list.scroll_horizontally(0.0, rect(), &metrics(), &counting);
        // As does scrolling back when the rows already sit at the left.
        list.scroll_horizontally(50.0, rect(), &metrics(), &counting);
        assert_eq!(counting.0.get(), 0);
        list.scroll_horizontally(-50.0, rect(), &metrics(), &counting);
        assert!(counting.0.get() > list.rows.len());
    }

    #[test]
    fn rows_that_fit_do_not_scroll_sideways() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 0.0);
    }

    #[test]
    fn a_long_subject_scrolls_into_view_and_no_further() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 100.0);
        // Subject at 388, 1600 px of it, and a trailing pad: 1192 past the
        // 800-px pane.
        list.scroll_horizontally(-5000.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 1192.0);
        list.scroll_horizontally(5000.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 0.0);
    }

    #[test]
    fn scrolling_sideways_leaves_the_fixed_columns_where_they_are() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 100.0);
        // The date and sender boundaries are where they were at rest.
        assert_eq!(list.column_at(162.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::Date));
        assert_eq!(list.column_at(386.0, ROW_Y, rect(), &metrics(), &Mono), Some(Column::From));
    }

    #[test]
    fn a_widened_column_pushes_the_subject_further_out() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        assert!(list.column_pressed(386.0, ROW_Y, rect(), &metrics(), &Mono));
        list.column_dragged(486.0, rect(), &metrics(), &Mono);
        list.scroll_horizontally(-5000.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 1292.0);
    }

    /// `count` rows in store order, the one at `long_at` carrying a subject
    /// that runs far past the pane.
    fn many_rows(count: usize, long_at: usize) -> Vec<ListedRow> {
        let mut rows: Vec<ListedRow> = (0..count)
            .map(|index| {
                row(index as i64 + 1, (count - index) as i64 * 100, index as i64 + 1, 0)
            })
            .collect();
        rows[long_at].subject = "s".repeat(200);
        rows
    }

    /// A gesture, as the wheel handler hands one to the list.
    fn wheel(list: &mut MessagesList, vertical: f64, horizontal: f64, started: bool, at: Instant) {
        list.scroll_wheel(vertical, horizontal, started, at, rect(), &metrics(), &Mono);
    }

    #[test]
    fn a_long_subject_below_the_pane_opens_no_sideways_room() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 100));
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 0.0);
        // Scrolled down to that row, the same gesture reaches.
        list.scroll_by(-2000.0, rect(), &metrics());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        assert_eq!(list.h_scroll, 100.0);
    }

    #[test]
    fn a_gesture_that_starts_downwards_ignores_sideways_drift() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let now = Instant::now();
        wheel(&mut list, -30.0, -5.0, true, now);
        assert_eq!(list.scroll, 30.0);
        assert_eq!(list.h_scroll, 0.0);
        // The drift outgrows the vertical delta, but the axis is settled.
        wheel(&mut list, -2.0, -50.0, false, now + Duration::from_millis(20));
        assert_eq!(list.scroll, 32.0);
        assert_eq!(list.h_scroll, 0.0);
    }

    #[test]
    fn a_gesture_that_starts_sideways_ignores_vertical_drift() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let now = Instant::now();
        wheel(&mut list, -4.0, -30.0, true, now);
        assert_eq!(list.scroll, 0.0);
        assert_eq!(list.h_scroll, 30.0);
        wheel(&mut list, -100.0, -10.0, false, now + Duration::from_millis(20));
        assert_eq!(list.scroll, 0.0);
        assert_eq!(list.h_scroll, 40.0);
    }

    #[test]
    fn a_gesture_moves_on_both_axes_until_the_sample_settles_it() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let now = Instant::now();
        // Three pixels tell the two axes apart badly. Nothing is dropped
        // while that is so, or a gesture whose sideways part has nowhere to
        // go would open with events that move nothing.
        wheel(&mut list, -3.0, -1.0, true, now);
        assert_eq!(list.scroll, 3.0);
        assert_eq!(list.h_scroll, 1.0);
        // The next event swings the sample sideways and past the threshold,
        // and from there the vertical part is dropped.
        wheel(&mut list, -1.0, -20.0, false, now + Duration::from_millis(10));
        assert_eq!(list.scroll, 3.0);
        assert_eq!(list.h_scroll, 21.0);
        wheel(&mut list, -40.0, -1.0, false, now + Duration::from_millis(20));
        assert_eq!(list.scroll, 3.0);
        assert_eq!(list.h_scroll, 22.0);
    }

    #[test]
    fn a_pause_ends_the_gesture_and_the_next_one_picks_its_own_axis() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let now = Instant::now();
        wheel(&mut list, -4.0, -30.0, true, now);
        assert_eq!(list.h_scroll, 30.0);
        // Far enough after the last event to be a gesture of its own, even
        // with no word from the platform that the fingers lifted.
        wheel(&mut list, -100.0, -1.0, false, now + Duration::from_millis(400));
        assert_eq!(list.scroll, 100.0);
        assert_eq!(list.h_scroll, 30.0);
    }

    #[test]
    fn only_the_rows_that_overrun_their_column_move_sideways() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        let content = pane_content(rect(), &metrics());
        let widths = list.widths(content, &Mono, &metrics());
        let room = list.subject_room(content, &widths, &metrics());
        // A subject with room to spare does not move at all.
        let fits = Mono.measure_str("message 4", 12.0);
        assert_eq!(list.subject_shift(fits, room, &metrics()), 0.0);
        // One that overruns by less than the scroll moves by its overrun, so
        // it comes to rest with its last character against the pane's edge.
        assert_eq!(list.subject_shift(room - metrics().pad + 30.0, room, &metrics()), 30.0);
        // Only a subject that overruns by the whole scroll takes all of it.
        let long = Mono.measure_str(&"s".repeat(200), 12.0);
        assert_eq!(list.subject_shift(long, room, &metrics()), 100.0);
    }

    #[test]
    fn an_indented_reply_counts_its_indent_against_the_room_it_has() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.h_scroll = 100.0;
        let content = pane_content(rect(), &metrics());
        let widths = list.widths(content, &Mono, &metrics());
        let room = list.subject_room(content, &widths, &metrics());
        // The same subject sits deeper in the pane once it is indented, so
        // it runs out of room sooner and moves where the flat row does not.
        let width = room - metrics().pad;
        assert_eq!(list.subject_shift(width, room, &metrics()), 0.0);
        let indent_step = Mono.measure_str("  ", 12.0);
        assert_eq!(list.subject_shift(width + indent_step, room, &metrics()), indent_step);
    }

    #[test]
    fn a_subject_is_shaped_once_however_often_its_row_is_painted() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let counting = Counting(std::cell::Cell::new(0));
        list.measure_subjects(0..20, &counting, &metrics());
        let first = counting.0.get();
        assert!(first > 20, "the first pass measures the band");
        // Asking again costs nothing.
        list.measure_subjects(0..20, &counting, &metrics());
        assert_eq!(counting.0.get(), first);
        // Scrolling on measures only what came into view.
        list.measure_subjects(1..21, &counting, &metrics());
        assert_eq!(counting.0.get(), first + 2);
        // A new font size starts over.
        let larger = UiMetrics { font_size: 14.0, ..metrics() };
        list.measure_subjects(0..20, &counting, &larger);
        assert!(counting.0.get() > first + 2);
    }

    #[test]
    fn reloading_the_rows_measures_the_subjects_again() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        let counting = Counting(std::cell::Cell::new(0));
        list.measure_subjects(0..20, &counting, &metrics());
        let first = counting.0.get();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), many_rows(200, 3));
        list.measure_subjects(0..20, &counting, &metrics());
        assert!(counting.0.get() > first);
    }

    #[test]
    fn reloading_the_rows_puts_the_columns_back_at_the_left() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        list.scroll_horizontally(-100.0, rect(), &metrics(), &Mono);
        list.set_rows(lb::MESSAGES_TITLE.to_string(), long_subject());
        assert_eq!(list.h_scroll, 0.0);
    }

    #[test]
    fn deleting_a_row_selects_the_next_one_down_the_conversation() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.toggle_threading(rect(), &metrics());
        list.selected = Some(4);
        list.remove_rows(&HashSet::from([4]));
        assert_eq!(list.selected, Some(1));
        // Losing 4 leaves thread 2 with only its oldest message, so the other
        // conversation is now the one with the newest message.
        assert_eq!(ids(&list), vec![1, 3, 2]);
    }

    /// Thread 10 (newest): 10, and 11 answering it. Thread 1: 1 forks into
    /// 2 and 3, and 2 forks into 4 and 5.
    fn forked_rows() -> Vec<ListedRow> {
        vec![
            row(11, 700, 10, 10),
            row(10, 600, 10, 0),
            row(5, 500, 1, 2),
            row(4, 400, 1, 2),
            row(3, 300, 1, 1),
            row(2, 200, 1, 1),
            row(1, 100, 1, 0),
        ]
    }

    fn forked() -> MessagesList {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), forked_rows());
        list.toggle_threading(rect(), &metrics());
        list
    }

    fn folded(list: &MessagesList) -> Vec<u32> {
        list.lines.iter().map(|line| line.folded).collect()
    }

    #[test]
    fn closing_a_fold_from_inside_it_selects_its_head() {
        let mut list = forked();
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 4, 5, 3]);
        list.selected = Some(4);
        assert!(list.close_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3]);
        assert_eq!(folded(&list), vec![0, 0, 0, 2, 0]);
        assert_eq!(list.selected, Some(2));
        // On a closed fold, `z c` closes the one around it.
        assert!(list.close_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1]);
        assert_eq!(list.selected, Some(1));
        // A top line heading no open fold has nothing around it to close.
        assert!(!list.close_fold(rect(), &metrics()));
    }

    #[test]
    fn revealing_a_message_inside_a_closed_fold_selects_its_head() {
        let mut list = forked();
        list.selected = Some(4);
        assert!(list.close_fold(rect(), &metrics()));
        list.selected = Some(10);
        assert!(list.reveal(5, rect(), &metrics()));
        assert_eq!(list.selected, Some(2));
    }

    #[test]
    fn opening_a_fold_restores_what_was_inside_it_as_it_was() {
        let mut list = forked();
        list.selected = Some(4);
        list.close_fold(rect(), &metrics());
        list.selected = Some(1);
        list.close_fold(rect(), &metrics());
        assert!(list.open_fold(rect(), &metrics()));
        // 2 stays closed: opening 1 opens only 1.
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3]);
        assert!(!list.open_fold(rect(), &metrics()), "already open");
        list.selected = Some(2);
        assert!(list.open_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 4, 5, 3]);
    }

    #[test]
    fn toggling_opens_a_closed_fold_and_closes_an_open_one() {
        let mut list = forked();
        list.selected = Some(2);
        assert!(list.toggle_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3]);
        assert!(list.toggle_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 4, 5, 3]);
        // A line heading nothing closes the fold it sits in.
        list.selected = Some(3);
        assert!(list.toggle_fold(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1]);
        assert_eq!(list.selected, Some(1));
    }

    #[test]
    fn more_and_reduce_step_the_fold_level_through_every_thread() {
        let mut list = forked();
        assert!(list.increase_folding(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3], "the deepest folds close first");
        assert!(list.increase_folding(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 1]);
        assert_eq!(folded(&list), vec![1, 4]);
        assert!(!list.increase_folding(rect(), &metrics()), "everything is closed");
        assert!(list.reduce_folding(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3]);
        assert!(list.reduce_folding(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 4, 5, 3]);
        assert!(!list.reduce_folding(rect(), &metrics()), "everything is open");
    }

    #[test]
    fn a_level_change_drops_the_folds_set_one_at_a_time() {
        let mut list = forked();
        list.selected = Some(10);
        list.close_fold(rect(), &metrics());
        assert_eq!(ids(&list), vec![10, 1, 2, 4, 5, 3]);
        assert!(list.reduce_folding(rect(), &metrics()));
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 4, 5, 3]);
    }

    #[test]
    fn folds_survive_the_rows_being_read_again() {
        let mut list = forked();
        list.selected = Some(2);
        list.close_fold(rect(), &metrics());
        list.refresh_rows(lb::MESSAGES_TITLE.to_string(), forked_rows());
        assert_eq!(ids(&list), vec![10, 11, 1, 2, 3]);
    }

    #[test]
    fn an_ungrouped_list_has_nothing_to_fold() {
        let mut list = MessagesList::new();
        list.set_rows(lb::MESSAGES_TITLE.to_string(), interleaved());
        list.selected = Some(4);
        assert!(!list.close_fold(rect(), &metrics()));
        assert!(!list.increase_folding(rect(), &metrics()));
        assert_eq!(list.lines.len(), list.rows.len());
    }
}
