//! Widgets that draw themselves into a rect on a [`Canvas`](super::draw::Canvas)
//! and answer key presses. Each takes the colors it draws with as an
//! argument, so the theme stays the program's.

pub mod choice_list;
pub mod color_picker;
pub mod completion;
pub mod editor;
#[cfg(test)]
pub mod fixtures;
pub mod focus;
pub mod fuzzy;
pub mod hex_color;
pub mod modal;
pub mod pane;
pub mod scroll;
pub mod scrollbar;
pub mod style;
pub mod text_input;
pub mod wrap;

use super::font::TextRenderer;

/// Physical-pixel measurements shared by all widgets for one frame.
pub struct UiMetrics {
    /// Physical font size.
    pub font_size: f32,
    pub line_height: f64,
    pub ascent: f64,
    /// The band a line's ink occupies, ascender to descender. A face keeps
    /// its line gap inside `line_height` and below the descender, so a row
    /// that centres the line box leaves its words sitting high by half
    /// that gap. Rows centre on this instead.
    pub ink_height: f64,
    pub scale: f64,
    pub row_height: f64,
    pub header_height: f64,
    /// Horizontal padding inside panes.
    pub pad: f64,
}

impl UiMetrics {
    pub fn new(text: &TextRenderer, font_size_points: f32, scale: f64) -> Self {
        let font_size = font_size_points * scale as f32;
        let metrics = text.metrics(font_size);
        UiMetrics {
            font_size,
            line_height: metrics.line_height,
            ascent: metrics.ascent,
            ink_height: metrics.ascent + metrics.descent,
            scale,
            row_height: (metrics.line_height * 1.35).ceil(),
            header_height: (metrics.line_height * 1.6).ceil(),
            pad: (8.0 * scale).round(),
        }
    }

    /// Where one line of text sits in a band `height` tall whose top edge
    /// is at `top`: the baseline that leaves equal air above the ascender
    /// and below the descender.
    pub fn baseline_in(&self, top: f64, height: f64) -> f64 {
        top + (height - self.ink_height) / 2.0 + self.ascent
    }
}

