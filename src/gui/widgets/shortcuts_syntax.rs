//! Coloring for the Shortcuts window (`? k`), which holds the aligned key
//! list [`crate::gui::help::shortcuts`] spells.
//!
//! A row's keys are its subject and its description is prose about them,
//! so the two columns are drawn in different inks: the same code ink the
//! help browser writes a key span in, against ordinary text. A section's
//! name takes the heading ink, which is what the same list rendered as
//! Markdown gives it.

use std::ops::Range;

use super::super::draw::Color;
use super::super::help::split_row;
use super::style;

/// Colored spans covering `line` completely, in order.
pub fn spans(line: &str) -> Vec<(Range<usize>, Color)> {
    if let Some((keys, _)) = split_row(line) {
        return vec![(0..keys.len(), style().doc_code), (keys.len()..line.len(), style().text)];
    }
    // Anything the row split declines is either the continuation of the
    // row above — it starts with the gap — or a section's name.
    if line.starts_with(' ') || line.trim().is_empty() {
        vec![(0..line.len(), style().text)]
    } else {
        vec![(0..line.len(), style().doc_heading)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::help::shortcuts;

    fn colors_of(line: &str) -> Vec<(&str, Color)> {
        spans(line).into_iter().map(|(range, color)| (&line[range], color)).collect()
    }

    #[test]
    fn spans_cover_every_byte_in_order() {
        for line in shortcuts(&crate::gui::keys::Keymap::default()).lines() {
            let mut at = 0;
            for (range, _) in spans(line) {
                assert_eq!(range.start, at, "{line:?} has a gap or an overlap");
                at = range.end;
            }
            assert_eq!(at, line.len(), "{line:?} is not covered to its end");
        }
    }

    #[test]
    fn a_rows_keys_and_its_description_take_different_inks() {
        let colored = colors_of("j               Next message");
        assert_eq!(colored.len(), 2);
        assert_eq!(colored[0].0, "j");
        assert_ne!(colored[0].1, colored[1].1);
    }

    #[test]
    fn a_section_name_is_one_span_of_its_own_ink() {
        let section = colors_of("Navigation");
        let row = colors_of("j               Next message");
        assert_eq!(section.len(), 1);
        assert_ne!(section[0].1, row[0].1);
        assert_ne!(section[0].1, row[1].1);
    }

    #[test]
    fn a_continued_description_reads_as_description() {
        let continued = colors_of("                either side of");
        let row = colors_of("j               Next message");
        assert_eq!(continued.len(), 1);
        assert_eq!(continued[0].1, row[1].1);
    }
}
