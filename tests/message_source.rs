//! Inspecting a message (`m i`) shows what arrived rather than what the
//! reader was shown, so it reads the stored message itself: every header,
//! every MIME boundary, the encoded attachment and all. These pin that the
//! bytes come back whole, and with the CRLFs the editor cannot draw turned
//! into the newlines it can.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path =
        std::env::temp_dir().join(format!("inboxctl-source-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

const RAW: &str = "From: Anna Roth <anna@example.test>\r\n\
Subject: Review\r\n\
Content-Type: text/plain\r\n\
\r\n\
can we move it?\r\n";

fn message() -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: 1,
        rfc_message_id: Some("<a1@example.test>".into()),
        date: 1_760_000_001,
        from_name: Some("Anna Roth".into()),
        from_addr: "anna@example.test".into(),
        to_addrs: "me@example.test".into(),
        cc_addrs: String::new(),
        subject: "Review".into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: RAW.len() as u64,
        headers: vec![("subject".into(), "Subject".into(), "Review".into())],
        body: RAW.as_bytes().to_vec(),
        body_text: "can we move it?".into(),
        attachments: Vec::new(),
    }
}

fn stored_id(store: &EmailStore) -> i64 {
    store
        .raw_connection()
        .query_row("SELECT id FROM messages", [], |row| row.get(0))
        .expect("the message was stored")
}

#[test]
fn the_source_is_the_stored_message_with_plain_newlines() {
    let mut store = temp_store("whole");
    store.upsert_messages(&[message()]).expect("upsert");
    let id = stored_id(&store);

    let source = store.message_source(id).expect("read").expect("a raw copy");
    assert_eq!(source, RAW.replace("\r\n", "\n"));
    assert!(source.starts_with("From: Anna Roth <anna@example.test>\n"));
    assert!(source.contains("Content-Type: text/plain"));
}

#[test]
fn a_message_that_was_never_stored_has_no_source() {
    let store = temp_store("missing");
    assert_eq!(store.message_source(404).expect("read"), None);
}
