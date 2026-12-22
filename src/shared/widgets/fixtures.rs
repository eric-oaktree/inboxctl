//! What the widget tests stand on: one frame's metrics, a key press, a
//! face that measures without shaping, and a way to read a drawn pixel back.

use winit::keyboard::Key;

use super::super::draw::Canvas;
use super::super::keys::KeyPress;
use super::pane::Measure;
use super::UiMetrics;

/// A frame at scale 1 in a 13-point face.
pub fn metrics() -> UiMetrics {
    UiMetrics {
        font_size: 13.0,
        line_height: 16.0,
        ascent: 12.0,
        // The fixture's face has no line gap, so its ink fills the line box.
        ink_height: 16.0,
        scale: 1.0,
        row_height: 22.0,
        header_height: 26.0,
        pad: 8.0,
    }
}

/// The same frame in a tighter 12-point face, for the panes whose tests
/// count rows of twenty pixels.
pub fn compact_metrics() -> UiMetrics {
    UiMetrics {
        font_size: 12.0,
        line_height: 12.0,
        ascent: 9.0,
        ink_height: 12.0,
        scale: 1.0,
        row_height: 20.0,
        header_height: 24.0,
        pad: 8.0,
    }
}

/// A key with no modifier held.
pub fn press<'a>(key: &'a Key, text: Option<&'a str>) -> KeyPress<'a> {
    KeyPress { key, key_unmodified: None, text, cmd: false, shift: false, ctrl: false, alt: false }
}

/// A key that types nothing, with no modifier held.
pub fn press_key(key: &Key) -> KeyPress<'_> {
    press(key, None)
}

/// A key that types nothing, with Control held or not.
pub fn press_with_ctrl(key: &Key, ctrl: bool) -> KeyPress<'_> {
    KeyPress { ctrl, ..press(key, None) }
}

/// The red, green and blue drawn at a pixel.
pub fn pixel_at(canvas: &Canvas, x: usize, y: usize) -> [u8; 3] {
    let start = (y * canvas.width + x) * 4;
    [canvas.pixels[start], canvas.pixels[start + 1], canvas.pixels[start + 2]]
}

/// A face whose every character is [`Mono::CELL`] pixels wide, so a test
/// can count cells instead of shaping text.
pub struct Mono;

impl Mono {
    pub const CELL: f64 = 8.0;
}

impl Measure for Mono {
    fn measure_str(&self, text: &str, _size: f32) -> f64 {
        text.chars().count() as f64 * Self::CELL
    }
}
