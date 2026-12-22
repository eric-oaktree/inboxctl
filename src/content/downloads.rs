//! What a saved attachment is called. The name comes from the message,
//! which is not a trustworthy source of file names, so it is reduced to a
//! bare name before it is put in front of the reader or reaches the
//! filesystem — and a name already taken in the folder is numbered rather
//! than overwritten.

use std::path::{Path, PathBuf};

/// The folder saved files go to: the user's Downloads, or their home when
/// the platform has no such folder.
pub fn folder() -> Option<PathBuf> {
    dirs::download_dir().or_else(dirs::home_dir)
}

/// A file name reduced to something that names a file in one directory:
/// no path to walk up or out of, no separators, no leading dot to hide it
/// with. A name left with nothing is one this end has to invent.
pub fn bare_name(file_name: &str) -> String {
    let name: String = file_name
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == ':' || c.is_control() { '_' } else { c })
        .collect();
    let name = name.trim().trim_start_matches('.').trim();
    if name.is_empty() { "attachment".to_string() } else { name.to_string() }
}

/// The name a whole message's archive takes: its subject, as a file name,
/// with `.zip` after it.
pub fn archive_name(subject: &str) -> String {
    named_after(subject, "zip", "attachments")
}

/// The name a saved message takes: its subject, as a file name, with
/// `.eml` after it — the raw copy is the message as it arrived, which is
/// what that extension promises.
pub fn message_name(subject: &str) -> String {
    named_after(subject, "eml", "message")
}

/// `subject` cut to a file name with `extension` after it, or `fallback`
/// with the extension when the subject leaves nothing to name by.
fn named_after(subject: &str, extension: &str, fallback: &str) -> String {
    let subject = bare_name(subject);
    // Long subjects are ordinary; file names that reach a filesystem's
    // limit are not, and the tail of a subject identifies nothing.
    let stem: String = subject.chars().take(60).collect();
    let stem = stem.trim_end();
    if stem.is_empty() || stem == "attachment" {
        format!("{fallback}.{extension}")
    } else {
        format!("{stem}.{extension}")
    }
}

/// Writes each `(name, content)` into `dir` under a name no file there
/// holds, so two files with one name — from one message or from several —
/// both land, numbered apart. Answers with the paths written; a file that
/// could not be written is handed to `failed` and skipped, not a reason to
/// stop the rest.
pub fn write_all<'a>(
    dir: &Path,
    files: impl IntoIterator<Item = (&'a str, &'a [u8])>,
    failed: &mut dyn FnMut(&Path, std::io::Error),
) -> Vec<PathBuf> {
    let mut written = Vec::new();
    for (name, content) in files {
        let path = free_path(dir, &bare_name(name));
        match std::fs::write(&path, content) {
            Ok(()) => written.push(path),
            Err(error) => failed(&path, error),
        }
    }
    written
}

/// `name`, or `name-2`, `name-3`… — the first one no file in `dir` holds,
/// keeping the extension where the reader expects it.
pub fn free_path(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    if !path.exists() {
        return path;
    }
    let (stem, extension) = match name.rsplit_once('.') {
        // A leading dot is already gone, so a dot found here separates a
        // real stem from a real extension.
        Some((stem, extension)) if !stem.is_empty() => (stem, format!(".{extension}")),
        _ => (name, String::new()),
    };
    for copy in 2.. {
        let path = dir.join(format!("{stem}-{copy}{extension}"));
        if !path.exists() {
            return path;
        }
    }
    unreachable!("the loop returns")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-downloads-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create temp dir");
        dir
    }

    #[test]
    fn a_name_from_a_message_cannot_reach_out_of_the_folder() {
        let dir = temp_dir("escape");
        let path = free_path(&dir, &bare_name("../../etc/passwd"));
        assert_eq!(path.parent(), Some(dir.as_path()), "the file lands in the folder asked for");
    }

    #[test]
    fn a_nameless_attachment_still_gets_a_name() {
        assert!(!bare_name("   ").is_empty());
        assert!(!bare_name("...").is_empty());
    }

    #[test]
    fn a_name_already_taken_is_numbered_rather_than_overwritten() {
        let dir = temp_dir("twice");
        let first = free_path(&dir, "invoice.pdf");
        std::fs::write(&first, b"one").expect("write");
        let second = free_path(&dir, "invoice.pdf");
        assert_ne!(first, second);
        assert_eq!(
            second.extension().and_then(|e| e.to_str()),
            first.extension().and_then(|e| e.to_str()),
            "the second copy keeps the extension"
        );
    }

    #[test]
    fn an_archive_is_named_after_the_message_it_came_from() {
        assert!(archive_name("Invoice for March").ends_with(".zip"));
        assert!(archive_name("Invoice for March").starts_with("Invoice for March"));
        assert!(archive_name("").ends_with(".zip"), "a message with no subject still gets a name");
        let long = archive_name(&"a".repeat(300));
        assert!(long.len() < 300, "a subject is not a file name length: {}", long.len());
    }

#[test]
fn a_saved_message_is_named_after_its_subject() {
    assert!(message_name("Invoice for March").ends_with(".eml"));
    assert!(message_name("Invoice for March").starts_with("Invoice for March"));
    assert!(message_name("").ends_with(".eml"), "a message with no subject still gets a name");
    assert!(!message_name("../secret").contains('/'));
}

#[test]
fn a_batch_with_one_name_twice_lands_twice() {
    let dir = temp_dir("batch");
    let mut failures = 0;
    let written = write_all(
        &dir,
        [("invoice.pdf", b"one".as_slice()), ("invoice.pdf", b"two".as_slice()), ("notes.txt", b"three".as_slice())],
        &mut |_, _| failures += 1,
    );
    assert_eq!(failures, 0);
    assert_eq!(written.len(), 3);
    let unique: std::collections::HashSet<_> = written.iter().collect();
    assert_eq!(unique.len(), 3, "no path is written twice: {written:?}");
    assert_eq!(std::fs::read(&written[0]).unwrap(), b"one");
    assert_eq!(std::fs::read(&written[1]).unwrap(), b"two");
    assert!(written.iter().all(|path| path.parent() == Some(dir.as_path())));
}

#[test]
fn a_file_that_cannot_be_written_does_not_stop_the_rest() {
    let dir = temp_dir("missing").join("nowhere");
    let mut failed = Vec::new();
    let written = write_all(
        &dir,
        [("a.txt", b"a".as_slice()), ("b.txt", b"b".as_slice())],
        &mut |path, _| failed.push(path.to_path_buf()),
    );
    assert!(written.is_empty());
    assert_eq!(failed.len(), 2, "every file is tried");
}
}
