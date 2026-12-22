//! Line-based syntax highlighting for the rule/query language
//! (dev/rule-language.md). A tiny scanner, not the real parser: it never
//! fails, covers every byte of the line, and is line-local (continuation
//! lines highlight as expression context).

use std::ops::Range;

use super::super::draw::Color;
use super::super::theme;
use super::style;

pub(crate) fn field() -> Color {
    theme::rules_colors().field
}

pub(crate) fn string() -> Color {
    theme::rules_colors().string
}

pub(crate) fn regex() -> Color {
    theme::rules_colors().regex
}

pub(crate) fn operator() -> Color {
    theme::rules_colors().operator
}

pub(crate) fn action() -> Color {
    theme::rules_colors().action
}

pub(crate) fn template() -> Color {
    theme::rules_colors().template
}

const ACTIONS: &[&str] = &[
    "file", "move", "archive", "delete", "tag", "mark", "flag", "unflag", "drop", "forward",
    "notify", "sound", "script", "dot", "count", "priority",
];

/// The per-file differences between the rule-language dialects sharing this
/// scanner: which words are actions, whether actions take a `:from`/`:msg`
/// target suffix, and whether `subjectlist` definitions exist.
pub(crate) struct Lang {
    pub(crate) actions: &'static [&'static str],
    pub(crate) action_targets: bool,
    pub(crate) list_keywords: bool,
}

const RULES: Lang = Lang { actions: ACTIONS, action_targets: false, list_keywords: true };

fn is_atom(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '.' | '-' | '@' | '*' | '?' | '\'')
}

/// Colored spans covering `line` completely, in order.
pub fn spans(line: &str) -> Vec<(Range<usize>, Color)> {
    spans_with(line, &RULES)
}

/// The scanner behind [`spans`], shared with the display-rules dialect
/// (`display_rules_syntax`).
pub(crate) fn spans_with(line: &str, lang: &Lang) -> Vec<(Range<usize>, Color)> {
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

    if line.trim_start().starts_with('#') {
        push(&mut out, 0..line.len(), style().dim_text);
        return out;
    }

    let chars: Vec<(usize, char)> = line.char_indices().collect();
    let at = |i: usize| chars.get(i).map(|&(_, c)| c);
    let byte = |i: usize| chars.get(i).map_or(line.len(), |&(b, _)| b);

    let mut i = 0;
    let mut first_word = true;
    let mut after_arrow = false;
    // An action keyword is only expected right after `->` or a comma.
    let mut expect_action = false;
    while i < chars.len() {
        let (start, c) = chars[i];
        // A term starts after whitespace, an opening paren, or at the
        // start of the line.
        let term_start = i == 0 || matches!(at(i - 1), Some(ch) if ch.is_whitespace() || ch == '(');
        match c {
            ch if ch.is_whitespace() => {
                while i < chars.len() && chars[i].1.is_whitespace() {
                    i += 1;
                }
                push(&mut out, start..byte(i), style().text);
                continue;
            }
            '"' => {
                i += 1;
                while i < chars.len() && chars[i].1 != '"' {
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                push(&mut out, start..byte(i), string());
            }
            '$' if at(i + 1) == Some('{') => {
                i += 2;
                while i < chars.len() && chars[i].1 != '}' {
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                push(&mut out, start..byte(i), template());
            }
            '-' if at(i + 1) == Some('>') => {
                i += 2;
                push(&mut out, start..byte(i), operator());
                after_arrow = true;
                expect_action = true;
                continue;
            }
            '/' if term_start => {
                // A regex entry in a list definition; elsewhere `/` only
                // appears inside paths and atoms, never at a term start.
                i += 1;
                while i < chars.len() && chars[i].1 != '/' {
                    if chars[i].1 == '\\' {
                        i += 1;
                    }
                    i += 1;
                }
                i = (i + 1).min(chars.len());
                push(&mut out, start..byte(i), regex());
            }
            '(' | ')' | '=' | '\\' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
            }
            ',' => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                if after_arrow {
                    expect_action = true;
                }
                continue;
            }
            '-' | '+' if term_start => {
                i += 1;
                push(&mut out, start..byte(i), operator());
                continue;
            }
            ch if is_atom(ch) => {
                while i < chars.len() && is_atom(chars[i].1) {
                    i += 1;
                }
                let word = &line[start..byte(i)];
                match at(i) {
                    // `color:from`, `prefix:msg` — an action's target suffix
                    // is part of the action, not a field sigil.
                    Some(':')
                        if lang.action_targets
                            && expect_action
                            && lang.actions.contains(&word) =>
                    {
                        i += 1;
                        while i < chars.len() && is_atom(chars[i].1) {
                            i += 1;
                        }
                        push(&mut out, start..byte(i), action());
                    }
                    // `field:`, `field=`, `size>`, `age<` — sigil included.
                    Some('=') | Some('>') | Some('<') => {
                        i += 1;
                        push(&mut out, start..byte(i), field());
                    }
                    // `field:` before a value or a `/regex/`; `field~` is
                    // the older spelling of the regex sigil.
                    Some(':') | Some('~') => {
                        i += 1;
                        push(&mut out, start..byte(i), field());
                        if at(i) == Some('/') {
                            let regex_start = byte(i);
                            i += 1;
                            while i < chars.len() && chars[i].1 != '/' {
                                if chars[i].1 == '\\' {
                                    i += 1;
                                }
                                i += 1;
                            }
                            i = (i + 1).min(chars.len());
                            push(&mut out, regex_start..byte(i), regex());
                        }
                    }
                    _ => {
                        let color = if !after_arrow && matches!(word, "and" | "or" | "not") {
                            operator()
                        } else if (expect_action && lang.actions.contains(&word))
                            || (lang.list_keywords && first_word && word == "subjectlist")
                        {
                            action()
                        } else {
                            style().text
                        };
                        push(&mut out, start..byte(i), color);
                    }
                }
            }
            _ => {
                i += 1;
                push(&mut out, start..byte(i), style().text);
            }
        }
        first_word = false;
        expect_action = false;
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
            "from:notifications@github.com subject:/^\\[(?<org>[^\\/]+)/ -> file ${org}/CI",
            "(from:facebook.com or from:meta.com) -is:flagged -> file Noise/Meta, mark read",
            "subjectlist CI = \"Run succeeded\", build*, /^x/",
            "size>5M has:attachment -> tag big \\",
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
        assert_eq!(colors_of("  # note"), vec![("  # note", style().dim_text)]);
    }

    #[test]
    fn fields_operators_actions_and_strings() {
        let line = "f:ovh* or subject:\"Run ok\" -> file CI, mark read";
        let colored = colors_of(line);
        assert!(colored.contains(&("f:", field())));
        assert!(colored.contains(&("or", operator())));
        assert!(colored.contains(&("subject:", field())));
        assert!(colored.contains(&("\"Run ok\"", string())));
        assert!(colored.contains(&("->", operator())));
        assert!(colored.contains(&("file", action())));
        assert!(colored.contains(&("mark", action())));
        // Action arguments stay plain (merged with surrounding spaces).
        assert_eq!(color_of(line, "CI"), style().text);
    }

    /// Color of the span covering the first occurrence of `token`.
    fn color_of(line: &str, token: &str) -> Color {
        let start = line.find(token).unwrap();
        let end = start + token.len();
        spans(line)
            .into_iter()
            .find(|(range, _)| range.start <= start && end <= range.end)
            .unwrap()
            .1
    }

    #[test]
    fn regex_and_template_terms() {
        let colored = colors_of("subject:/^\\[CI\\]/ -> file ${org}/Runs");
        assert!(colored.contains(&("subject:", field())));
        assert!(colored.contains(&("/^\\[CI\\]/", regex())));
        assert!(colored.contains(&("${org}", template())));
    }

    #[test]
    fn negation_and_comparisons() {
        let colored = colors_of("-is:flagged size>5M");
        assert!(colored.contains(&("-", operator())));
        assert!(colored.contains(&("is:", field())));
        assert!(colored.contains(&("size>", field())));
    }

    #[test]
    fn list_definition_keyword_and_entries() {
        let colored = colors_of("subjectlist CI = build*, /^x/");
        assert!(colored.contains(&("subjectlist", action())));
        assert!(colored.contains(&("=", operator())));
        assert!(colored.contains(&("/^x/", regex())));
    }

    #[test]
    fn action_words_in_expressions_stay_plain() {
        // `file` here is a bare FTS word, not an action.
        let line = "file from:x -> tag t";
        let colored = colors_of(line);
        assert_eq!(color_of(line, "file"), style().text);
        assert!(colored.contains(&("tag", action())));
    }
}
