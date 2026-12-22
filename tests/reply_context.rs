//! Replying needs more of a message than reading it does: where the answer
//! goes (`Reply-To`), what thread it joins (`Message-ID`, `References`) and
//! what a forward takes along (the attachment list). All four ride on the
//! same read the body pane already makes, so these pin that `get_message`
//! surfaces them from the header and attachment tables.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewAttachment, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path =
        std::env::temp_dir().join(format!("inboxctl-reply-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

const RAW: &str = "From: Anna Roth <anna@example.test>\r\n\
Reply-To: list@example.test\r\n\
Message-ID: <a1@example.test>\r\n\
References: <root@example.test>\r\n\
Subject: Review\r\n\
Content-Type: multipart/mixed; boundary=\"BOUND\"\r\n\
\r\n\
--BOUND\r\n\
Content-Type: text/plain\r\n\
\r\n\
can we move it?\r\n\
--BOUND\r\n\
Content-Type: application/pdf\r\n\
Content-Disposition: attachment; filename=\"invoice.pdf\"\r\n\
Content-Transfer-Encoding: base64\r\n\
\r\n\
aGVsbG8gYXR0YWNobWVudA==\r\n\
--BOUND--\r\n";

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
        headers: vec![
            ("reply-to".into(), "Reply-To".into(), "list@example.test".into()),
            ("message-id".into(), "Message-ID".into(), "<a1@example.test>".into()),
            ("references".into(), "References".into(), "<root@example.test>".into()),
            ("subject".into(), "Subject".into(), "Review".into()),
        ],
        body: RAW.as_bytes().to_vec(),
        body_text: "can we move it?".into(),
        attachments: vec![NewAttachment {
            mime_type: "application/pdf".into(),
            file_name: Some("invoice.pdf".into()),
            content_id: None,
            size_bytes: 16,
        }],
    }
}

fn stored_id(store: &EmailStore) -> i64 {
    store
        .raw_connection()
        .query_row("SELECT id FROM messages", [], |row| row.get(0))
        .expect("the message was stored")
}

#[test]
fn a_read_message_carries_what_a_reply_needs() {
    let mut store = temp_store("headers");
    store.upsert_messages(&[message()]).expect("upsert");
    let id = stored_id(&store);

    let shown = store.get_message(id).expect("read").expect("the message");
    assert_eq!(shown.reply_to.as_deref(), Some("list@example.test"));
    assert_eq!(shown.message_id.as_deref(), Some("<a1@example.test>"));
    assert_eq!(shown.references.as_deref(), Some("<root@example.test>"));
}

#[test]
fn a_read_message_lists_what_a_forward_would_carry() {
    let mut store = temp_store("attachments");
    store.upsert_messages(&[message()]).expect("upsert");
    let id = stored_id(&store);

    let shown = store.get_message(id).expect("read").expect("the message");
    assert_eq!(shown.attachments.len(), 1);
    assert_eq!(shown.attachments[0].file_name, "invoice.pdf");
    assert_eq!(shown.attachments[0].mime_type, "application/pdf");
}

#[test]
fn a_message_naming_none_of_them_reads_back_empty() {
    let mut store = temp_store("bare");
    let bare = NewMessage {
        headers: vec![("subject".into(), "Subject".into(), "Review".into())],
        attachments: Vec::new(),
        body: b"From: anna@example.test\r\nSubject: Review\r\n\r\nhi\r\n".to_vec(),
        ..message()
    };
    store.upsert_messages(&[bare]).expect("upsert");
    let id = stored_id(&store);

    let shown = store.get_message(id).expect("read").expect("the message");
    assert_eq!(shown.reply_to, None);
    assert_eq!(shown.message_id, None);
    assert_eq!(shown.references, None);
    assert!(shown.attachments.is_empty());
}
