//! The arithmetic of a short list of rows in a popup, one of them
//! selected: stepping the selection, sliding the window of rows shown to
//! keep it in view, and finding the row under a click. Which keys walk
//! the list is each popup's own, and so is what a row holds.

/// The selection after moving `step` rows, held inside the list. A list
/// with no rows keeps its selection where it was.
pub fn stepped(selected: usize, step: i64, rows: usize) -> usize {
    if rows == 0 {
        return selected;
    }
    (selected as i64 + step).clamp(0, rows as i64 - 1) as usize
}

/// The first row shown when `visible` rows fit, keeping the selection in
/// view: the window slides only once the selection passes its last row.
pub fn first_visible(selected: usize, visible: usize) -> usize {
    (selected + 1).saturating_sub(visible)
}

/// The row under `y` in rows stacked down from `top`, the first of them
/// being row `first`. The caller has placed `y` at or below `top`; the row
/// may be past the list's end, which is the caller's to check.
pub fn row_under(y: f64, top: f64, row_height: f64, first: usize) -> usize {
    ((y - top) / row_height).floor() as usize + first
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_step_stops_at_either_end_of_the_list() {
        assert_eq!(stepped(1, 1, 3), 2);
        assert_eq!(stepped(2, 1, 3), 2);
        assert_eq!(stepped(0, -1, 3), 0);
        assert_eq!(stepped(1, 10, 3), 2);
        assert_eq!(stepped(1, -10, 3), 0);
    }

    #[test]
    fn an_empty_list_has_nowhere_to_step() {
        assert_eq!(stepped(0, 1, 0), 0);
        assert_eq!(stepped(0, -1, 0), 0);
    }

    #[test]
    fn the_window_slides_only_once_the_selection_passes_its_last_row() {
        assert_eq!(first_visible(0, 8), 0);
        assert_eq!(first_visible(7, 8), 0);
        assert_eq!(first_visible(8, 8), 1);
        assert_eq!(first_visible(20, 8), 13);
    }

    #[test]
    fn the_selection_is_always_among_the_rows_shown() {
        for visible in 1..6 {
            for selected in 0..20 {
                let first = first_visible(selected, visible);
                assert!((first..first + visible).contains(&selected));
            }
        }
    }

    #[test]
    fn a_click_names_the_row_it_fell_in_counting_from_the_first_shown() {
        assert_eq!(row_under(100.0, 100.0, 22.0, 0), 0);
        assert_eq!(row_under(121.9, 100.0, 22.0, 0), 0);
        assert_eq!(row_under(122.0, 100.0, 22.0, 0), 1);
        assert_eq!(row_under(122.0, 100.0, 22.0, 5), 6);
    }
}
