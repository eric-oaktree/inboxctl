//! Reading and writing the system clipboard. The platform module does the
//! work; the text half is handed to `shared::clipboard` at startup so the
//! shared widgets can cut and paste through it, and a test run gets a
//! clipboard of its own there instead of the real one.

pub use crate::shared::clipboard::write_text;

/// Hands the platform's clipboard to the shared widgets. Called once, as
/// the window starts.
pub fn install_platform() {
    crate::shared::clipboard::install(crate::shared::clipboard::Clipboard {
        read_text: super::platform::clipboard::read_text,
        write_text: super::platform::clipboard::write_text,
    });
}

#[cfg(not(test))]
pub use super::platform::clipboard::read_image;

#[cfg(test)]
thread_local! {
    /// The picture a test run sees on the clipboard.
    static TEST_IMAGE: std::cell::RefCell<Option<(String, Vec<u8>)>> =
        const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub fn read_image() -> Option<(String, Vec<u8>)> {
    TEST_IMAGE.with(|slot| slot.borrow().clone())
}

/// Puts a picture on the clipboard a test reads, or takes it away again.
#[cfg(test)]
pub fn set_test_image(image: Option<(String, Vec<u8>)>) {
    TEST_IMAGE.with(|slot| *slot.borrow_mut() = image);
}
