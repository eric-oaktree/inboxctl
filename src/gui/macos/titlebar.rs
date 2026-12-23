//! Blends the title bar into the window background: the title bar is
//! transparent and the NSWindow background is painted with the theme color,
//! while the title text and traffic-light buttons stay in place and the
//! content view keeps its normal (non-fullsize) frame below them.

use winit::window::{Window, WindowAttributes};

use crate::gui::widgets::style;

pub fn attributes(attributes: WindowAttributes) -> WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS;
    attributes.with_titlebar_transparent(true)
}

pub fn tint(window: &Window) {
    use objc2_app_kit::{
        NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSAppearanceNameDarkAqua,
        NSColor, NSView,
    };
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    let Ok(handle) = window.window_handle() else {
        return;
    };
    let RawWindowHandle::AppKit(handle) = handle.as_raw() else {
        return;
    };
    let ns_view = unsafe { &*handle.ns_view.as_ptr().cast::<NSView>() };
    let Some(ns_window) = ns_view.window() else {
        return;
    };
    let bg = style().window_bg;
    // Below 0.179 relative luminance, white has more contrast than black.
    let name = if bg.luminance() < 0.179 {
        unsafe { NSAppearanceNameDarkAqua }
    } else {
        unsafe { NSAppearanceNameAqua }
    };
    if let Some(appearance) = NSAppearance::appearanceNamed(name) {
        ns_window.setAppearance(Some(&appearance));
    }
    let color = NSColor::colorWithSRGBRed_green_blue_alpha(
        f64::from(bg.r) / 255.0,
        f64::from(bg.g) / 255.0,
        f64::from(bg.b) / 255.0,
        1.0,
    );
    ns_window.setBackgroundColor(Some(&color));
}
