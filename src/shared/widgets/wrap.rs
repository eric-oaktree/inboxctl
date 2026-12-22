//! Greedy wrapping of one line to a pixel width, shared by every pane
//! that wraps: the row breaks at the last place its [`BreakRule`] allows
//! that still fits, and mid-word when one word is wider than the pane on
//! its own, so nothing escapes the clip.
//!
//! Rows are handed out as byte ranges of the line. What a pane does with
//! one — keep it, offset it into a longer text, trim the whitespace the
//! break landed on — is the pane's.

use std::ops::Range;

use super::pane::CharWidths;

/// Where a row may be broken.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BreakRule {
    /// After a space, and nothing else: text being edited, where a tab or
    /// a no-break space is a character the writer put there.
    Spaces,
    /// After any whitespace.
    Whitespace,
    /// After any whitespace, and before a `?` or an `&`: an address too
    /// long for the pane comes apart between its parts instead of
    /// wherever the edge falls.
    UrlParts,
}

impl BreakRule {
    fn after(self, c: char) -> bool {
        match self {
            BreakRule::Spaces => c == ' ',
            BreakRule::Whitespace | BreakRule::UrlParts => c.is_whitespace(),
        }
    }

    fn before(self, c: char) -> bool {
        self == BreakRule::UrlParts && matches!(c, '?' | '&')
    }
}

/// Calls `row` with the byte range of each visual row of `line` wrapped
/// to `width`, in order. An empty line is one empty row.
pub fn wrap_each(
    line: &str,
    width: f64,
    widths: &mut CharWidths,
    breaks: BreakRule,
    mut row: impl FnMut(Range<usize>),
) {
    let mut row_start = 0;
    let mut row_width = 0.0;
    // Where the row would break, and how wide it was there, so the break
    // keeps the word that follows.
    let mut break_byte = None;
    let mut width_at_break = 0.0;
    for (byte, c) in line.char_indices() {
        let advance = widths.advance(c);
        if breaks.before(c) {
            break_byte = Some(byte);
            width_at_break = row_width;
        }
        if row_width + advance > width && byte > row_start {
            let (end, carried) = match break_byte {
                Some(at) if at > row_start => (at, row_width - width_at_break),
                _ => (byte, 0.0),
            };
            row(row_start..end);
            row_start = end;
            row_width = carried;
            break_byte = None;
        }
        row_width += advance;
        if breaks.after(c) {
            break_byte = Some(byte + c.len_utf8());
            width_at_break = row_width;
        }
    }
    row(row_start..line.len());
}

/// The rows of [`wrap_each`], collected.
pub fn wrap_ranges(
    line: &str,
    width: f64,
    widths: &mut CharWidths,
    breaks: BreakRule,
) -> Vec<Range<usize>> {
    let mut rows = Vec::new();
    wrap_each(line, width, widths, breaks, |range| rows.push(range));
    rows
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::Mono;
    use super::*;

    /// Rows of `line` at `cells` monospace cells to the row.
    fn rows(line: &str, cells: usize, breaks: BreakRule) -> Vec<&str> {
        let mut widths = CharWidths::new(&Mono, 12.0);
        wrap_ranges(line, cells as f64 * Mono::CELL, &mut widths, breaks)
            .into_iter()
            .map(|range| &line[range])
            .collect()
    }

    #[test]
    fn long_lines_wrap_at_word_boundaries() {
        let line = "aaaa ".repeat(10);
        let wrapped = rows(line.trim_end(), 35, BreakRule::Spaces);
        // Breaks after the last space that fits (7 groups of 5 = 35 cells).
        assert_eq!(wrapped, ["aaaa ".repeat(7).as_str(), "aaaa aaaa aaaa"]);
    }

    #[test]
    fn unbreakable_words_wrap_mid_word() {
        let line = "x".repeat(40);
        let wrapped = rows(&line, 35, BreakRule::Spaces);
        assert_eq!(wrapped, ["x".repeat(35).as_str(), "xxxxx"]);
    }

    #[test]
    fn every_byte_of_the_line_is_in_exactly_one_row() {
        let line = "one two\tthree?four&five  six é世界 seven";
        for breaks in [BreakRule::Spaces, BreakRule::Whitespace, BreakRule::UrlParts] {
            for cells in 1..12 {
                assert_eq!(rows(line, cells, breaks).concat(), line, "{breaks:?} at {cells}");
            }
        }
    }

    #[test]
    fn an_empty_line_is_one_empty_row() {
        assert_eq!(rows("", 10, BreakRule::Whitespace), [""]);
    }

    #[test]
    fn a_tab_breaks_a_row_only_where_any_whitespace_may() {
        assert_eq!(rows("aaa\tbbb", 5, BreakRule::Whitespace), ["aaa\t", "bbb"]);
        assert_eq!(rows("aaa\tbbb", 5, BreakRule::Spaces), ["aaa\tb", "bb"]);
    }

    #[test]
    fn an_address_comes_apart_before_its_query_and_each_parameter() {
        let wrapped = rows("a.example/path?q=1&lang=en", 15, BreakRule::UrlParts);
        assert_eq!(wrapped, ["a.example/path", "?q=1&lang=en"]);
        let wrapped = rows("a.example/path?q=1&lang=en", 8, BreakRule::UrlParts);
        assert_eq!(wrapped, ["a.exampl", "e/path", "?q=1", "&lang=en"]);
    }

    #[test]
    fn a_mark_that_does_not_fit_goes_to_the_next_row_with_what_follows_it() {
        // The break before `?` wins over the space earlier in the row,
        // so the row keeps everything that fit.
        let wrapped = rows("foo abc?x", 7, BreakRule::UrlParts);
        assert_eq!(wrapped, ["foo abc", "?x"]);
    }

    #[test]
    fn elsewhere_a_question_mark_is_a_character_like_any_other() {
        assert_eq!(rows("foo abc?x", 7, BreakRule::Whitespace), ["foo ", "abc?x"]);
    }
}
