//! A short note in a round-ended box, laid over a corner of the window:
//! something standing that belongs to no pane.

use super::{style, Canvas, Measure, Rect, TextRenderer, UiMetrics};

/// The pill's width in a title bar, the clear pad to the count included:
/// what the message list is asked to keep free beside its count.
pub fn reserve(label: &str, m: &UiMetrics, measure: &dyn Measure) -> f64 {
    measure.measure_str(label, m.font_size) + 3.0 * m.pad
}

/// Where the pill goes in the message list's title bar: to the left of
/// the count and its marker, which are `badge_width` wide against the
/// bar's right pad.
pub fn pill_rect(list: Rect, badge_width: f64, label: &str, m: &UiMetrics, measure: &dyn Measure) -> Rect {
    let w = (measure.measure_str(label, m.font_size) + 2.0 * m.pad).min(list.w);
    let h = (m.line_height * 1.2).round().min(m.header_height);
    let right = list.right() - m.pad - badge_width - m.pad;
    Rect { x: (right - w).max(list.x), y: list.y + ((m.header_height - h) / 2.0).round(), w, h }
}

/// How far a row of the pill stands in from either end, `dy` below its
/// top: the ends are half circles of the pill's own height.
fn end_inset(dy: f64, h: f64) -> f64 {
    let r = h / 2.0;
    let from_center = r - (dy + 0.5);
    r - (r * r - from_center * from_center).max(0.0).sqrt()
}

pub fn draw(canvas: &mut Canvas, text: &mut TextRenderer, m: &UiMetrics, rect: Rect, label: &str) {
    let color = style().selected_bg;
    for row in 0..rect.h as usize {
        let inset = end_inset(row as f64, rect.h);
        let solid = inset.ceil();
        let y = rect.y + row as f64;
        canvas.fill_rect(Rect { x: rect.x + solid, y, w: (rect.w - 2.0 * solid).max(0.0), h: 1.0 }, color);
        // The pixel the curve crosses is covered by the part of it inside.
        let alpha = ((solid - inset) * 255.0) as u8;
        for x in [rect.x + solid - 1.0, rect.right() - solid] {
            canvas.blend_rect(Rect { x, y, w: 1.0, h: 1.0 }, color, alpha);
        }
    }
    let width = text.measure(label, m.font_size);
    let x = rect.x + ((rect.w - width) / 2.0).max(0.0);
    text.draw_text(canvas, label, x, m.baseline_in(rect.y, rect.h), m.font_size, style().selected_text, rect);
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::metrics;
    use super::*;

    struct Mono;
    impl Measure for Mono {
        fn measure_str(&self, text: &str, _size: f32) -> f64 {
            text.chars().count() as f64 * 8.0
        }
    }

    #[test]
    fn the_pill_sits_in_the_title_bar_clear_of_the_count() {
        let m = metrics();
        let list = Rect { x: 204.0, y: 10.0, w: 596.0, h: 300.0 };
        let badge_width = 60.0;
        let pill = pill_rect(list, badge_width, "stashed", &m, &Mono);
        assert!(pill.y >= list.y && pill.bottom() <= list.y + m.header_height);
        let count_starts = list.right() - m.pad - badge_width;
        assert!(pill.right() < count_starts);
        // A wider count pushes it further left.
        assert!(pill_rect(list, 90.0, "stashed", &m, &Mono).x < pill.x);
    }

    #[test]
    fn the_room_asked_of_the_bar_holds_the_pill() {
        let m = metrics();
        let list = Rect { x: 0.0, y: 0.0, w: 600.0, h: 300.0 };
        let pill = pill_rect(list, 60.0, "stashed", &m, &Mono);
        let count_starts = list.right() - m.pad - 60.0;
        assert!(count_starts - reserve("stashed", &m, &Mono) <= pill.x);
    }

    #[test]
    fn the_ends_are_round() {
        let h = 20.0;
        assert!(end_inset(0.0, h) > end_inset(5.0, h));
        assert!(end_inset(9.0, h) < 1.0, "the middle rows run the full width");
        assert_eq!(end_inset(3.0, h), end_inset(16.0, h));
    }
}
