//! The system save panel a saved attachment's path comes from.
//!
//! The panel is application-modal — it runs the AppKit event loop until it
//! is dismissed, which is what a file dialog is — so nothing else in the
//! window draws while it is up.

use std::path::PathBuf;

/// The path to write a saved file to, `None` when the reader cancelled.
/// `suggested` is the name the panel opens with.
pub fn destination(suggested: &str) -> Option<PathBuf> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSSavePanel};
    use objc2_foundation::{NSString, NSURL};

    // The panel is AppKit's, and AppKit's windows are the main thread's.
    let mtm = MainThreadMarker::new()?;
    let panel = NSSavePanel::savePanel(mtm);
    panel.setNameFieldStringValue(&NSString::from_str(suggested));
    if let Some(folder) = crate::content::downloads::folder()
        && let Some(folder) = folder.to_str()
    {
        panel.setDirectoryURL(Some(&NSURL::fileURLWithPath(&NSString::from_str(folder))));
    }
    if panel.runModal() != NSModalResponseOK {
        return None;
    }
    Some(PathBuf::from(panel.URL()?.path()?.to_string()))
}
