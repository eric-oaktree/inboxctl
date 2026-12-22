//! The diagnostics the app writes while it runs, kept in memory so a
//! window can show them.
//!
//! Every message still goes to stderr — a terminal run reads exactly as it
//! did — and is additionally appended to a bounded ring buffer. The buffer
//! is global because the writers are: sync workers, body loaders and the
//! rules engine all run off the UI thread.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

/// Messages kept before the oldest is dropped. A long-running session
/// writes a few per sync; this holds hours of them for a few hundred KB.
const CAPACITY: usize = 2000;

static MESSAGES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// Bumped on every record, so a window showing the log can tell whether
/// its snapshot is still current without comparing the whole text.
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Records one diagnostic: to stderr, and to the buffer the debug window
/// reads. Prefer the `debug_log!` macro, which formats like `eprintln!`.
pub fn record(message: &str) {
    eprintln!("{message}");
    let stamp = chrono::Local::now().format("%H:%M:%S%.3f");
    // A multi-line message (a rules parse error, say) stays one entry;
    // its continuation lines align under the first.
    let mut entry = String::new();
    for (index, line) in message.lines().enumerate() {
        if index == 0 {
            entry.push_str(&format!("{stamp}  {line}"));
        } else {
            entry.push_str(&format!("\n              {line}"));
        }
    }
    if entry.is_empty() {
        entry = stamp.to_string();
    }
    if let Ok(mut messages) = MESSAGES.lock() {
        if messages.len() == CAPACITY {
            messages.pop_front();
        }
        messages.push_back(entry);
    }
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// The buffer as editor text, oldest first.
pub fn text() -> String {
    let Ok(messages) = MESSAGES.lock() else {
        return String::new();
    };
    if messages.is_empty() {
        return "No messages yet.".to_string();
    }
    messages.iter().cloned().collect::<Vec<_>>().join("\n")
}

/// How many messages have been recorded since the process started —
/// a cheap "has anything changed?" for the window showing them.
pub fn revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// Formats like `eprintln!` and records the result.
#[macro_export]
macro_rules! debug_log {
    ($($arg:tt)*) => {
        $crate::shared::debug_log::record(&std::format!($($arg)*))
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The buffer is global, so the tests share it; each looks only for
    /// what it wrote rather than asserting on the whole text.
    #[test]
    fn a_recorded_message_is_stamped_and_kept() {
        let before = revision();
        record("warning: something to report");
        assert!(revision() > before);
        let text = text();
        let line = text
            .lines()
            .find(|line| line.ends_with("warning: something to report"))
            .expect("recorded message is in the buffer");
        // "12:34:56.789  " — the stamp, then the message.
        assert!(line.starts_with(|c: char| c.is_ascii_digit()));
        assert!(line.contains("  warning:"));
    }

    #[test]
    fn continuation_lines_are_indented_under_the_first() {
        record("rules are invalid:\nline 3: unknown action");
        let text = text();
        assert!(text.contains("\n              line 3: unknown action"));
    }

    #[test]
    fn the_macro_formats_its_arguments() {
        let error = "no such folder";
        debug_log!("warning: refresh failed: {error}");
        assert!(text().contains("refresh failed: no such folder"));
    }
}
