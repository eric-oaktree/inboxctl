//! A text query answers the same however the walk reaches its rows.
//!
//! Which shape answers a text query depends on how many documents the words
//! match and how deep the walk has to go, and the body of each candidate is
//! now fetched only when a residual actually reads one. These pin the two
//! halves of that: a query whose residual reads the body still finds its
//! rows at any limit, and a query that reads no body still finds all of
//! them.
//!
//! What they do not cover is `Shape::FtsLookup`, the shape that finishes a
//! dense match against a materialized docid set. No fixture here reaches
//! it — see the comment beside `body_stmt` in `store.rs`.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_770_000_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-fts-body-{}-{name}.db", std::process::id()));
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
        // Newest uid is newest message, so a low uid is deep in the walk.
        date: 1_700_000_000 + uid as i64 * 60,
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

/// Many messages the index matches, of which only the oldest few satisfy a
/// residual the index cannot answer, and a limit small enough that the
/// planner takes the dense walk rather than one FTS scan.
#[test]
fn a_body_regexp_matches_rows_deep_under_a_dense_index_match() {
    let mut store = temp_store("deep");
    let mut fixture: Vec<NewMessage> = (10..400)
        .map(|uid| message(uid, "widget report", "nothing of interest here"))
        .collect();
    // The only two carrying the residual's text, and the oldest two.
    fixture.push(message(1, "widget report", "the needle is here"));
    fixture.push(message(2, "widget report", "the needle is here too"));
    store.upsert_messages(&fixture).expect("upsert");

    // `widget` is the indexable half; the regexp is the residual, and it is
    // the residual that needs the body.
    let rows = query::run_query(&store, "widget body:/needle/", 2, NOW).expect("query");

    assert_eq!(
        rows.len(),
        2,
        "both messages whose body matches should come back, however deep they sit"
    );
}

/// The same query with a limit high enough that the first shape answers it,
/// as the control: whatever the walk does, the answer is the same.
#[test]
fn the_same_query_answers_the_same_at_a_high_limit() {
    let mut store = temp_store("shallow");
    let mut fixture: Vec<NewMessage> = (10..400)
        .map(|uid| message(uid, "widget report", "nothing of interest here"))
        .collect();
    fixture.push(message(1, "widget report", "the needle is here"));
    fixture.push(message(2, "widget report", "the needle is here too"));
    store.upsert_messages(&fixture).expect("upsert");

    let rows = query::run_query(&store, "widget body:/needle/", 500, NOW).expect("query");

    assert_eq!(rows.len(), 2);
}

/// A query that reads no body still finds its rows — the gate added beside
/// the fetch must not narrow what a search answers.
#[test]
fn a_subject_query_reads_no_body_and_still_finds_everything() {
    let mut store = temp_store("nobody");
    store
        .upsert_messages(&[
            message(1, "widget report", "alpha"),
            message(2, "widget summary", "beta"),
            message(3, "gadget report", "gamma"),
        ])
        .expect("upsert");

    let rows = query::run_query(&store, "subject:widget", 100, NOW).expect("query");
    assert_eq!(rows.len(), 2);

    let rows = query::run_query(&store, "from:someone@example.com", 100, NOW).expect("query");
    assert_eq!(rows.len(), 3);
}
