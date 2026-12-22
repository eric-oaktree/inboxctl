//! The colors the pane widgets draw with, as the program installs them.
//!
//! A theme can change while the program runs, so the program hands in a
//! function ([`install`]) rather than a set of colors, and every draw asks
//! it again. Before anything is installed, and in a test run, the widgets
//! draw with [`WidgetStyle::FALLBACK`].

use std::sync::OnceLock;

use super::super::draw::Color;

/// Every color the editor, its color picker, the scrollbar and a pane's
/// title bar use.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WidgetStyle {
    pub pane_bg: Color,
    pub header_bg: Color,
    pub header_text: Color,
    /// The ink a title bar's badge is written in.
    pub header_badge: Color,
    pub field_bg: Color,
    pub text: Color,
    pub dim_text: Color,
    pub selected_bg: Color,
    pub selected_text: Color,
    /// Block cursor cell; the glyph under it is drawn in `cursor_text`.
    pub cursor_bg: Color,
    pub cursor_text: Color,
    pub marked_bg: Color,
    pub marked_accent: Color,
    pub splitter: Color,
    pub scrollbar_thumb: Color,
    pub scrollbar_thumb_drag: Color,
    /// A line the program has marked as wrong, underlined.
    pub error: Color,
}

impl WidgetStyle {
    /// A dark style, for a program that installs none.
    pub const FALLBACK: WidgetStyle = WidgetStyle {
        pane_bg: Color { r: 0x28, g: 0x2c, b: 0x34 },
        header_bg: Color { r: 0x21, g: 0x25, b: 0x2b },
        header_text: Color { r: 0xab, g: 0xb2, b: 0xbf },
        header_badge: Color { r: 0x7f, g: 0x84, b: 0x8e },
        field_bg: Color { r: 0x1e, g: 0x22, b: 0x27 },
        text: Color { r: 0xab, g: 0xb2, b: 0xbf },
        dim_text: Color { r: 0x7f, g: 0x84, b: 0x8e },
        selected_bg: Color { r: 0x3e, g: 0x44, b: 0x51 },
        selected_text: Color { r: 0xe6, g: 0xe6, b: 0xe6 },
        cursor_bg: Color { r: 0x52, g: 0x8b, b: 0xff },
        cursor_text: Color { r: 0x28, g: 0x2c, b: 0x34 },
        marked_bg: Color { r: 0x3a, g: 0x3f, b: 0x4b },
        marked_accent: Color { r: 0xe5, g: 0xc0, b: 0x7b },
        splitter: Color { r: 0x18, g: 0x1a, b: 0x1f },
        scrollbar_thumb: Color { r: 0x4b, g: 0x52, b: 0x63 },
        scrollbar_thumb_drag: Color { r: 0x5c, g: 0x63, b: 0x70 },
        error: Color { r: 0xe0, g: 0x6c, b: 0x75 },
    };
}

static INSTALLED: OnceLock<fn() -> WidgetStyle> = OnceLock::new();

/// Hands in the function the widgets read their colors from. A second
/// call is ignored.
#[cfg(not(test))]
pub fn install(style: fn() -> WidgetStyle) {
    let _ = INSTALLED.set(style);
}

#[cfg(test)]
pub fn install(_style: fn() -> WidgetStyle) {}

/// The colors to draw with now.
pub fn style() -> WidgetStyle {
    INSTALLED.get().map_or(WidgetStyle::FALLBACK, |style| style())
}
