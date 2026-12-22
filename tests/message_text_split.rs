//! The extracted body text lives in `message_text`, not in `messages`, and
//! the full-text index reads it through a content view. That splits FTS
//! maintenance across two tables' triggers, so these tests drive every path
//! that can retire or open an index entry — insert, re-upsert, flag update,
//! folder move, expunge — and assert both that search answers correctly and
//! that FTS5's own `integrity-check` still passes afterwards.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_path(name: &str) -> std::path::PathBuf {
    std::env::temp_dir().join(format!("inboxctl-test-{}-{}.db", std::process::id(), name))
}

fn temp_store(name: &str) -> EmailStore {
    let path = temp_path(name);
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, subject: &str, body: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + uid as i64,
        from_name: None,
        from_addr: "sender@example.com".into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: subject.into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![("subject".into(), "Subject".into(), subject.into())],
        body: format!("raw {uid}").into_bytes(),
        body_text: body.into(),
        attachments: vec![],
    }
}

/// Ids a bare word matches, via the same FTS path the UI searches through.
fn hits(store: &EmailStore, word: &str) -> Vec<i64> {
    let mut ids: Vec<i64> =
        store.search(word, 100).expect("search").into_iter().map(|row| row.id).collect();
    ids.sort();
    ids
}

/// FTS5's own audit: it re-derives the index from the content view and
/// compares. It fails loudly if a trigger ever retired an entry against the
/// wrong text, which is the failure mode a two-table split invites.
fn assert_index_intact(store: &EmailStore, after: &str) {
    store
        .integrity_check()
        .unwrap_or_else(|error| panic!("search index corrupt after {after}: {error}"));
}

#[test]
fn body_text_is_searchable_after_the_split() {
    let mut store = temp_store("split-search");
    store
        .upsert_messages(&[
            message(1, "First", "kangaroo grazing quietly"),
            message(2, "Second", "walrus basking loudly"),
        ])
        .expect("upsert");

    let one = hits(&store, "kangaroo");
    let two = hits(&store, "walrus");
    assert_eq!(one.len(), 1, "body word finds its message");
    assert_eq!(two.len(), 1);
    assert_ne!(one, two);
    assert_eq!(hits(&store, "First").len(), 1, "subject still indexes too");
    assert_index_intact(&store, "insert");
}

#[test]
fn reupserting_a_message_retires_its_old_text() {
    let mut store = temp_store("split-reupsert");
    store.upsert_messages(&[message(1, "First", "kangaroo grazing")]).expect("upsert");
    let id = hits(&store, "kangaroo")[0];

    store.upsert_messages(&[message(1, "First", "walrus basking")]).expect("re-upsert");

    assert!(hits(&store, "kangaroo").is_empty(), "superseded text stops matching");
    assert_eq!(hits(&store, "walrus"), vec![id], "replacement text matches, same row");
    assert_index_intact(&store, "re-upsert");
}

#[test]
fn flag_updates_leave_the_text_indexed() {
    let mut store = temp_store("split-flags");
    store.upsert_messages(&[message(1, "First", "kangaroo grazing")]).expect("upsert");
    let id = hits(&store, "kangaroo")[0];

    // Updating `messages` retires and reopens the entry; the body it carries
    // comes from the other table, so a wrong join here would silently drop
    // the text out of the index.
    store.set_message_flags(&[id], Some(true), None, None).expect("mark read");

    assert_eq!(hits(&store, "kangaroo"), vec![id], "body survives a flag write");
    assert_index_intact(&store, "flag update");
}

#[test]
fn moving_a_message_keeps_its_text_indexed() {
    let mut store = temp_store("split-move");
    store.upsert_messages(&[message(1, "First", "kangaroo grazing")]).expect("upsert");
    let id = hits(&store, "kangaroo")[0];

    store.move_messages(&[id], "1", "Archive").expect("move");

    assert_eq!(hits(&store, "kangaroo"), vec![id], "body survives a folder move");
    assert_index_intact(&store, "move");
}

#[test]
fn expunging_a_message_retires_only_its_own_text() {
    let mut store = temp_store("split-expunge");
    store
        .upsert_messages(&[
            message(1, "First", "kangaroo grazing"),
            message(2, "Second", "walrus basking"),
        ])
        .expect("upsert");
    let survivor = hits(&store, "walrus")[0];

    // Deleting the message cascades into `message_text`; both tables carry a
    // delete trigger, and the entry must be retired exactly once.
    let removed = store
        .remove_absent_messages("1", "INBOX", 7, (1, 2), &[2])
        .expect("expunge");
    assert_eq!(removed, 1);

    assert!(hits(&store, "kangaroo").is_empty(), "expunged text stops matching");
    assert_eq!(hits(&store, "walrus"), vec![survivor], "the other message is untouched");
    assert_index_intact(&store, "expunge");
}

#[test]
fn rebuilding_the_index_drops_entries_the_content_no_longer_holds() {
    let name = "split-rebuild";
    let mut store = temp_store(name);
    store
        .upsert_messages(&[
            message(1, "First", "kangaroo grazing"),
            message(2, "Second", "walrus basking"),
        ])
        .expect("upsert");
    let id = hits(&store, "kangaroo")[0];

    // A stale entry the way an older trigger set left them: the index holds
    // a word for a row whose text never had it.
    let raw = rusqlite::Connection::open(temp_path(name)).expect("open raw");
    raw.execute(
        "INSERT INTO messages_fts(rowid, from_name, from_addr, subject, body_text)
         VALUES (?1, NULL, NULL, NULL, 'phantom')",
        [id],
    )
    .expect("plant stale entry");
    drop(raw);
    assert_eq!(hits(&store, "phantom"), vec![id], "the stale entry matches");
    assert!(store.integrity_check().is_err(), "the audit sees the stale entry");

    store.rebuild_search_index().expect("rebuild");

    assert!(hits(&store, "phantom").is_empty(), "the stale entry is gone");
    assert_eq!(hits(&store, "kangaroo"), vec![id], "real text still matches");
    assert_eq!(hits(&store, "walrus").len(), 1);
    assert_index_intact(&store, "rebuild");
}
