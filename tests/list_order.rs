//! The listed order is total: messages sharing a date keep their places
//! when a flag changes. The list indexes carry `flags` in their payload, so
//! a key that stopped at `date` let `m r` reshuffle same-second messages.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

/// Every message lands on the same second, which is what makes the
/// tiebreak observable.
fn message(uid: u32) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000,
        from_name: None,
        from_addr: format!("sender{uid}@example.com"),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: format!("message {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![],
        body: format!("raw {uid}").into_bytes(),
        body_text: format!("body {uid}"),
        attachments: vec![],
    }
}

#[test]
fn marking_read_keeps_same_date_messages_in_place() {
    let mut store = temp_store("list-order");
    store
        .upsert_messages(&[message(1), message(2)])
        .expect("upsert");

    let ids = |rows: Vec<inboxctl::store::ListedRow>| {
        rows.into_iter().map(|row| row.id).collect::<Vec<_>>()
    };
    let recent = ids(store.list_recent(10).unwrap());
    let account = ids(store.list_account("1", 10).unwrap());
    let folder = ids(store.list_account_folder("1", "INBOX", 10).unwrap());
    assert_eq!(recent.len(), 2);
    assert_eq!(account, recent);
    assert_eq!(folder, recent);

    // The reader marks the top message read: a `flags` write, nothing that
    // bears on the order.
    store.set_message_flags(&[recent[0]], Some(true), None, None).unwrap();

    assert_eq!(ids(store.list_recent(10).unwrap()), recent);
    assert_eq!(ids(store.list_account("1", 10).unwrap()), recent);
    assert_eq!(ids(store.list_account_folder("1", "INBOX", 10).unwrap()), recent);

    // And flagging the other one leaves it where it was too.
    store.set_message_flags(&[recent[1]], None, Some(true), None).unwrap();

    assert_eq!(ids(store.list_recent(10).unwrap()), recent);
    assert_eq!(ids(store.list_account("1", 10).unwrap()), recent);
    assert_eq!(ids(store.list_account_folder("1", "INBOX", 10).unwrap()), recent);
}

#[test]
fn every_list_reports_server_folder_and_attachment_presence() {
    let mut store = temp_store("list-metadata");
    let mut attached = message(1);
    attached.attachments.push(inboxctl::store::NewAttachment {
        mime_type: "application/pdf".into(),
        file_name: Some("report.pdf".into()),
        content_id: None,
        size_bytes: 100,
    });
    store.upsert_messages(&[attached, message(2)]).unwrap();
    for row in store.list_recent(10).unwrap() {
        store.set_manual_tags(row.id, &["work".into()], &[]).unwrap();
    }
    for rows in [
        store.list_recent(10).unwrap(),
        store.list_account("1", 10).unwrap(),
        store.list_folder("INBOX", 10).unwrap(),
        store.list_account_folder("1", "INBOX", 10).unwrap(),
        store.list_tag("work", 10).unwrap(),
        store.search("message", 10).unwrap(),
        inboxctl::rules::query::run_query(&store, "subject:/message/", 10, 1_760_000_100).unwrap(),
        store.query_rows(&Default::default(), 10, 1_760_000_100).unwrap(),
    ] {
        assert_eq!(rows.len(), 2);
        for row in rows {
            assert_eq!(row.folder, "INBOX");
            assert_eq!(row.has_attachment, row.subject == "message 1");
        }
    }
}
