//! Scroll-offset arithmetic shared by every scrolling view: clamping an
//! offset to its content, finding the row under a point, and bringing a
//! row into view. The offset stays a plain number owned by the widget —
//! the program saves and restores it — and the [`Scrollbar`] is handed it
//! to move.
//!
//! [`Scrollbar`]: super::scrollbar::Scrollbar

/// Clamps a scroll offset so content neither over- nor under-scrolls.
pub fn clamp_scroll(scroll: f64, content_height: f64, view_height: f64) -> f64 {
    scroll.clamp(0.0, (content_height - view_height).max(0.0))
}

/// The row index at `y` within a scrolled row list, if it names a real row.
pub fn row_at(y: f64, content_top: f64, scroll: f64, row_height: f64, rows: usize) -> Option<usize> {
    let index = ((y - content_top + scroll) / row_height).floor();
    (index >= 0.0 && (index as usize) < rows).then_some(index as usize)
}

/// The offset that shows row `index` whole in a view `view_height` tall,
/// moving no further than it must: a row above the view comes to its top
/// edge, one below to its bottom edge, and one already in sight leaves
/// the offset alone.
pub fn reveal_row(scroll: f64, index: usize, row_height: f64, view_height: f64) -> f64 {
    let top = index as f64 * row_height;
    if top < scroll {
        top
    } else if top + row_height > scroll + view_height {
        top + row_height - view_height
    } else {
        scroll
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_offset_stays_within_the_content() {
        assert_eq!(clamp_scroll(-5.0, 300.0, 100.0), 0.0);
        assert_eq!(clamp_scroll(250.0, 300.0, 100.0), 200.0);
        // Content shorter than the view has nowhere to scroll to.
        assert_eq!(clamp_scroll(40.0, 80.0, 100.0), 0.0);
    }

    #[test]
    fn a_point_names_the_row_under_it_and_nothing_past_the_last() {
        assert_eq!(row_at(35.0, 10.0, 0.0, 20.0, 5), Some(1));
        assert_eq!(row_at(35.0, 10.0, 40.0, 20.0, 5), Some(3));
        assert_eq!(row_at(5.0, 10.0, 0.0, 20.0, 5), None);
        assert_eq!(row_at(115.0, 10.0, 0.0, 20.0, 5), None);
    }

    #[test]
    fn a_row_out_of_sight_comes_to_the_nearer_edge() {
        // Above the view: its top meets the view's top.
        assert_eq!(reveal_row(100.0, 2, 20.0, 60.0), 40.0);
        // Below: its bottom meets the view's bottom.
        assert_eq!(reveal_row(0.0, 5, 20.0, 60.0), 60.0);
    }

    #[test]
    fn a_row_in_sight_leaves_the_offset_alone() {
        assert_eq!(reveal_row(30.0, 2, 20.0, 60.0), 30.0);
    }
}
