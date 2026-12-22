//! Drafts the composer saves: where they land, what comes back when one is
//! opened again, and what replaces or removes the row.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-saved-drafts-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

/// A store whose account has the folders a server would have listed.
fn store_with_folders(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store
        .replace_imap_folders("1", &["INBOX".to_string(), "Drafts".to_string()], &[], &[])
        .unwrap();
    store
}

/// What the composer hands over: the bytes it would have sent.
fn raw(subject: &str, body: &str) -> Vec<u8> {
    format!(
        "Date: Mon, 1 Sep 2025 10:00:00 +0000\r\n\
         Message-ID: <{subject}@example.test>\r\n\
         From: Me <me@example.test>\r\n\
         To: Anna <anna@example.test>\r\n\
         Subject: {subject}\r\n\
         In-Reply-To: <earlier@example.test>\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=\"utf-8\"\r\n\
         Content-Transfer-Encoding: 8bit\r\n\r\n\
         {body}"
    )
    .into_bytes()
}

#[test]
fn a_saved_draft_is_in_the_folder_it_was_saved_to() {
    let mut store = store_with_folders("in-the-folder");

    // The Send row writes the folder as a path from the root; the store
    // spells it the way the server does.
    let id = store.save_draft("1", "/Drafts", &raw("Thursday", "Can we move it?"), None).unwrap();

    let listed = store.list_account_folder("1", "Drafts", 10).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);

    let message = store.get_message(id).unwrap().expect("the draft is stored");
    assert!(message.draft);
    assert_eq!(message.imap_folder.as_deref(), Some("Drafts"));
    assert_eq!(message.subject, "Thursday");
    assert_eq!(message.to_addrs, "Anna <anna@example.test>");
    assert_eq!(message.in_reply_to.as_deref(), Some("<earlier@example.test>"));
    assert_eq!(message.body_text.as_deref(), Some("Can we move it?"));
}

#[test]
fn saving_a_reopened_draft_replaces_the_one_it_came_from() {
    let mut store = store_with_folders("replaces");
    let first = store.save_draft("1", "/Drafts", &raw("Thursday", "Can we?"), None).unwrap();

    let second = store
        .save_draft("1", "/Drafts", &raw("Thursday again", "Can we move it?"), Some(first))
        .unwrap();

    assert!(store.get_message(first).unwrap().is_none());
    let listed = store.list_account_folder("1", "Drafts", 10).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, second);
}

#[test]
fn a_folder_the_account_has_not_got_is_listed_for_the_draft_in_it() {
    let mut store = store_with_folders("declared");

    let id = store.save_draft("1", "/Unsent", &raw("Later", "Not yet."), None).unwrap();

    // No account has that mailbox, so it is a filed folder: it stands beside
    // the accounts rather than under the one the draft was written on.
    let folders = store.filed_folder_paths().unwrap();
    assert!(folders.iter().any(|path| path == "Unsent"), "{folders:?}");
    assert!(!store.account_folder_paths("1").unwrap().iter().any(|path| path == "Unsent"));
    let listed = store.list_account_folder("1", "Unsent", 10).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].id, id);
}

#[test]
fn a_draft_has_no_server_identity_of_its_own() {
    let mut store = store_with_folders("no-identity");
    store.save_draft("1", "/Drafts", &raw("One", "First."), None).unwrap();
    store.save_draft("1", "/Drafts", &raw("Two", "Second."), None).unwrap();

    // Two drafts in one folder is two rows: neither carries a UID, so the
    // sync identity they share is no identity at all.
    assert_eq!(store.list_account_folder("1", "Drafts", 10).unwrap().len(), 2);
    // And nothing is queued for the server, which knows about neither.
    assert!(store.owed_events("1").unwrap().is_empty());
}

#[test]
fn only_the_stores_own_drafts_are_deleted() {
    let mut store = store_with_folders("delete");
    let draft = store.save_draft("1", "/Drafts", &raw("Thursday", "Can we?"), None).unwrap();
    store.upsert_messages(&[NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: 5,
        rfc_message_id: Some("<5@test>".into()),
        date: 1_760_000_000,
        from_name: None,
        from_addr: "anna@example.test".into(),
        to_addrs: "me@example.test".into(),
        cc_addrs: String::new(),
        subject: "Sent by somebody".into(),
        in_reply_to: None,
        flags: MessageFlags { draft: true, ..MessageFlags::default() },
        size_bytes: 10,
        headers: vec![],
        body: vec![],
        body_text: String::new(),
        attachments: vec![],
    }])
    .unwrap();
    let synced = store.list_account_folder("1", "INBOX", 10).unwrap()[0].id;

    store.delete_draft(draft).unwrap();
    store.delete_draft(synced).unwrap();

    assert!(store.get_message(draft).unwrap().is_none());
    assert!(store.get_message(synced).unwrap().is_some(), "a message the server has stays");
}
