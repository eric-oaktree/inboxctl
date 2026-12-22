//! The system clipboard, as the program installs it.
//!
//! The widgets here cut, copy and paste, and no two systems reach the
//! clipboard the same way, so the program hands in the two functions at
//! startup ([`install`]) and the widgets call them through here. Before
//! anything is installed the clipboard reads empty and takes nothing.
//!
//! A test run gets a clipboard of its own instead, because the kills and
//! the copies live in the widgets and a test that presses C-k would
//! otherwise overwrite whatever the person running it had on the real one.

#[cfg(not(test))]
use std::sync::OnceLock;

/// The two calls a clipboard answers.
#[derive(Debug, Clone, Copy)]
pub struct Clipboard {
    pub read_text: fn() -> Option<String>,
    pub write_text: fn(&str),
}

#[cfg(not(test))]
static INSTALLED: OnceLock<Clipboard> = OnceLock::new();

/// Hands in the platform's clipboard. A second call is ignored.
#[cfg(not(test))]
pub fn install(clipboard: Clipboard) {
    let _ = INSTALLED.set(clipboard);
}

#[cfg(not(test))]
pub fn read_text() -> Option<String> {
    INSTALLED.get().and_then(|clipboard| (clipboard.read_text)())
}

#[cfg(not(test))]
pub fn write_text(text: &str) {
    if let Some(clipboard) = INSTALLED.get() {
        (clipboard.write_text)(text);
    }
}

#[cfg(test)]
pub fn install(_clipboard: Clipboard) {}

#[cfg(test)]
thread_local! {
    /// The clipboard a test run sees.
    static TEST_CLIPBOARD: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn read_text() -> Option<String> {
    TEST_CLIPBOARD.with(|slot| slot.borrow().clone())
}

#[cfg(test)]
pub fn write_text(text: &str) {
    TEST_CLIPBOARD.with(|slot| *slot.borrow_mut() = Some(text.to_string()));
}
