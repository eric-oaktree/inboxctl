//! What the store answers when asked "what has landed since I last
//! looked". A verification code is only worth offering while the browser
//! is still asking for it, so mail is read for one as it arrives, and
//! these two queries are how the reader of that mail keeps its place.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path =
        std::env::temp_dir().join(format!("inboxctl-test-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + i64::from(uid),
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
fn an_empty_store_has_nothing_newer_than_nothing() {
    let store = temp_store("arrivals-empty");
    assert_eq!(store.newest_message_id().expect("newest"), 0);
    assert!(store.message_ids_after(0, 8).expect("after").is_empty());
}

#[test]
fn only_what_was_stored_after_the_mark_comes_back() {
    let mut store = temp_store("arrivals-after");
    store.upsert_messages(&[message(1), message(2)]).expect("first delivery");
    let mark = store.newest_message_id().expect("newest");
    assert!(store.message_ids_after(mark, 8).expect("after").is_empty());

    store.upsert_messages(&[message(3)]).expect("second delivery");
    let arrived = store.message_ids_after(mark, 8).expect("after");
    assert_eq!(arrived.len(), 1, "one message landed since the mark");
    assert!(arrived[0] > mark);
    assert_eq!(store.newest_message_id().expect("newest"), arrived[0]);
}

#[test]
fn a_backlog_is_cut_to_what_was_asked_for_oldest_first() {
    let mut store = temp_store("arrivals-limit");
    let delivery: Vec<NewMessage> = (1..=6).map(message).collect();
    store.upsert_messages(&delivery).expect("delivery");

    let first_two = store.message_ids_after(0, 2).expect("after");
    assert_eq!(first_two.len(), 2);
    assert!(first_two[0] < first_two[1], "oldest first, so the mark can follow them");

    let all = store.message_ids_after(0, 100).expect("after");
    assert_eq!(all.len(), 6);
    assert_eq!(&all[..2], &first_two[..], "the cut is a prefix of the whole");
    assert_eq!(all.last().copied(), Some(store.newest_message_id().expect("newest")));
}

#[test]
fn a_message_stored_again_does_not_read_as_a_new_arrival() {
    let mut store = temp_store("arrivals-upsert");
    store.upsert_messages(&[message(1)]).expect("delivery");
    let mark = store.newest_message_id().expect("newest");

    // The same message from a later sync pass: an update, not mail that
    // has just landed, and a code in it was offered when it first came.
    store.upsert_messages(&[message(1)]).expect("same message again");
    assert!(store.message_ids_after(mark, 8).expect("after").is_empty());
}
