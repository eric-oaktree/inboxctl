//! The system open panel the writer chooses attachments with.
//!
//! The panel is application-modal — it runs the AppKit event loop until it
//! is dismissed, which is what a file dialog is — so nothing else in the
//! window draws while it is up.

use std::path::PathBuf;

/// The files to attach, empty where the writer chose none.
#[cfg_attr(test, allow(dead_code))]
pub fn files() -> Vec<PathBuf> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};

    // The panel is AppKit's, and AppKit's windows are the main thread's.
    let Some(mtm) = MainThreadMarker::new() else { return Vec::new() };
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(true);
    // A folder is not a file to attach, and choosing one would say it was.
    panel.setCanChooseDirectories(false);
    panel.setAllowsMultipleSelection(true);
    if panel.runModal() != NSModalResponseOK {
        return Vec::new();
    }
    panel
        .URLs()
        .iter()
        .filter_map(|url| url.path().map(|path| PathBuf::from(path.to_string())))
        .collect()
}

/// The folder to write a set of files into, `None` when the reader
/// cancelled. `message` stands over the panel and says what the folder
/// is for, since the same panel is asked twice in a row for two kinds of
/// file.
#[cfg_attr(test, allow(dead_code))]
pub fn directory(message: &str) -> Option<PathBuf> {
    use objc2::MainThreadMarker;
    use objc2_app_kit::{NSModalResponseOK, NSOpenPanel};
    use objc2_foundation::{NSString, NSURL};

    // The panel is AppKit's, and AppKit's windows are the main thread's.
    let mtm = MainThreadMarker::new()?;
    let panel = NSOpenPanel::openPanel(mtm);
    panel.setCanChooseFiles(false);
    panel.setCanChooseDirectories(true);
    panel.setCanCreateDirectories(true);
    panel.setAllowsMultipleSelection(false);
    panel.setMessage(Some(&NSString::from_str(message)));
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
