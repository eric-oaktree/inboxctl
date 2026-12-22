//! A pane's frame and the arithmetic every scrolled, wrapped pane shares:
//! the title bar with its badge, the content rect under it, per-character
//! advances for wrapping, and scroll clamping.

use std::collections::HashMap;

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::style::style;
use super::UiMetrics;

/// Scroll arithmetic lives in [`super::scroll`]; panes reach it from here.
pub use super::scroll::{clamp_scroll, row_at};

/// Text measurement the wrapping widgets need; implemented by
/// [`TextRenderer`], stubbed in tests.
pub trait Measure {
    fn measure_str(&self, text: &str, size: f32) -> f64;
}

impl Measure for TextRenderer {
    fn measure_str(&self, text: &str, size: f32) -> f64 {
        self.measure(text, size)
    }
}

/// Fills the pane background and draws its title bar; returns the rect
/// left for the widget's content.
pub fn draw_pane_frame(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    title: &str,
) -> Rect {
    draw_pane_frame_on(canvas, text, m, rect, title, style().pane_bg)
}

/// [`draw_pane_frame`] for a pane that brings its own surface — the message
/// list, which sits on `paper` rather than on `pane_bg`.
pub fn draw_pane_frame_on(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    title: &str,
    background: Color,
) -> Rect {
    draw_pane_frame_badged(canvas, text, m, rect, title, HeaderTail::default(), background)
}

/// What a title bar carries at its right end, past the title itself.
///
/// The `badge` sits against the right edge: a standing property of the
/// pane, like the message list being threaded or the clock the Folders
/// pane carries, that belongs to the pane rather than to its name. The
/// `note` is a passing line the pane shows for as long as something is
/// happening — the account synchronization stage while a pass runs — and
/// is written to the badge's left. Keeping it here rather than beside the
/// title is what stops it from reading as part of the search query the
/// message list writes at the left end of the same bar.
///
/// Both are written in the theme's badge ink so neither reads as one long
/// label with the title. A bar too narrow to hold everything drops the
/// note first and the badge second: the title is never written over.
#[derive(Debug, Default, Clone, Copy)]
pub struct HeaderTail<'a> {
    pub note: Option<&'a str>,
    pub badge: Option<&'a str>,
    /// A marker drawn ahead of the badge's text, in the same ink: the
    /// message list's grouping stands beside its count.
    pub marker: Option<Marker>,
    /// Width kept clear to the badge's left for something the pane's owner
    /// draws there itself; the note goes to the left of it.
    pub reserved: f64,
}

impl<'a> HeaderTail<'a> {
    /// A bar carrying nothing but a standing badge.
    pub fn badge(badge: Option<&'a str>) -> Self {
        HeaderTail { note: None, badge, marker: None, reserved: 0.0 }
    }
}

/// A small figure drawn in a title bar's badge, in place of a word. Each
/// is built from axis-aligned strokes so it stays crisp at any scale, and
/// it is sized to the text beside it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Marker {
    /// A stem with a branch off it: rows grouped by conversation.
    Threaded,
    /// Three dots in a column: rows one under another, ungrouped.
    Flat,
}

impl Marker {
    /// The square the marker is drawn in, as a side length: the text's
    /// ink height, so it reads at the weight of a capital beside it.
    pub fn side(m: &UiMetrics) -> f64 {
        (m.ink_height * 0.8).round().max(4.0)
    }

    /// The air between the marker and the text after it.
    pub fn gap(m: &UiMetrics) -> f64 {
        (m.pad / 2.0).round().max(2.0)
    }

    /// The width the marker takes in the bar, gap included.
    pub fn width(m: &UiMetrics) -> f64 {
        Self::side(m) + Self::gap(m)
    }

    /// Draws the marker with its top-left corner at `(x, y)`, `side`
    /// square, in `color`.
    pub fn draw(self, canvas: &mut Canvas, x: f64, y: f64, side: f64, color: Color) {
        // A stroke is one device pixel at 1x and grows with the scale, so
        // the figure keeps the weight of the guides in the list below.
        let stroke = (side / 7.0).round().max(1.0);
        let dot = (stroke * 1.5).round().max(stroke);
        let x = x.round();
        let y = y.round();
        match self {
            Marker::Flat => {
                // Three dots down the middle, the end ones on the edges.
                let cx = x + ((side - dot) / 2.0).round();
                for step in 0..3 {
                    let cy = y + ((side - dot) * step as f64 / 2.0).round();
                    canvas.fill_rect(Rect { x: cx, y: cy, w: dot, h: dot }, color);
                }
            }
            Marker::Threaded => {
                // A stem down the left third, a branch leaving it halfway
                // down for the right edge, and a dot at each end of both.
                let stem_x = x + ((side / 3.0) - stroke / 2.0).round();
                let mid_y = y + (side / 2.0 - stroke / 2.0).round();
                canvas.fill_rect(Rect { x: stem_x, y, w: stroke, h: side }, color);
                canvas.fill_rect(Rect { x: stem_x, y: mid_y, w: x + side - stem_x, h: stroke }, color);
                let dot_x = stem_x - ((dot - stroke) / 2.0).round();
                canvas.fill_rect(Rect { x: dot_x, y, w: dot, h: dot }, color);
                canvas.fill_rect(Rect { x: dot_x, y: y + side - dot, w: dot, h: dot }, color);
                canvas.fill_rect(
                    Rect { x: x + side - dot, y: mid_y - ((dot - stroke) / 2.0).round(), w: dot, h: dot },
                    color,
                );
            }
        }
    }
}

/// [`draw_pane_frame_on`] with a [`HeaderTail`] at the right end of the
/// title bar.
pub fn draw_pane_frame_badged(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    title: &str,
    tail: HeaderTail<'_>,
    background: Color,
) -> Rect {
    // A pane is named in bold capitals: the bar is the one place in the
    // window where a word is a label and never a piece of the mail, and
    // setting it apart by weight and case is what keeps it from reading
    // as the first row of the pane under it.
    draw_pane_frame_titled(canvas, text, m, rect, &title.to_uppercase(), tail, background)
}

/// [`draw_pane_frame_badged`] for a bar that carries something written
/// elsewhere instead of a name the window chose: the search query the
/// message list is showing, or the path of the file an editor holds. Their
/// case is part of what they name, so it is set as given; `from:Ann
/// is:unread` upcased is no longer the query it stands for, and an upcased
/// path is no longer a path on disk. The bar keeps the weight and the ink
/// of every other title.
pub fn draw_pane_frame_written(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    title: &str,
    tail: HeaderTail<'_>,
    background: Color,
) -> Rect {
    draw_pane_frame_titled(canvas, text, m, rect, title, tail, background)
}

/// The shared body of the two: everything but the case of `title`, which
/// its callers have already settled.
fn draw_pane_frame_titled(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    title: &str,
    tail: HeaderTail<'_>,
    background: Color,
) -> Rect {
    canvas.fill_rect(rect, background);
    let header = Rect { h: m.header_height, ..rect };
    canvas.fill_rect(header, style().header_bg);
    let baseline = m.baseline_in(header.y, m.header_height);
    text.draw_text_weighted(
        canvas,
        title,
        rect.x + m.pad,
        baseline,
        m.font_size,
        style().header_text,
        header,
        true,
    );
    if tail.note.is_some() || tail.badge.is_some() {
        let title_end = rect.x + m.pad + text.measure_weighted(title, m.font_size, true);
        // The marker is part of the badge: it takes its room and goes
        // where the badge goes, ahead of the text.
        let marker_width = tail.marker.map_or(0.0, |_| Marker::width(m));
        let (note_x, badge_x) = header_tail_x(
            title_end,
            rect.x + rect.w - m.pad,
            m.pad,
            tail.note.map(|note| text.measure(note, m.font_size)),
            tail.badge.map(|badge| text.measure(badge, m.font_size) + marker_width),
            tail.reserved,
        );
        let ink = style().header_badge;
        if let (Some(marker), Some(x)) = (tail.marker, badge_x) {
            let side = Marker::side(m);
            let top = baseline - m.ascent + ((m.ink_height - side) / 2.0).round();
            marker.draw(canvas, x, top, side, ink);
        }
        for (piece, x) in [(tail.note, note_x), (tail.badge, badge_x.map(|x| x + marker_width))] {
            let (Some(piece), Some(x)) = (piece, x) else { continue };
            text.draw_text(canvas, piece, x, baseline, m.font_size, ink, header);
        }
    }
    pane_content(rect, m)
}

/// Where a title bar's badge and note start, given how wide each is drawn.
///
/// The badge is set against `right`, the note a clear gap to its left, and
/// neither is placed where it would reach the title's ink, which ends at
/// `title_end`. A bar with room for one of the two keeps the badge, since
/// the note passes and the badge does not.
fn header_tail_x(
    title_end: f64,
    right: f64,
    gap: f64,
    note_width: Option<f64>,
    badge_width: Option<f64>,
    reserved: f64,
) -> (Option<f64>, Option<f64>) {
    let mut edge = right;
    let mut badge_x = None;
    if let Some(width) = badge_width {
        let x = edge - width;
        if x >= title_end + gap {
            badge_x = Some(x);
            edge = x;
        }
    }
    let mut note_x = None;
    if let Some(width) = note_width {
        // Two pads between the note and the badge, so the same ink twice
        // over reads as two things rather than one run.
        let separation = if badge_x.is_some() { gap * 2.0 } else { 0.0 };
        let x = edge - reserved - separation - width;
        if x >= title_end + gap {
            note_x = Some(x);
        }
    }
    (note_x, badge_x)
}

/// A rectangle's edge, `thickness` pixels wide, drawn inside it.
pub fn outline(canvas: &mut Canvas, rect: Rect, color: Color, thickness: f64) {
    let t = thickness.max(1.0).min(rect.w.min(rect.h) / 2.0);
    canvas.fill_rect(Rect { h: t, ..rect }, color);
    canvas.fill_rect(Rect { y: rect.bottom() - t, h: t, ..rect }, color);
    canvas.fill_rect(Rect { w: t, ..rect }, color);
    canvas.fill_rect(Rect { x: rect.right() - t, w: t, ..rect }, color);
}

/// The part of a pane rect left for content below its title bar.
pub fn pane_content(rect: Rect, m: &UiMetrics) -> Rect {
    Rect {
        x: rect.x,
        y: rect.y + m.header_height,
        w: rect.w,
        h: (rect.h - m.header_height).max(0.0),
    }
}

/// Per-character advances for one wrap pass. [`Measure`] caches too, but
/// keyed by string, so each lookup allocates — and, for the shaping
/// renderer, shapes a layout it then keeps; a text to wrap is a few dozen
/// distinct characters repeated, and this keeps them one lookup away.
///
/// ASCII gets a flat table rather than the map: wrapping is one lookup per
/// character of the whole body, and a 632 KB message is most of a million
/// of them. Hashing each one costs more than every other part of the wrap
/// put together, and mail is ASCII with exceptions.
pub struct CharWidths<'a> {
    text: &'a dyn Measure,
    font_size: f32,
    ascii: [f64; 128],
    widths: HashMap<char, f64>,
}

/// Stands for "not measured yet" in the ASCII table: no glyph advance is
/// ever NaN, and it costs nothing to test for.
const UNMEASURED: f64 = f64::NAN;

impl<'a> CharWidths<'a> {
    pub fn new(text: &'a dyn Measure, font_size: f32) -> Self {
        CharWidths { text, font_size, ascii: [UNMEASURED; 128], widths: HashMap::new() }
    }

    pub fn advance(&mut self, c: char) -> f64 {
        let code = c as usize;
        if code < self.ascii.len() {
            let cached = self.ascii[code];
            if !cached.is_nan() {
                return cached;
            }
            let width = self.measure(c);
            self.ascii[code] = width;
            return width;
        }
        match self.widths.get(&c) {
            Some(width) => *width,
            None => {
                let width = self.measure(c);
                self.widths.insert(c, width);
                width
            }
        }
    }

    fn measure(&self, c: char) -> f64 {
        self.text.measure_str(c.encode_utf8(&mut [0; 4]), self.font_size)
    }
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::metrics;
    use super::super::super::draw::Canvas;
    use super::super::super::font::TextRenderer;
    use super::{
        header_tail_x, draw_pane_frame_badged, draw_pane_frame_written, Color, HeaderTail, Marker, Rect,
        style,
    };

    /// A pane is named in capitals whatever case the caller holds the name
    /// in, and the badge beside it keeps the case it was given: the name is
    /// a label, the badge is a reading off the pane.
    #[test]
    fn a_pane_is_named_in_capitals_and_its_badge_is_left_alone() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let mut canvas = Canvas::new(400, 200);
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        text.begin_capture();
        draw_pane_frame_badged(
            &mut canvas,
            &mut text,
            &m,
            rect,
            "Fastmail/Github",
            HeaderTail::badge(Some("(threads)")),
            style().pane_bg,
        );
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        let written: Vec<&str> = drawn.iter().map(|run| run.text.as_str()).collect();
        assert!(written.contains(&"FASTMAIL/GITHUB"), "drew {written:?}");
        assert!(written.contains(&"(threads)"), "drew {written:?}");
    }

    /// A query is not the pane's name but the reader's own words, and its
    /// case belongs to them: upcased, `from:Ann` is a bar naming a query
    /// nobody ran. The badge beside it is left alone as ever.
    #[test]
    fn a_query_is_written_into_the_bar_the_way_it_was_typed() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let mut canvas = Canvas::new(400, 200);
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        text.begin_capture();
        draw_pane_frame_written(
            &mut canvas,
            &mut text,
            &m,
            rect,
            "from:Ann is:unread",
            HeaderTail::badge(Some("(threads)")),
            style().pane_bg,
        );
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        let written: Vec<&str> = drawn.iter().map(|run| run.text.as_str()).collect();
        assert!(written.contains(&"from:Ann is:unread"), "drew {written:?}");
        assert!(written.contains(&"(threads)"), "drew {written:?}");
    }

    /// The badge is set against the right edge and the name runs from the
    /// left, so the name's width decides whether both fit. Measured light
    /// while drawn bold, a long name would be written under its own badge.
    #[test]
    fn a_pane_too_narrow_for_both_keeps_its_name() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let mut canvas = Canvas::new(400, 200);
        let m = metrics();
        let narrow = Rect { x: 0.0, y: 0.0, w: 60.0, h: 200.0 };
        text.begin_capture();
        draw_pane_frame_badged(
            &mut canvas,
            &mut text,
            &m,
            narrow,
            "Fastmail/Github",
            HeaderTail::badge(Some("(threads)")),
            style().pane_bg,
        );
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        let written: Vec<&str> = drawn.iter().map(|run| run.text.as_str()).collect();
        assert!(written.contains(&"FASTMAIL/GITHUB"), "drew {written:?}");
        assert!(!written.contains(&"(threads)"), "drew {written:?}");
    }

    /// The synchronization line belongs at the right end of the bar, past
    /// the query the reader typed at its left end, and ahead of the badge
    /// that stands there whatever is happening.
    #[test]
    fn a_passing_note_is_written_between_the_query_and_the_badge() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let mut canvas = Canvas::new(800, 200);
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 800.0, h: 200.0 };
        text.begin_capture();
        draw_pane_frame_written(
            &mut canvas,
            &mut text,
            &m,
            rect,
            "from:Ann",
            HeaderTail { note: Some("work: folder 1 of 17"), badge: Some("500"), marker: None, reserved: 0.0 },
            style().pane_bg,
        );
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        let at = |wanted: &str| {
            drawn
                .iter()
                .find(|run| run.text == wanted)
                .unwrap_or_else(|| panic!("{wanted} was not drawn, drew {drawn:?}"))
                .x
        };
        assert!(at("from:Ann") < at("work: folder 1 of 17"));
        assert!(at("work: folder 1 of 17") < at("500"));
    }

    /// A bar with room for one of the two keeps the count, which is a
    /// standing reading of the pane, over the note, which passes.
    #[test]
    fn a_bar_too_narrow_for_both_drops_the_note_and_keeps_the_badge() {
        let title_end = 100.0;
        let (note, badge) = header_tail_x(title_end, 300.0, 8.0, Some(60.0), Some(30.0), 0.0);
        assert_eq!(badge, Some(270.0));
        assert_eq!(note, Some(270.0 - 16.0 - 60.0));

        // The same pieces on a bar whose title leaves room for one.
        let (note, badge) = header_tail_x(240.0, 300.0, 8.0, Some(60.0), Some(30.0), 0.0);
        assert_eq!(badge, Some(270.0));
        assert_eq!(note, None);

        // And a bar that cannot hold even the badge writes over nothing.
        let (note, badge) = header_tail_x(290.0, 300.0, 8.0, Some(60.0), Some(30.0), 0.0);
        assert_eq!((note, badge), (None, None));
    }

    /// Room kept beside the badge moves the note left by as much, and
    /// leaves the badge where it was.
    #[test]
    fn room_reserved_beside_the_badge_pushes_the_note_clear_of_it() {
        let (plain_note, plain_badge) = header_tail_x(0.0, 300.0, 8.0, Some(60.0), Some(30.0), 0.0);
        let (note, badge) = header_tail_x(0.0, 300.0, 8.0, Some(60.0), Some(30.0), 50.0);
        assert_eq!(badge, plain_badge);
        assert_eq!(note, plain_note.map(|x| x - 50.0));
    }

    /// With no badge to sit beside, the note takes the badge's place
    /// against the right edge rather than leaving a gap there.
    #[test]
    fn a_note_alone_sits_against_the_right_edge() {
        let (note, badge) = header_tail_x(0.0, 300.0, 8.0, Some(60.0), None, 0.0);
        assert_eq!(note, Some(240.0));
        assert_eq!(badge, None);
    }

    /// A marker is part of the badge: the count keeps its place against
    /// the right edge, and the figure is painted in the room ahead of it,
    /// in the badge's own ink.
    #[test]
    fn a_marker_takes_its_room_ahead_of_the_badge_and_is_painted_there() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let m = metrics();
        let rect = Rect { x: 0.0, y: 0.0, w: 400.0, h: 200.0 };
        let count_x = |marker: Option<Marker>, canvas: &mut Canvas, text: &mut TextRenderer| {
            text.begin_capture();
            draw_pane_frame_badged(
                canvas,
                text,
                &m,
                rect,
                "Inbox",
                HeaderTail { note: None, badge: Some("22950"), marker, reserved: 0.0 },
                style().pane_bg,
            );
            let mut drawn = Vec::new();
            text.take_capture(&mut drawn);
            drawn.iter().find(|run| run.text == "22950").map(|run| run.x).expect("the count is drawn")
        };
        let mut bare = Canvas::new(400, 200);
        let bare_x = count_x(None, &mut bare, &mut text);
        for marker in [Marker::Threaded, Marker::Flat] {
            let mut marked = Canvas::new(400, 200);
            let marked_x = count_x(Some(marker), &mut marked, &mut text);
            assert_eq!(marked_x, bare_x, "{marker:?}");
            // Ahead of the count, where the marker's room is, the marked
            // bar differs from the bare one: the figure is there.
            let band = |canvas: &Canvas| {
                let mut ink = Vec::new();
                for y in 0..m.header_height as usize {
                    for x in (bare_x - Marker::width(&m)) as usize..bare_x as usize {
                        let i = (y * canvas.width + x) * 4;
                        ink.extend_from_slice(&canvas.pixels[i..i + 3]);
                    }
                }
                ink
            };
            assert_ne!(band(&marked), band(&bare), "{marker:?} left no ink");
        }
    }

    /// The two figures are told apart on the canvas, whatever the scale.
    #[test]
    fn the_two_markers_draw_differently_at_every_scale() {
        for side in [6.0, 11.0, 16.0, 33.0] {
            let ink = Color { r: 10, g: 20, b: 30 };
            let mut threaded = Canvas::new(40, 40);
            let mut flat = Canvas::new(40, 40);
            Marker::Threaded.draw(&mut threaded, 2.0, 2.0, side, ink);
            Marker::Flat.draw(&mut flat, 2.0, 2.0, side, ink);
            assert_ne!(threaded.pixels, flat.pixels, "side {side}");
            let inside = |canvas: &Canvas| {
                (0..40 * 40).all(|i| {
                    let (x, y) = (i % 40, i / 40);
                    let painted = canvas.pixels[i * 4..i * 4 + 3] != [0, 0, 0];
                    !painted || (x >= 2 && y >= 2 && (x as f64) < 2.0 + side && (y as f64) < 2.0 + side)
                })
            };
            assert!(inside(&threaded) && inside(&flat), "side {side} paints outside its square");
        }
    }
}
