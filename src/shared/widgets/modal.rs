//! The parts every panel drawn over the window is made of: where it
//! stands, the edge and ground it is drawn on, the bar its title sits in,
//! the dark laid over the window behind a sheet, and a button.
//!
//! Each takes its colors as a [`ModalStyle`], so the theme stays the
//! program's, and what differs between one panel and the next — how wide
//! it may grow, how thick its edge is — arrives as an argument.

use super::super::draw::{Canvas, Color, Rect};
use super::super::font::TextRenderer;
use super::UiMetrics;

/// How dark the window behind a sheet goes: what says the sheet is in
/// front of it and holds the keyboard.
const SCRIM_ALPHA: u8 = 150;

/// The colors a panel and its buttons draw with.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModalStyle {
    /// The line around the panel.
    pub edge: Color,
    pub pane_bg: Color,
    pub header_bg: Color,
    pub header_text: Color,
    pub button_bg: Color,
    pub button_text: Color,
    /// The button that moves on is filled with this, so the way forward
    /// is the thing the eye goes to.
    pub primary_bg: Color,
    pub primary_text: Color,
    /// The ring around the focused button.
    pub focus_ring: Color,
}

/// How wide a panel may be: a share of the window, held between two
/// logical-pixel bounds and never wider than the window less its padding.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ModalWidth {
    pub share: f64,
    pub min: f64,
    pub max: f64,
}

impl ModalWidth {
    /// The width in a window this wide.
    pub fn of(self, window: Rect, m: &UiMetrics) -> f64 {
        self.fit(window.w * self.share, window, m)
    }

    /// The width for a panel that wants `wanted` pixels for what it
    /// holds, the share set aside.
    pub fn fit(self, wanted: f64, window: Rect, m: &UiMetrics) -> f64 {
        wanted
            .clamp(self.min * m.scale, self.max * m.scale)
            .min((window.w - 2.0 * m.pad).max(0.0))
    }
}

/// A panel `w` by `h`, centered across the window and standing in its
/// upper part: a third of the spare height above it, two below.
pub fn modal_rect(window: Rect, w: f64, h: f64, m: &UiMetrics) -> Rect {
    Rect {
        x: window.x + (window.w - w) / 2.0,
        y: window.y + ((window.h - h) / 3.0).max(m.pad),
        w,
        h,
    }
}

/// Darkens the window behind a sheet.
pub fn draw_scrim(canvas: &mut Canvas, window: Rect) {
    canvas.blend_rect(window, Color::rgb(0, 0, 0), SCRIM_ALPHA);
}

/// The rect `by` pixels larger on every side.
fn grown(rect: Rect, by: f64) -> Rect {
    Rect { x: rect.x - by, y: rect.y - by, w: rect.w + 2.0 * by, h: rect.h + 2.0 * by }
}

/// A filled rect with a line `border` pixels wide around its outside.
pub fn draw_outlined(canvas: &mut Canvas, rect: Rect, border: f64, edge: Color, fill: Color) {
    canvas.fill_rect(grown(rect, border), edge);
    canvas.fill_rect(rect, fill);
}

/// A panel's edge and ground.
pub fn draw_modal_frame(canvas: &mut Canvas, frame: Rect, border: f64, style: &ModalStyle) {
    draw_outlined(canvas, frame, border, style.edge, style.pane_bg);
}

/// The bar across a panel's top with `title` written `inset` pixels in.
/// Returns what is left of the frame under the bar.
pub fn draw_modal_header(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    frame: Rect,
    title: &str,
    inset: f64,
    style: &ModalStyle,
) -> Rect {
    let header = Rect { h: m.header_height, ..frame };
    canvas.fill_rect(header, style.header_bg);
    text.draw_text(
        canvas,
        title,
        frame.x + inset,
        m.baseline_in(header.y, m.header_height),
        m.font_size,
        style.header_text,
        header,
    );
    modal_content(frame, m)
}

/// The part of a panel under its title bar.
pub fn modal_content(frame: Rect, m: &UiMetrics) -> Rect {
    Rect { y: frame.y + m.header_height, h: (frame.h - m.header_height).max(0.0), ..frame }
}

/// One button, its label centered. The primary one is filled; the focused
/// one is ringed.
#[allow(clippy::too_many_arguments)]
pub fn draw_button(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    m: &UiMetrics,
    rect: Rect,
    label: &str,
    focused: bool,
    primary: bool,
    style: &ModalStyle,
) {
    if focused {
        let ring = (2.0 * m.scale).max(1.0);
        canvas.fill_rect(grown(rect, ring), style.focus_ring);
    }
    canvas.fill_rect(rect, if primary { style.primary_bg } else { style.button_bg });
    let ink = if primary { style.primary_text } else { style.button_text };
    let width = text.measure(label, m.font_size);
    text.draw_text(
        canvas,
        label,
        rect.x + (rect.w - width) / 2.0,
        m.baseline_in(rect.y, rect.h),
        m.font_size,
        ink,
        rect,
    );
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::{metrics, pixel_at};
    use super::*;

    const WINDOW: Rect = Rect { x: 0.0, y: 0.0, w: 1000.0, h: 600.0 };
    const WIDTH: ModalWidth = ModalWidth { share: 0.6, min: 280.0, max: 560.0 };

    fn style() -> ModalStyle {
        ModalStyle {
            edge: Color::rgb(1, 0, 0),
            pane_bg: Color::rgb(2, 0, 0),
            header_bg: Color::rgb(3, 0, 0),
            header_text: Color::rgb(4, 0, 0),
            button_bg: Color::rgb(5, 0, 0),
            button_text: Color::rgb(6, 0, 0),
            primary_bg: Color::rgb(7, 0, 0),
            primary_text: Color::rgb(8, 0, 0),
            focus_ring: Color::rgb(9, 0, 0),
        }
    }

    #[test]
    fn a_panel_takes_its_share_of_the_window_between_its_bounds() {
        let m = metrics();
        assert_eq!(WIDTH.of(Rect { w: 600.0, ..WINDOW }, &m), 360.0);
        assert_eq!(WIDTH.of(WINDOW, &m), 560.0);
        assert_eq!(WIDTH.of(Rect { w: 400.0, ..WINDOW }, &m), 280.0);
    }

    #[test]
    fn a_panel_is_never_wider_than_the_window_less_its_padding() {
        let m = metrics();
        assert_eq!(WIDTH.of(Rect { w: 200.0, ..WINDOW }, &m), 200.0 - 2.0 * m.pad);
        assert_eq!(WIDTH.of(Rect { w: 10.0, ..WINDOW }, &m), 0.0);
    }

    #[test]
    fn the_bounds_grow_with_the_display_scale() {
        let m = UiMetrics { scale: 2.0, ..metrics() };
        assert_eq!(WIDTH.of(Rect { w: 4000.0, ..WINDOW }, &m), 1120.0);
    }

    #[test]
    fn a_panel_sized_to_what_it_holds_keeps_the_same_bounds() {
        let m = metrics();
        assert_eq!(WIDTH.fit(100.0, WINDOW, &m), 280.0);
        assert_eq!(WIDTH.fit(400.0, WINDOW, &m), 400.0);
        assert_eq!(WIDTH.fit(900.0, WINDOW, &m), 560.0);
    }

    #[test]
    fn a_panel_stands_centered_with_a_third_of_the_spare_height_above_it() {
        let m = metrics();
        let window = Rect { x: 10.0, y: 20.0, ..WINDOW };
        let frame = modal_rect(window, 400.0, 300.0, &m);
        assert_eq!(frame.x - window.x, window.right() - frame.right());
        assert_eq!(frame.y, window.y + 100.0);
    }

    #[test]
    fn a_panel_as_tall_as_the_window_still_clears_its_top_by_the_padding() {
        let m = metrics();
        assert_eq!(modal_rect(WINDOW, 400.0, 600.0, &m).y, m.pad);
    }

    #[test]
    fn the_edge_runs_around_the_outside_of_the_frame() {
        let mut canvas = Canvas::new(40, 40);
        let frame = Rect { x: 10.0, y: 10.0, w: 20.0, h: 20.0 };
        draw_modal_frame(&mut canvas, frame, 2.0, &style());
        assert_eq!(pixel_at(&canvas, 8, 8), [1, 0, 0]);
        assert_eq!(pixel_at(&canvas, 31, 31), [1, 0, 0]);
        assert_eq!(pixel_at(&canvas, 10, 10), [2, 0, 0]);
        assert_eq!(pixel_at(&canvas, 29, 29), [2, 0, 0]);
        assert_eq!(pixel_at(&canvas, 7, 7), [0, 0, 0]);
    }

    #[test]
    fn the_title_bar_hands_back_the_frame_under_it() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            // No usable system font: nothing to shape, nothing to check.
            return;
        };
        let m = metrics();
        let mut canvas = Canvas::new(200, 100);
        let frame = Rect { x: 0.0, y: 10.0, w: 200.0, h: 80.0 };
        text.begin_capture();
        let content = draw_modal_header(&mut canvas, &mut text, &m, frame, "Rename", 12.0, &style());
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        assert_eq!(content, Rect { y: 10.0 + m.header_height, h: 80.0 - m.header_height, ..frame });
        assert_eq!(pixel_at(&canvas, 199, 10), [3, 0, 0]);
        assert_eq!(drawn.len(), 1);
        assert_eq!(drawn[0].x, 12.0);
    }

    #[test]
    fn the_scrim_darkens_what_is_behind_without_blacking_it_out() {
        let mut canvas = Canvas::new(4, 4);
        canvas.fill(Color::rgb(200, 200, 200));
        draw_scrim(&mut canvas, Rect { x: 0.0, y: 0.0, w: 4.0, h: 4.0 });
        let [red, ..] = pixel_at(&canvas, 1, 1);
        assert!(red > 0 && red < 200, "drew {red}");
    }

    #[test]
    fn a_focused_button_is_ringed_and_a_primary_one_is_filled() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let m = metrics();
        let rect = Rect { x: 10.0, y: 10.0, w: 80.0, h: 24.0 };
        let mut canvas = Canvas::new(100, 50);
        draw_button(&mut canvas, &mut text, &m, rect, "", false, false, &style());
        assert_eq!(pixel_at(&canvas, 9, 9), [0, 0, 0]);
        assert_eq!(pixel_at(&canvas, 10, 10), [5, 0, 0]);
        draw_button(&mut canvas, &mut text, &m, rect, "", true, true, &style());
        assert_eq!(pixel_at(&canvas, 8, 8), [9, 0, 0]);
        assert_eq!(pixel_at(&canvas, 10, 10), [7, 0, 0]);
    }

    #[test]
    fn a_buttons_label_is_centered_in_it() {
        let Ok(mut text) = TextRenderer::load(&[]) else {
            return;
        };
        let m = metrics();
        let rect = Rect { x: 10.0, y: 10.0, w: 80.0, h: 24.0 };
        let mut canvas = Canvas::new(100, 50);
        text.begin_capture();
        draw_button(&mut canvas, &mut text, &m, rect, "OK", false, false, &style());
        let mut drawn = Vec::new();
        text.take_capture(&mut drawn);
        let label = &drawn[0];
        let left = label.x - rect.x;
        let right = rect.right() - (label.x + label.width);
        assert!((left - right).abs() < 1.0, "left {left}, right {right}");
    }
}
