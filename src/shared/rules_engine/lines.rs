//! The lines of a line-per-entry file: the rules file, the display-rules
//! file, an address list. Blank lines and lines starting with `#` are
//! nobody's entry, and every entry keeps the number of the line it was
//! written on so an error can name it.

use std::borrow::Cow;

/// One entry of a file, as written: leading and trailing spaces are the
/// reader's to trim.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogicalLine<'a> {
    /// The 1-based line the entry starts on.
    pub number: usize,
    /// The entry. With continuation, the physical lines it was written
    /// over, each `\` replaced by a space.
    pub text: Cow<'a, str>,
}

/// The entries of `text`, and the line a `\` at the end of the file left
/// hanging, if one did. With `continuation` a line ending in `\` carries
/// on into the next; a joined entry is judged blank or comment as a whole,
/// so a `#` line that ends in `\` takes the next line into the comment.
pub fn logical_lines(text: &str, continuation: bool) -> (Vec<LogicalLine<'_>>, Option<usize>) {
    let mut lines = Vec::new();
    let mut pending = String::new();
    let mut start = 0;
    for (index, raw) in text.lines().enumerate() {
        if pending.is_empty() {
            start = index + 1;
        }
        let text = match raw.strip_suffix('\\') {
            Some(stripped) if continuation => {
                pending.push_str(stripped);
                pending.push(' ');
                continue;
            }
            _ if pending.is_empty() => Cow::Borrowed(raw),
            _ => {
                pending.push_str(raw);
                Cow::Owned(std::mem::take(&mut pending))
            }
        };
        let trimmed = text.trim();
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            lines.push(LogicalLine { number: start, text });
        }
    }
    let dangling = (!pending.trim().is_empty()).then_some(start);
    (lines, dangling)
}

#[cfg(test)]
mod tests {
    use super::logical_lines;

    fn entries(text: &str, continuation: bool) -> Vec<(usize, String)> {
        let (lines, _) = logical_lines(text, continuation);
        lines.into_iter().map(|line| (line.number, line.text.into_owned())).collect()
    }

    #[test]
    fn blank_lines_and_comments_are_skipped_and_the_rest_keep_their_numbers() {
        let text = "# heading\n\n  first\n   \n  # indented note\nsecond  \n";
        assert_eq!(entries(text, false), [(3, "  first".to_string()), (6, "second  ".to_string())]);
    }

    #[test]
    fn a_continued_entry_is_numbered_where_it_starts() {
        let text = "a \\\n  b \\\nc\nd\n";
        assert_eq!(entries(text, true), [(1, "a    b  c".to_string()), (4, "d".to_string())]);
    }

    #[test]
    fn without_continuation_a_trailing_backslash_is_part_of_the_entry() {
        let (lines, dangling) = logical_lines("a \\\nb\n", false);
        let texts: Vec<_> = lines.iter().map(|line| (line.number, line.text.as_ref())).collect();
        assert_eq!(texts, [(1, "a \\"), (2, "b")]);
        assert_eq!(dangling, None);
    }

    #[test]
    fn a_comment_that_continues_takes_the_next_line_with_it() {
        assert_eq!(entries("# note \\\nrule\nkept\n", true), [(3, "kept".to_string())]);
    }

    #[test]
    fn a_file_ending_mid_entry_names_the_line_left_hanging() {
        let (lines, dangling) = logical_lines("whole\nhalf \\\n", true);
        assert_eq!(lines.len(), 1);
        assert_eq!(dangling, Some(2));
        // A lone `\` continues nothing, so nothing is left hanging.
        assert_eq!(logical_lines("whole\n\\\n", true).1, None);
    }
}
