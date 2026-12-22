//! The system clipboard, as NSPasteboard.

pub fn read_text() -> Option<String> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};

    let pasteboard = NSPasteboard::generalPasteboard();
    let string = pasteboard.stringForType(unsafe { NSPasteboardTypeString })?;
    Some(string.to_string())
}

pub fn write_text(text: &str) {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypeString};
    use objc2_foundation::NSString;

    let pasteboard = NSPasteboard::generalPasteboard();
    pasteboard.clearContents();
    pasteboard.setString_forType(&NSString::from_str(text), unsafe { NSPasteboardTypeString });
}

/// The picture on the clipboard, as the extension its bytes should be
/// named with and the bytes themselves. PNG is taken as it stands; a
/// screenshot or a copy out of Preview arrives as TIFF, which travels as
/// well but is larger, so PNG is looked for first.
#[cfg_attr(test, allow(dead_code))]
pub fn read_image() -> Option<(String, Vec<u8>)> {
    use objc2_app_kit::{NSPasteboard, NSPasteboardTypePNG, NSPasteboardTypeTIFF};

    let pasteboard = NSPasteboard::generalPasteboard();
    for (extension, kind) in [
        ("png", unsafe { NSPasteboardTypePNG }),
        ("tiff", unsafe { NSPasteboardTypeTIFF }),
    ] {
        if let Some(data) = pasteboard.dataForType(kind) {
            return Some((extension.to_string(), data.to_vec()));
        }
    }
    None
}
