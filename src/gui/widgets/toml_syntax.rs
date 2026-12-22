//! Line-based TOML syntax highlighting for the Settings editor. Like
//! rules_syntax, a tiny scanner rather than a real parser: it never fails,
//! covers every byte of the line, and is line-local (the interior lines of
//! a multi-line string highlight as if they were code).

use std::ops::Range;

use super::super::draw::Color;
use super::super::theme;
use super::style;

fn key() -> Color {
    theme::toml_colors().key
}

fn section() -> Color {
    theme::toml_colors().section
}

fn string() -> Color {
    theme::toml_colors().string
}

fn number() -> Color {
    theme::toml_colors().number
}

fn boolean() -> Color {
    theme::toml_colors().boolean
}

fn operator() -> Color {
    theme::toml_colors().operator
}

/// Bare words, numbers, dates and times scan as one atom; `.` and `:` are
/// included so `3.14`, `07:32:00` and dotted keys stay whole.
fn is_atom(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '-' | '+' | '.' | ':')
}

fn looks_numeric(word: &str) -> bool {
    let rest = word.strip_prefix(['+', '-']).unwrap_or(word);
    rest.starts_with(|c: char| c.is_ascii_digit()) || matches!(rest, "inf" | "nan")
}

/// Colored spans covering `line` completely, in order.
pub fn spans(line: &str) -> Vec<(Range<usize>, Color)> {
    let mut out: Vec<(Range<usize>, Color)> = Vec::new();
    let push = |out: &mut Vec<(Range<usize>, Color)>, range: Range<usize>, color: Color| {
        if range.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut()
            && last.1 == color
            && last.0.end == range.start
        {
            last.0.end = range.end;
            return;
        }
        out.push((range, color));
    };

    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let byte = |i: usize| chars.get(i).map_or(line.len(), |&(b, _)| b);

    let mut i = 0;
    // Keys are expected until the line's `=`; `{` and `,` inside an inline
    // table re-enter key position.
    let mut expect_key = true;
    let mut brace_depth = 0usize;
    // A `[` in key position opens a `[table]` / `[[array]]` header.
    let mut header = line.trim_start().starts_with('[');
    while i < chars.len() {
        let (start, c) = chars[i];
        match c {
            ch if ch.is_whitespace() => {
                while i < chars.len() && chars[i].1.is_whitespace() {
                    i += 1;
                }
                push(&mut out, start..byte(i), style().text);
            }
            '#' => {
                push(&mut out, start..line.len(), style().dim_text);
                break;
            }
            '"' | '\'' => {
                i += 1;
                while i < chars.len() && chars[i].1 != c {
                    if c == '"' && chars[i].1 == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                push(&mut out, start..byte(i), if expect_key { key() } else { string() });
            }
            '[' if header => {
                let mut depth = 0;
                while i < chars.len() {
                    match chars[i].1 {
                        '[' => depth += 1,
                        ']' => {
                            if depth == 1 {
                                i += 1;
                                break;
                            }
                            depth -= 1;
                        }
                        _ => {}
                    }
                    i += 1;
                }
                push(&mut out, start..byte(i), section());
                header = false;
            }
            '=' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                expect_key = false;
            }
            '{' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                brace_depth += 1;
                expect_key = true;
            }
            '}' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                brace_depth = brace_depth.saturating_sub(1);
                expect_key = false;
            }
            ',' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                if brace_depth > 0 {
                    expect_key = true;
                }
            }
            '[' | ']' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
            }
            ch if is_atom(ch) => {
                while i < chars.len() && is_atom(chars[i].1) {
                    i += 1;
                }
                let word = &line[start..byte(i)];
                let color = if expect_key {
                    key()
                } else if matches!(word, "true" | "false") {
                    boolean()
                } else if looks_numeric(word) {
                    number()
                } else {
                    style().text
                };
                push(&mut out, start..byte(i), color);
            }
            _ => {
                i += 1;
                push(&mut out, start..byte(i), style().text);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn colors_of(line: &str) -> Vec<(&str, Color)> {
        spans(line)
            .into_iter()
            .map(|(range, color)| (&line[range], color))
            .collect()
    }

    #[test]
    fn spans_cover_every_byte_in_order() {
        for line in [
            "",
            "# comment",
            "[jmap]",
            "[[accounts]] # per-account",
            "host = \"mail.example.com\" # trailing",
            "port = 443",
            "sync = { interval = 30, verbose = true }",
            "folders = [\"INBOX\", 'Sent']",
            "born = 1979-05-27T07:32:00Z",
            "\"quoted key\" = -1.5e3",
            "ratio = +inf",
        ] {
            let spans = spans(line);
            let mut next = 0;
            for (range, _) in &spans {
                assert_eq!(range.start, next, "gap in {line:?}");
                next = range.end;
            }
            assert_eq!(next, line.len(), "tail not covered in {line:?}");
        }
    }

    #[test]
    fn comment_lines_are_dim() {
        assert_eq!(colors_of("  # note"), vec![("  ", style().text), ("# note", style().dim_text)]);
    }

    #[test]
    fn section_headers() {
        assert_eq!(colors_of("[jmap]"), vec![("[jmap]", section())]);
        let colored = colors_of("  [[accounts]] # arr");
        assert!(colored.contains(&("[[accounts]]", section())));
        assert!(colored.contains(&("# arr", style().dim_text)));
    }

    #[test]
    fn keys_values_and_trailing_comments() {
        let colored = colors_of("host = \"mail.example.com\" # trailing");
        assert!(colored.contains(&("host", key())));
        assert!(colored.contains(&("=", operator())));
        assert!(colored.contains(&("\"mail.example.com\"", string())));
        assert!(colored.contains(&("# trailing", style().dim_text)));
    }

    #[test]
    fn numbers_booleans_and_dates() {
        assert!(colors_of("port = 443").contains(&("443", number())));
        assert!(colors_of("debug = true").contains(&("true", boolean())));
        assert!(colors_of("born = 1979-05-27T07:32:00Z")
            .contains(&("1979-05-27T07:32:00Z", number())));
        assert!(colors_of("x = -1.5e3").contains(&("-1.5e3", number())));
        assert!(colors_of("r = +inf").contains(&("+inf", number())));
        // Bare words in value position stay plain (merged with the space).
        assert!(colors_of("mode = auto").contains(&(" auto", style().text)));
    }

    #[test]
    fn dotted_and_quoted_keys() {
        assert!(colors_of("jmap.host = \"x\"").contains(&("jmap.host", key())));
        assert!(colors_of("\"quoted key\" = 1").contains(&("\"quoted key\"", key())));
    }

    #[test]
    fn inline_tables_reenter_key_position() {
        let colored = colors_of("sync = { interval = 30, verbose = true }");
        assert!(colored.contains(&("sync", key())));
        assert!(colored.contains(&("interval", key())));
        assert!(colored.contains(&("30", number())));
        assert!(colored.contains(&("verbose", key())));
        assert!(colored.contains(&("true", boolean())));
    }

    #[test]
    fn arrays_hold_value_position() {
        let colored = colors_of("folders = [\"INBOX\", 'Sent']");
        assert!(colored.contains(&("\"INBOX\"", string())));
        assert!(colored.contains(&("'Sent'", string())));
    }
}
