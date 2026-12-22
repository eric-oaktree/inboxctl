//! A rule's own flag write is classification-visible state: `flag:` and
//! `is:` terms read it, so the message it lands on has to be reclassified
//! before the rules that key on it can be said to have run.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query::{classify_changed, classify_store};
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_100_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-test-flagtrig-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: NOW - 3_600,
        from_name: None,
        from_addr: from.into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: "hello".into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 100,
        headers: vec![("from".into(), "From".into(), from.into())],
        body: b"raw".to_vec(),
        body_text: "body".into(),
        attachments: vec![],
    }
}

fn tags(store: &EmailStore, id: i64) -> Vec<String> {
    let conn = store.raw_connection();
    let mut stmt =
        conn.prepare("SELECT tag FROM tags WHERE message_id = ?1 ORDER BY tag").unwrap();
    
    stmt
        .query_map([id], |r| r.get::<_, String>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect()
}

fn flag_color(store: &EmailStore, id: i64) -> i64 {
    store
        .raw_connection()
        .query_row("SELECT (flags >> 8) & 15 FROM messages WHERE id = ?1", [id], |r| r.get(0))
        .unwrap()
}

#[test]
fn a_rules_flag_write_reaches_the_rule_that_reads_it() {
    let mut store = temp_store("chain");
    store.upsert_messages(&[message(1, "ci@example.com")]).unwrap();
    store.rebuild_threads().unwrap();
    let id: i64 = store
        .raw_connection()
        .query_row("SELECT id FROM messages", [], |r| r.get(0))
        .unwrap();

    // Ingest and threading queued this message; a whole-store pass is what
    // answers for it, so the queue starts empty here.
    store.take_reclassify_queue().unwrap();

    let rules = parse_rules_str("from:ci@example.com -> flag 3\nflag:3 -> tag urgent\n").unwrap();
    let outcomes = classify_store(&store, &rules, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();

    assert_eq!(flag_color(&store, id), 3, "the flag action landed");

    // The write happened inside the pass, so nothing in it saw the flag:
    // the message goes back on the queue instead, and the delta run that
    // drains it is what `flag:3 -> tag urgent` fires in.
    let queued = store.take_reclassify_queue().unwrap();
    assert!(queued.contains(&id), "a rule-written flag queues the message it moved");

    let (outcomes, domain) = classify_changed(&store, &rules, NOW, &queued).unwrap();
    store.apply_outcomes_within(&outcomes, Some(&domain)).unwrap();
    assert_eq!(tags(&store, id), vec!["urgent".to_string()]);

    // And it settles: the flag is where the rule wants it, so this run
    // moved nothing and the queue is empty.
    assert!(
        store.take_reclassify_queue().unwrap().is_empty(),
        "a settled flag queues nothing, so the runs stop"
    );
}

/// The reader's own flag outranks a rule's, and a rule that keeps asking
/// for the other value must not keep queueing the message to be told so.
#[test]
fn a_pending_user_flag_is_not_overwritten_or_requeued() {
    let mut store = temp_store("pending");
    store.upsert_messages(&[message(1, "ci@example.com")]).unwrap();
    store.rebuild_threads().unwrap();
    let id: i64 = store
        .raw_connection()
        .query_row("SELECT id FROM messages", [], |r| r.get(0))
        .unwrap();

    // The reader puts flag 5 on it; the push to the server is still owed.
    store.set_message_flags(&[id], None, Some(true), Some(5)).unwrap();
    store.take_reclassify_queue().unwrap();

    let rules = parse_rules_str("from:ci@example.com -> flag 3\n").unwrap();
    let outcomes = classify_store(&store, &rules, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();

    assert_eq!(flag_color(&store, id), 5, "the reader's flag stands");
    assert!(
        store.take_reclassify_queue().unwrap().is_empty(),
        "nothing moved, so nothing is queued"
    );
}
