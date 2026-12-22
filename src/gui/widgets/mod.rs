//! Pane widgets. Each owns its view state (scroll offset, selection),
//! draws itself into a pane rect, and answers clicks and scrolls there.

pub mod body;
pub use crate::shared::widgets::completion;
pub mod confirm;
pub mod display_rules_syntax;
pub use crate::shared::widgets::editor;
pub mod file_name;
/// What the widget tests stand on: the shared widgets' own, since these
/// are drawn with the same metrics and pressed with the same keys.
#[cfg(test)]
pub mod fixtures {
    pub use crate::shared::widgets::fixtures::*;
}
pub mod help;
pub mod links;
pub mod message_box;
pub mod messages_list;
pub mod picker;
pub mod pill;
pub mod prompt;
pub mod rules_syntax;
pub mod screen_text;
pub use crate::shared::widgets::scrollbar;
pub mod shortcuts_syntax;
pub mod sync_status;
pub use crate::shared::widgets::text_input;
pub mod toml_syntax;
pub mod tree;
pub mod wizard;

use std::borrow::Cow;

use crate::rules::display_rules::{Alignment, MatchSpan, Part, Rewrite, Rgb, Styled};

use super::draw::{Canvas, Color, Rect};
use super::font::TextRenderer;
pub use crate::shared::widgets::pane::{
    clamp_scroll, draw_pane_frame, draw_pane_frame_badged, draw_pane_frame_on,
    draw_pane_frame_written, pane_content, row_at, CharWidths, HeaderTail, Marker, Measure,
};

/// The colors every widget draws with; the theme file behind them is
/// picked by `[ui] theme` (see [`super::theme`]).
pub use super::theme::style;

pub use crate::shared::widgets::scroll::reveal_row;
pub use crate::shared::widgets::UiMetrics;
use crate::shared::widgets::completion::CompletionStyle;
use crate::shared::widgets::modal::{ModalStyle, ModalWidth};
use crate::shared::widgets::text_input::TextInputStyle;

/// The theme's colors for a text field.
pub fn input_style() -> TextInputStyle {
    let s = style();
    TextInputStyle { text: s.text, field_bg: s.field_bg, cursor_bg: s.cursor_bg, cursor_text: s.cursor_text }
}

/// The theme's colors for a panel drawn over the window, and its buttons.
pub fn modal_style() -> ModalStyle {
    let s = style();
    ModalStyle {
        edge: s.splitter,
        pane_bg: s.pane_bg,
        header_bg: s.header_bg,
        header_text: s.header_text,
        button_bg: s.field_bg,
        button_text: s.text,
        primary_bg: s.selected_bg,
        primary_text: s.selected_text,
        focus_ring: s.cursor_bg,
    }
}

/// How wide the picker, the prompt, the confirmation and the message box
/// may be.
pub const DIALOG_WIDTH: ModalWidth = ModalWidth { share: 0.6, min: 280.0, max: 560.0 };

/// The theme's colors for a suggestion list.
pub fn completion_style() -> CompletionStyle {
    let s = style();
    CompletionStyle {
        text: s.text,
        pane_bg: s.pane_bg,
        selected_bg: s.selected_bg,
        selected_text: s.selected_text,
        splitter: s.splitter,
    }
}

pub fn rgb((r, g, b): Rgb) -> Color {
    Color::rgb(r, g, b)
}

/// One styled run inside a drawn string: a `match` span of a display rule,
/// or a link in a message body. A `None` keeps what the text around it
/// uses.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TextSpan {
    pub start: usize,
    pub end: usize,
    pub color: Option<Color>,
    pub background: Option<Color>,
}

/// The draw-ready styling of one part of a row under a display-rule
/// rewrite: the display string (prefix + the text as `match` rewrote it +
/// suffix), the styled spans over it — the prefix and suffix pieces with
/// colors of their own, then the `match` spans — the text-color override,
/// and the background.
pub fn part_display<'a>(
    rewrite: Option<&Rewrite>,
    part: Part,
    text: &'a str,
) -> (Cow<'a, str>, Vec<TextSpan>, Option<Color>, Option<Color>) {
    let Some(rewrite) = rewrite else {
        return (Cow::Borrowed(text), Vec::new(), None, None);
    };
    let style = rewrite.part(part);
    let (body, spans) = rewrite.apply_matches(part, text, style.prefix.len());
    let suffix_at = style.prefix.len() + body.len();
    let display = if style.prefix.is_empty() && style.suffix.is_empty() {
        body
    } else {
        Cow::Owned(format!("{}{body}{}", style.prefix, style.suffix))
    };
    let spans = style
        .prefix_spans
        .iter()
        .copied()
        .chain(spans)
        .chain(style.suffix_spans.iter().map(|span| MatchSpan {
            start: span.start + suffix_at,
            end: span.end + suffix_at,
            ..*span
        }))
        .map(|span| TextSpan {
            start: span.start,
            end: span.end,
            color: span.color.map(rgb),
            background: span.background.map(rgb),
        })
        .collect();
    (display, spans, style.color.map(rgb), style.background.map(rgb))
}

/// Where a row's `align` action splits its part, as a byte offset into
/// `display` — the string [`part_display`] returned for the same part.
/// The gap is looked for in that drawn text with the prefix and suffix
/// held apart, so a `match` replacement that lengthens or shortens the
/// part carries the offset along instead of leaving it pointing into
/// text nothing draws.
pub fn part_alignment<'a>(
    rewrite: Option<&'a Rewrite>,
    part: Part,
    display: &str,
) -> Option<(&'a Alignment, usize)> {
    let rewrite = rewrite?;
    let style = rewrite.part(part);
    let body = display.get(style.prefix.len()..display.len().checked_sub(style.suffix.len())?)?;
    let (alignment, at) = rewrite.alignment(part, body)?;
    Some((alignment, at + style.prefix.len()))
}

/// The words a part's `rsuffix` actions pin to the right edge of its
/// column, in file order. Empty when the part has none.
pub fn part_rsuffix(rewrite: Option<&Rewrite>, part: Part) -> &[Styled] {
    rewrite.map_or(&[], |rewrite| rewrite.part(part).rsuffix.as_slice())
}

/// How wide a part's pinned run draws: the words with one space between
/// them. Zero when there are none.
pub fn rsuffix_width(run: &[Styled], text: &dyn Measure, font_size: f32) -> f64 {
    if run.is_empty() {
        return 0.0;
    }
    let words: f64 = run.iter().map(|word| text.measure_str(&word.text, font_size)).sum();
    words + (run.len() - 1) as f64 * text.measure_str(" ", font_size)
}

/// The room a part's pinned run takes off the right of its column: its
/// width and one pad holding the column's text off it. Zero when the
/// part has none, so a column with no `rsuffix` on a row is as wide as
/// it was.
pub fn rsuffix_reserve(run: &[Styled], text: &dyn Measure, m: &UiMetrics) -> f64 {
    if run.is_empty() {
        return 0.0;
    }
    rsuffix_width(run, text, m.font_size) + m.pad
}

/// Draws a part's pinned run ending at `right`, each word in its own color
/// (or `color`) made readable on `surface`, with `background` filled
/// behind the run over `band`'s vertical extent and a word's own
/// background over the word. The run never moves with the column's
/// scroll: it is placed off the column's edge, not off the text.
#[allow(clippy::too_many_arguments)]
pub fn draw_rsuffix(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    run: &[Styled],
    right: f64,
    baseline: f64,
    color: Color,
    background: Option<Color>,
    surface: Color,
    band: Rect,
    clip: Rect,
    bold: bool,
) {
    if run.is_empty() {
        return;
    }
    let space = text.measure_weighted(" ", m.font_size, bold);
    let widths: Vec<f64> =
        run.iter().map(|word| text.measure_weighted(&word.text, m.font_size, bold)).collect();
    let width = widths.iter().sum::<f64>() + (run.len() - 1) as f64 * space;
    let mut x = right - width;
    if let Some(background) = background {
        let fill = clip_x(clip, x, width);
        canvas.fill_rect(Rect { x: fill.x, y: band.y, w: fill.w, h: band.h }, background);
    }
    for (word, width) in run.iter().zip(widths) {
        let word_background = word.background.map(rgb);
        if let Some(fill) = word_background {
            let run = clip_x(clip, x, width);
            canvas.fill_rect(Rect { x: run.x, y: band.y, w: run.w, h: band.h }, fill);
        }
        let word_color = word
            .color
            .map_or(color, |c| rgb(c).readable_on(word_background.or(background).unwrap_or(surface)));
        text.draw_text_weighted(canvas, &word.text, x, baseline, m.font_size, word_color, clip, bold);
        x += width + space;
    }
}

/// Draws `s`, styling the byte ranges in `spans` (sorted, non-overlapping,
/// from [`part_display`]) and everything else with `color`. A span
/// background fills `band`'s vertical extent — its own `x`/`w` are the
/// measured run — clipped to `clip`. `gap` is an `align` action's stretch —
/// extra room opened at a byte offset (from [`part_alignment`]), so what
/// follows it lands on the column the rule lines its rows up on. Returns
/// the pen position after the last run.
#[allow(clippy::too_many_arguments)]
pub fn draw_text_with_spans(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    s: &str,
    spans: &[TextSpan],
    gap: Option<(usize, f64)>,
    x: f64,
    baseline: f64,
    color: Color,
    band: Rect,
    clip: Rect,
    bold: bool,
) -> f64 {
    if spans.is_empty() && gap.is_none() {
        return text.draw_text_weighted(canvas, s, x, baseline, m.font_size, color, clip, bold);
    }
    // The string as styled runs: each span in its own colors, everything
    // between them in `color` and unfilled.
    let mut runs: Vec<(usize, usize, Color, Option<Color>)> = Vec::new();
    let mut pos = 0;
    for span in spans {
        if span.start > pos {
            runs.push((pos, span.start, color, None));
        }
        runs.push((span.start, span.end, span.color.unwrap_or(color), span.background));
        pos = span.end;
    }
    if pos < s.len() {
        runs.push((pos, s.len(), color, None));
    }
    // A gap inside a run splits it, so the stretch can open between the
    // two halves rather than swallowing the run's color.
    if let Some((at, _)) = gap
        && let Some(index) = runs.iter().position(|&(start, end, ..)| start < at && at < end)
    {
        let (start, end, run_color, run_background) = runs[index];
        runs[index] = (start, at, run_color, run_background);
        runs.insert(index + 1, (at, end, run_color, run_background));
    }
    let mut x = x;
    let mut stretched = gap.is_none();
    for (start, end, run_color, run_background) in runs {
        if let Some((at, width)) = gap
            && !stretched
            && start >= at
        {
            x += width;
            stretched = true;
        }
        let segment = &s[start..end];
        let width = text.measure_weighted(segment, m.font_size, bold);
        if let Some(background) = run_background {
            let run = clip_x(clip, x, width);
            canvas.fill_rect(Rect { x: run.x, y: band.y, w: run.w, h: band.h }, background);
        }
        text.draw_text_weighted(
            canvas, segment, x, baseline, m.font_size, run_color, clip, bold,
        );
        x += width;
    }
    x
}

/// `container` narrowed to the horizontal run starting at `x`, `w` wide.
pub fn clip_x(container: Rect, x: f64, w: f64) -> Rect {
    let left = x.max(container.x);
    let right = (x + w).min(container.right());
    Rect { x: left, y: container.y, w: (right - left).max(0.0), h: container.h }
}

/// Parses a `#rrggbb` string (as stored in the address book) into a Color.
pub fn parse_hex_color(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?;
    if hex.len() != 6 {
        return None;
    }
    let channel = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
    Some(Color::rgb(channel(0)?, channel(2)?, channel(4)?))
}

#[cfg(test)]
mod tests {
    use super::UiMetrics;

    /// The prefix's and suffix's own colors are drawn as spans beside the
    /// `match` ones, each over the byte range it occupies in the string
    /// the row draws.
    #[test]
    fn a_part_draws_its_prefix_and_suffix_colors_beside_the_match_spans() {
        let rules = crate::rules::display_rules::parse_display_rules(
            "x -> prefix:msg A color #ff0000, prefix:msg B, \
             match:msg /due/ bg #00ff00, suffix:msg Z color #0000ff",
        )
        .expect("rules");
        let rewrite = rules.rewrite_of_every_rule();
        let (display, spans, ..) = super::part_display(Some(&rewrite), crate::rules::display_rules::Part::Msg, "rent due");
        assert_eq!(display, "A B rent due Z");
        let ranges: Vec<(&str, bool, bool)> = spans
            .iter()
            .map(|span| (&display[span.start..span.end], span.color.is_some(), span.background.is_some()))
            .collect();
        assert_eq!(ranges, [("A", true, false), ("due", false, true), ("Z", true, false)]);
    }

    /// A face keeps its line gap inside the line box, under the descender.
    /// A row that centres the box therefore sits its words high by half
    /// that gap, which is what put five points of air over a selected row
    /// and eight under it. Centring the ink leaves the two equal.
    #[test]
    fn a_row_leaves_the_same_air_over_its_ascender_as_under_its_descender() {
        let m = UiMetrics {
            font_size: 13.0,
            line_height: 20.0,
            ascent: 12.0,
            // Four points of line gap: the box is taller than the ink.
            ink_height: 16.0,
            scale: 1.0,
            row_height: 24.0,
            header_height: 26.0,
            pad: 8.0,
        };
        let baseline = m.baseline_in(0.0, m.row_height);
        let over = baseline - m.ascent;
        let under = m.row_height - (baseline + (m.ink_height - m.ascent));
        assert!((over - under).abs() < 1e-9, "{over} over, {under} under");
        // And the whole line still fits the row it was given.
        assert!(over > 0.0 && under > 0.0);
    }

}
