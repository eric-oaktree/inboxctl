//! A message with no `message_text` row must not fail the queries that find
//! it.
//!
//! The text lives apart from `messages`, so a message can exist without it:
//! a store filled before the split, or one whose raw copy yielded no text.
//! The full-text index still carries such a message — its sender and subject
//! are indexed columns of their own — so a search matching the subject finds
//! it, and the engine then fetches its body per row.
//!
//! That fetch used to treat the absent row as an error. Because it runs
//! inside the streaming loop, the error did not skip the row: it failed the
//! whole query. One such message and every text search in the store returned
//! nothing.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_770_000_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-missing-text-{}-{name}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, subject: &str, body: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".to_string(),
        uidvalidity: 1,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@example.com>")),
        date: 1_700_000_000 + uid as i64,
        from_name: Some("Sender".to_string()),
        from_addr: "someone@example.com".to_string(),
        to_addrs: String::new(),
        cc_addrs: String::new(),
        subject: subject.to_string(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1_000,
        headers: vec![(
            "message-id".to_string(),
            "Message-Id".to_string(),
            format!("<{uid}@example.com>"),
        )],
        body: format!("{body}\r\n").into_bytes(),
        body_text: body.to_string(),
        attachments: Vec::new(),
    }
}

/// Drops one message's extracted text, leaving the message and its index
/// entry in place — the shape a store filled before the text split has for
/// every one of its messages.
fn drop_text(store: &EmailStore, id: i64) {
    store
        .raw_connection()
        .execute("DELETE FROM message_text WHERE message_id = ?1", [id])
        .expect("drop the text row");
}

fn ids(store: &EmailStore, query: &str) -> Vec<i64> {
    query::run_query(store, query, 100, NOW)
        .expect("the query answers")
        .into_iter()
        .map(|row| row.id)
        .collect()
}

#[test]
fn a_message_without_text_is_still_found_by_its_subject() {
    let mut store = temp_store("found");
    store
        .upsert_messages(&[message(1, "quarterly invoice", "the body says nothing useful")])
        .expect("upsert");
    let id = ids(&store, "invoice")[0];

    drop_text(&store, id);

    assert_eq!(ids(&store, "invoice"), vec![id]);
}

#[test]
fn one_textless_message_does_not_hide_every_other_result() {
    let mut store = temp_store("neighbours");
    store
        .upsert_messages(&[
            message(1, "invoice one", "alpha"),
            message(2, "invoice two", "beta"),
            message(3, "invoice three", "gamma"),
        ])
        .expect("upsert");
    let all = ids(&store, "invoice");
    assert_eq!(all.len(), 3);

    // The middle one by date, so the failing fetch used to happen partway
    // through the stream rather than on the first row.
    drop_text(&store, all[1]);

    assert_eq!(ids(&store, "invoice"), all);
}

#[test]
fn a_body_term_does_not_match_a_message_whose_text_is_gone() {
    let mut store = temp_store("body-term");
    store
        .upsert_messages(&[
            message(1, "first", "distinctive"),
            message(2, "second", "distinctive"),
        ])
        .expect("upsert");
    let matched = ids(&store, "body:distinctive");
    assert_eq!(matched.len(), 2);

    drop_text(&store, matched[0]);

    // Empty text, so the term no longer matches it — and the other message
    // is still returned rather than lost with it.
    assert_eq!(ids(&store, "body:distinctive"), vec![matched[1]]);
}

#[test]
fn a_store_with_no_extracted_text_at_all_still_searches() {
    let mut store = temp_store("none");
    store
        .upsert_messages(&[
            message(1, "invoice one", "alpha"),
            message(2, "invoice two", "beta"),
        ])
        .expect("upsert");
    let all = ids(&store, "invoice");
    assert_eq!(all.len(), 2);

    store
        .raw_connection()
        .execute("DELETE FROM message_text", [])
        .expect("drop every text row");

    assert_eq!(ids(&store, "invoice"), all);
}
