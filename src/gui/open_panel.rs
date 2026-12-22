//! Which files go with the message. The writer is asked: the system's
//! open panel comes up, they choose as many files as they mean to attach,
//! and it answers with the paths — or with nothing when they cancelled.
//!
//! A test run is never asked, so it chooses nothing.

use std::path::PathBuf;

/// The files to attach, empty where the writer chose none.
#[cfg(not(test))]
pub fn files() -> Vec<PathBuf> {
    super::platform::open_panel::files()
}

#[cfg(test)]
pub fn files() -> Vec<PathBuf> {
    Vec::new()
}

/// The folder to write a set of files into, `None` when the reader chose
/// none. `message` says what the files are.
#[cfg(not(test))]
pub fn directory(message: &str) -> Option<PathBuf> {
    super::platform::open_panel::directory(message)
}

#[cfg(test)]
pub fn directory(_message: &str) -> Option<PathBuf> {
    None
}
