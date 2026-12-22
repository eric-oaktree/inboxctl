//! `--db` moves the whole program to another store.
//!
//! The switch works by pointing one function — `EmailStore::default_path` —
//! somewhere else, because everything that opens "the" store goes through it:
//! the writable open the main thread makes, and the read-only opens the
//! search, collection and message workers make on their own threads. This
//! test owns a whole process because the override is set once and never
//! unset, which is exactly how a command line behaves.

use std::path::PathBuf;

use inboxctl::store::EmailStore;

#[test]
fn the_selected_path_is_what_every_later_open_uses() {
    let dir = std::env::temp_dir().join(format!("inboxctl-db-switch-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let selected = dir.join("selected.db");

    let xdg = EmailStore::default_path();
    assert_ne!(xdg, selected, "the default is not already the selected path");

    EmailStore::set_default_path(&selected).expect("nothing has chosen a path yet");
    assert_eq!(EmailStore::default_path(), selected);

    // The writable open creates the store where the switch pointed, not where
    // XDG says.
    let mut store = EmailStore::open_default().expect("opens the selected store");
    assert!(selected.exists(), "the selected store was created");
    assert!(!xdg.exists() || xdg != selected);

    // A worker's read-only open goes to the same file: it sees a folder the
    // writable connection recorded.
    store.replace_imap_folders("1", &["INBOX".to_string()], &[], &[]).expect("records folders");
    drop(store);
    let worker = EmailStore::open_read_only(EmailStore::default_path())
        .expect("a read worker opens the selected store");
    let folders = worker.server_folders("1").expect("reads the folder list");
    assert!(folders.iter().any(|folder| folder == "INBOX"));

    // Choosing again is refused rather than silently splitting the process
    // across two databases.
    let second = EmailStore::set_default_path(PathBuf::from("/nowhere/else.db"));
    assert_eq!(second, Err(selected.clone()));
    assert_eq!(EmailStore::default_path(), selected);

    let _ = std::fs::remove_dir_all(&dir);
}
