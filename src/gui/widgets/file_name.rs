//! A file name cut to fit a width: the start of its base name, then an
//! ellipsis, then the extension whole — `quarterly-report-final.pdf` reads
//! as `quarterly-re....pdf`, so what kind of file it is survives the cut.

use std::borrow::Cow;

use super::editor::Measure;

const ELLIPSIS: &str = "...";

/// `name` as it fits in `width` at `size`. A name that fits comes back as
/// it is. When not even the ellipsis and the extension fit, those two are
/// what is left: the extension is never cut.
pub fn elide_file_name<'a>(name: &'a str, width: f64, size: f32, measure: &dyn Measure) -> Cow<'a, str> {
    if measure.measure_str(name, size) <= width {
        return Cow::Borrowed(name);
    }
    // A leading dot starts a hidden file's name, not an extension.
    let (stem, extension) = match name.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < name.len() => name.split_at(dot),
        _ => (name, ""),
    };
    let shortened = |kept: usize| format!("{}{ELLIPSIS}{extension}", &stem[..kept]);
    let bounds: Vec<usize> =
        stem.char_indices().map(|(at, _)| at).chain(std::iter::once(stem.len())).collect();
    // The most characters of the stem that still fit: the widths grow with
    // every character kept, so a binary search finds the last that does.
    let (mut low, mut high) = (0, bounds.len() - 1);
    while low < high {
        let mid = (low + high).div_ceil(2);
        if measure.measure_str(&shortened(bounds[mid]), size) <= width {
            low = mid;
        } else {
            high = mid - 1;
        }
    }
    Cow::Owned(shortened(bounds[low]))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every character one unit wide.
    struct Monospace;

    impl Measure for Monospace {
        fn measure_str(&self, text: &str, _size: f32) -> f64 {
            text.chars().count() as f64
        }
    }

    fn elide(name: &str, width: f64) -> String {
        elide_file_name(name, width, 12.0, &Monospace).into_owned()
    }

    #[test]
    fn a_name_that_fits_is_left_alone() {
        assert_eq!(elide("notes.md", 8.0), "notes.md");
    }

    #[test]
    fn a_long_name_keeps_its_extension_whole() {
        let shown = elide("quarterly-report-final.pdf", 12.0);
        assert!(shown.ends_with("....pdf"), "{shown}");
        assert!(shown.chars().count() <= 12, "{shown}");
        assert!("quarterly-report-final".starts_with(shown.trim_end_matches("....pdf")));
    }

    #[test]
    fn the_cut_uses_all_the_width_it_is_given() {
        assert_eq!(elide("abcdefghij.txt", 10.0).chars().count(), 10);
    }

    #[test]
    fn with_no_room_for_the_stem_the_extension_still_shows() {
        assert_eq!(elide("abcdefghij.jpeg", 3.0), "....jpeg");
    }

    #[test]
    fn a_name_without_an_extension_is_cut_at_its_end() {
        assert_eq!(elide("abcdefghij", 6.0), "abc...");
        assert_eq!(elide(".bash_history", 6.0), ".ba...");
    }

    #[test]
    fn the_cut_never_splits_a_character() {
        let shown = elide("żółćżółćżółć.png", 10.0);
        assert!(shown.ends_with("....png"), "{shown}");
    }
}
