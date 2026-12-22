//! Everything the window needs that winit does not give it: the parts of
//! the app that talk to AppKit, and the winit settings only macOS has.
//!
//! `super::platform` is this module on a macOS build and `super::portable`
//! everywhere else, so the rest of `gui` names neither. A Windows or Linux
//! port is a third module answering to the same names.

pub mod clipboard;
pub mod codes;
pub mod icon;
pub mod keys;
pub mod links;
pub mod menu;
pub mod open_panel;
pub mod save_panel;
pub mod titlebar;
pub mod webview;

use crate::settings::config::AltGr;
use winit::event_loop::EventLoopBuilder;
use winit::window::{Window, WindowAttributes};

/// The modifier a chord is named by here, which is what the windows
/// write when they name one.
pub const ACCEL: &str = "Cmd";

pub fn monospace_families() -> &'static [fontdb::Family<'static>] {
    &[
        fontdb::Family::Name("Menlo"),
        fontdb::Family::Name("Monaco"),
        fontdb::Family::Monospace,
    ]
}

/// Opens a URL in whatever the system routes it to — the browser for
/// http(s), same as a link clicked in the HTML view.
pub fn open_external(url: &str) {
    use objc2_app_kit::NSWorkspace;
    use objc2_foundation::{NSString, NSURL};

    if let Some(url) = NSURL::URLWithString(&NSString::from_str(url)) {
        NSWorkspace::sharedWorkspace().openURL(&url);
    }
}

/// A newly launched GUI must become the active macOS application, including
/// switching to the Space containing its window when started elsewhere.
///
/// A recording run asks for the opposite. It drives the window over the
/// control socket rather than the keyboard, so it needs no focus, and
/// taking it would pull the desktop away from whoever started the take.
/// The accessory policy shows the window and leaves the active application
/// where it was, and keeps the run out of the Dock and the app switcher.
pub fn activate_on_launch<T>(builder: &mut EventLoopBuilder<T>, activate: bool) {
    use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
    builder.with_activate_ignoring_other_apps(activate);
    if !activate {
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false);
    }
}

/// What every window of this app asks for beyond its size and title: a
/// title bar blended into the background, and the Option key the layout
/// keeps for composing.
pub fn window_attributes(attributes: WindowAttributes, altgr: AltGr) -> WindowAttributes {
    use winit::platform::macos::WindowAttributesExtMacOS;
    titlebar::attributes(attributes).with_option_as_alt(keys::option_as_alt(altgr))
}

/// Moves an open window to a changed AltGr setting.
pub fn set_option_as_alt(window: &Window, altgr: AltGr) {
    use winit::platform::macos::WindowExtMacOS;
    window.set_option_as_alt(keys::option_as_alt(altgr));
}

/// The macOS release, as `SystemVersion.plist` spells it: `15.6`,
/// `26.0`. `None` when the file cannot be read or has no version in it.
pub fn os_version() -> Option<String> {
    let plist = std::fs::read_to_string("/System/Library/CoreServices/SystemVersion.plist").ok()?;
    let after_key = plist.split("<key>ProductVersion</key>").nth(1)?;
    let value = after_key.split("<string>").nth(1)?.split("</string>").next()?.trim();
    (!value.is_empty()).then(|| value.to_string())
}
