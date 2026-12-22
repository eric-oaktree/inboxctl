//! Line-based syntax highlighting for the display-rules file
//! (src/rules/display_rules.rs). The query side is the rule/query language, so
//! the scanner is shared with `rules_syntax`; only the action vocabulary
//! differs, and actions here take a `:from`/`:msg` target suffix.

use std::ops::Range;

use super::super::draw::Color;
use super::rules_syntax::{spans_with, Lang};

const ACTIONS: &[&str] = &[
    "color", "background", "bg", "prefix", "suffix", "rsuffix", "match", "align", "ralign",
    "column", "show", "safe", "code", "action",
];

const DISPLAY_RULES: Lang = Lang { actions: ACTIONS, action_targets: true, list_keywords: false };

/// Colored spans covering `line` completely, in order.
pub fn spans(line: &str) -> Vec<(Range<usize>, Color)> {
    spans_with(line, &DISPLAY_RULES)
}

#[cfg(test)]
mod tests {
    use super::super::rules_syntax::{action, field, operator, regex};
    use super::super::style;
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
            "# Display rules: restyle how messages are shown.",
            "nintendo -> color red, background #ffffff",
            "from:nintendo and tag:store -> suffix:msg \u{1f4b8}",
            "subject:invoice -> match /\\d+[.\\,]\\d\\d/ color green",
            "tag:jira -> align:msg /^/ /\\[[A-Z]+-\\d+\\]/",
            "from:@github.com or addresslist:trusted -> safe",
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
    fn display_actions_and_targets() {
        let colored = colors_of("\u{17b}abka -> prefix:from \u{1f438}, color red");
        assert!(colored.contains(&("prefix:from", action())));
        assert!(colored.contains(&("color", action())));
        // Action values stay plain (merged with surrounding spaces).
        assert!(colored.contains(&(" red", style().text)));
    }

    #[test]
    fn query_side_keeps_rule_language_colors() {
        let colored = colors_of("from:boss@ and is:unread -> safe");
        assert!(colored.contains(&("from:", field())));
        assert!(colored.contains(&("and", operator())));
        assert!(colored.contains(&("is:", field())));
        assert!(colored.contains(&("->", operator())));
        assert!(colored.contains(&("safe", action())));
    }

    #[test]
    fn match_action_colors_its_regex() {
        let colored = colors_of("subject:invoice -> match:msg /\\d+/ color green");
        assert!(colored.contains(&("match:msg", action())));
        assert!(colored.contains(&("/\\d+/", regex())));
    }

    #[test]
    fn align_actions_color_both_of_their_regexes() {
        let colored = colors_of("tag:jira -> ralign:msg /^/ /\\[\\w+\\]/");
        assert!(colored.contains(&("ralign:msg", action())));
        assert!(colored.contains(&("/^/", regex())));
        assert!(colored.contains(&("/\\[\\w+\\]/", regex())));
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
    fn rules_file_words_are_not_actions_here() {
        // `file` and `subjectlist` mean nothing in display rules.
        assert_eq!(color_of("x -> file CI", "file"), style().text);
        assert_eq!(color_of("subjectlist CI = build*", "subjectlist"), style().text);
    }

    #[test]
    fn target_suffix_scans_as_one_token_even_when_invalid() {
        // The scanner never validates; `color:nope` is still one action
        // token, and the parser rejects it on save.
        let colored = colors_of("x -> color:nope red");
        assert!(colored.contains(&("color:nope", action())));
    }
}
