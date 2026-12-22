//! `#rrggbb` tokens in an editor buffer: where they are on a line, and
//! what color to draw them in.
//!
//! Every language the editors highlight writes colors the same way — a
//! rules file's `color #e06c75`, a display rule's `background #ffffff`, a
//! theme's `field = "#61afef"` — so finding them is one scanner sitting
//! after whichever highlighter colored the line, rather than a third case
//! in each of the three.

use std::ops::Range;

use super::super::draw::Color;
use super::style::style;

/// Digits in the `rrggbb` after the `#`.
pub const HEX_DIGITS: usize = 6;

fn is_hex(c: u8) -> bool {
    c.is_ascii_hexdigit()
}

/// The `#rrggbb` tokens on `line`, in order, with the color each names.
///
/// Only the six-digit spelling counts, and only where the token stands on
/// its own: a `#` inside a longer word, or one carrying seven digits, is
/// something else that happens to start the same way.
pub fn tokens(line: &str) -> Vec<(Range<usize>, Color)> {
    let bytes = line.as_bytes();
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(offset) = line[at..].find('#') {
        let start = at + offset;
        at = start + 1;
        let end = start + 1 + HEX_DIGITS;
        if end > bytes.len() || !bytes[start + 1..end].iter().copied().all(is_hex) {
            continue;
        }
        // A seventh digit means the run is not a color, and a word
        // character in front means the `#` belongs to that word.
        if bytes.get(end).is_some_and(|c| is_hex(*c))
            || bytes[..start].last().is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'#')
        {
            continue;
        }
        let channel = |i: usize| u8::from_str_radix(&line[start + 1 + i..start + 3 + i], 16);
        let (Ok(r), Ok(g), Ok(b)) = (channel(0), channel(2), channel(4)) else {
            continue;
        };
        out.push((start..end, Color::rgb(r, g, b)));
        at = end;
    }
    out
}

/// The color the token is drawn in: the one it names, mixed toward the
/// pane's text color until it can be read there.
///
/// A theme is free to be near-black or near-white, and the color a rule
/// names is free to be either — `#000000` written on a dark pane is
/// otherwise a gap in the line rather than a color. Mixing toward the text
/// color rather than to black or white keeps the token recognizably the
/// color it names on both kinds of theme.
fn readable(color: Color) -> Color {
    let (surface, text) = (style().pane_bg, style().text);
    if color.contrast(surface) >= 3.0 {
        return color;
    }
    let mix = |t: f64| {
        let channel = |from: u8, to: u8| {
            (f64::from(from) * (1.0 - t) + f64::from(to) * t).round() as u8
        };
        Color::rgb(
            channel(color.r, text.r),
            channel(color.g, text.g),
            channel(color.b, text.b),
        )
    };
    // Sixty-four steps to the text color: fine enough that the step this
    // stops on is a shade of the named color, not a jump to the text's.
    (0..=64)
        .map(|step| mix(f64::from(step) / 64.0))
        .find(|lifted| lifted.contrast(surface) >= 3.0)
        .unwrap_or(text)
}

/// `spans` with every `#rrggbb` token recolored to the color it names.
///
/// Comment spans are left as the highlighter wrote them: a rules file's
/// `# note` opens with the same character, and a color inside a commented
/// line is text about a color rather than one in force.
pub fn recolor(
    spans: &[(Range<usize>, Color)],
    line: &str,
) -> Vec<(Range<usize>, Color)> {
    let tokens = tokens(line);
    if tokens.is_empty() {
        return spans.to_vec();
    }
    let comment = style().dim_text;
    let mut out = Vec::with_capacity(spans.len() + 2 * tokens.len());
    for (range, color) in spans {
        if *color == comment {
            out.push((range.clone(), *color));
            continue;
        }
        let mut at = range.start;
        for (token, named) in &tokens {
            let start = token.start.max(at);
            let end = token.end.min(range.end);
            if start >= end {
                continue;
            }
            if at < start {
                out.push((at..start, *color));
            }
            out.push((start..end, readable(*named)));
            at = end;
        }
        if at < range.end {
            out.push((at..range.end, *color));
        }
    }
    out
}

/// The token covering byte `at` on `line`, if the byte falls in one.
pub fn token_at(line: &str, at: usize) -> Option<(Range<usize>, Color)> {
    tokens(line).into_iter().find(|(range, _)| range.contains(&at))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ranges(line: &str) -> Vec<&str> {
        tokens(line).into_iter().map(|(range, _)| &line[range]).collect()
    }

    #[test]
    fn six_digit_tokens_are_found_with_their_color() {
        let found = tokens("background #ff8000 and #012ABC");
        assert_eq!(
            found.iter().map(|(_, color)| *color).collect::<Vec<_>>(),
            vec![Color::rgb(0xff, 0x80, 0x00), Color::rgb(0x01, 0x2a, 0xbc)]
        );
        assert_eq!(ranges("background #ff8000 and #012ABC"), vec!["#ff8000", "#012ABC"]);
    }

    #[test]
    fn near_misses_are_not_colors() {
        // Too short, too long, not hex, and a `#` carried by a word.
        assert!(ranges("#ff80").is_empty());
        assert!(ranges("#ff80001").is_empty());
        assert!(ranges("#ggffee").is_empty());
        assert!(ranges("issue1#ff8000").is_empty());
        assert!(ranges("##ff8000").is_empty());
    }

    #[test]
    fn a_quoted_color_is_still_a_color() {
        assert_eq!(ranges("field = \"#61afef\""), vec!["#61afef"]);
    }

    #[test]
    fn recoloring_splits_the_span_and_covers_every_byte() {
        let line = "x -> color #ff8000 y";
        let spans = vec![(0..line.len(), style().text)];
        let out = recolor(&spans, line);
        let mut next = 0;
        for (range, _) in &out {
            assert_eq!(range.start, next);
            next = range.end;
        }
        assert_eq!(next, line.len());
        let colored = out.iter().find(|(range, _)| &line[range.clone()] == "#ff8000");
        assert!(colored.is_some(), "the token got a span of its own");
    }

    #[test]
    fn comments_keep_the_highlighters_color() {
        let line = "# see #ff8000";
        let spans = vec![(0..line.len(), style().dim_text)];
        assert_eq!(recolor(&spans, line), spans);
    }

    #[test]
    fn a_click_lands_on_the_token_under_it() {
        let line = "color #ff8000 x";
        assert_eq!(token_at(line, 6).map(|(range, _)| range), Some(6..13));
        assert_eq!(token_at(line, 12).map(|(range, _)| range), Some(6..13));
        assert_eq!(token_at(line, 13), None);
        assert_eq!(token_at(line, 2), None);
    }
}
