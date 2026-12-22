//! Scoped classification: a message change reclassifies only the messages
//! that changed, and a ruleset change sweeps the store in thread-whole
//! chunks that start at the rows the window is showing. Both must land on
//! exactly the state one whole-store pass would produce, which is what a
//! twin store classified in a single pass is here to prove.

use std::collections::BTreeMap;

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query::{classify_changed, classify_store, classify_store_chunked};
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::rules_engine::RuleSet;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_100_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-test-scope-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str, subject: &str, body: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: NOW - 3_600 - uid as i64,
        from_name: None,
        from_addr: from.into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: subject.into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![
            ("from".into(), "From".into(), from.into()),
            ("message-id".into(), "Message-Id".into(), format!("<{uid}@test>")),
        ],
        body: format!("raw {uid}").into_bytes(),
        body_text: body.into(),
        attachments: vec![],
    }
}

fn reply_to(mut msg: NewMessage, parent_uid: u32) -> NewMessage {
    msg.in_reply_to = Some(format!("<{parent_uid}@test>"));
    msg.headers.push((
        "in-reply-to".into(),
        "In-Reply-To".into(),
        format!("<{parent_uid}@test>"),
    ));
    msg
}

fn rules(text: &str) -> RuleSet {
    parse_rules_str(text).expect("valid test rules")
}

/// Derived rows per message: id -> (derived tags, placements), both sorted.
fn derived_state(store: &EmailStore) -> BTreeMap<i64, (Vec<String>, Vec<String>)> {
    let conn = store.raw_connection();
    let mut out: BTreeMap<i64, (Vec<String>, Vec<String>)> = BTreeMap::new();
    let mut ids = conn.prepare("SELECT id FROM messages ORDER BY id").unwrap();
    for id in ids.query_map([], |r| r.get::<_, i64>(0)).unwrap() {
        out.insert(id.unwrap(), Default::default());
    }
    let mut tags = conn
        .prepare("SELECT message_id, tag FROM tags WHERE manual = 0 ORDER BY message_id, tag")
        .unwrap();
    for row in tags.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).unwrap() {
        let (id, tag) = row.unwrap();
        out.entry(id).or_default().0.push(tag);
    }
    let mut placements = conn
        .prepare(
            "SELECT p.message_id, f.path FROM placements p JOIN folders f ON f.id = p.folder_id
             ORDER BY p.message_id, f.path",
        )
        .unwrap();
    for row in
        placements.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))).unwrap()
    {
        let (id, path) = row.unwrap();
        out.entry(id).or_default().1.push(path);
    }
    out
}

fn corpus() -> Vec<NewMessage> {
    vec![
        message(1, "ci@example.com", "deploy finished", "run succeeded"),
        message(2, "boss@example.com", "quarterly plan", "please review"),
        reply_to(message(3, "peer@example.com", "Re: quarterly plan", "sounds good"), 2),
        message(4, "news@example.com", "weekly digest", "digest content"),
        message(5, "shop@example.com", "your order", "thanks"),
    ]
}

fn seeded(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store.upsert_messages(&corpus()).unwrap();
    store.rebuild_threads().unwrap();
    store
}

/// A twin store, same messages and rules, classified in one whole-store
/// pass — the state any scoped route has to agree with.
fn twin(name: &str, ruleset: &RuleSet, prepare: impl FnOnce(&mut EmailStore)) -> EmailStore {
    let mut store = seeded(name);
    prepare(&mut store);
    store.rebuild_threads().unwrap();
    let outcomes = classify_store(&store, ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    store
}

const FLAG_RULES: &str = "from:ci@example.com -> file CI, tag ci\n\
                          is:flagged -> tag starred\n\
                          not from:ci@example.com \"digest\" -> file Newsletters\n";

#[test]
fn writers_queue_the_messages_they_change() {
    let mut store = seeded("queue-writers");
    // Ingest and the threading pass that follows it both queue work.
    assert!(!store.take_reclassify_queue().unwrap().is_empty());
    assert!(store.take_reclassify_queue().unwrap().is_empty(), "draining empties the queue");

    store.set_message_flags(&[2], Some(true), None, None).unwrap();
    assert_eq!(store.take_reclassify_queue().unwrap(), vec![2]);

    store.toggle_message_flagged(&[3, 4]).unwrap();
    assert_eq!(store.take_reclassify_queue().unwrap(), vec![3, 4]);
}

#[test]
fn a_flag_change_reclassifies_only_that_message() {
    let ruleset = rules(FLAG_RULES);
    let mut store = seeded("delta-flag");
    let outcomes = classify_store(&store, &ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    store.take_reclassify_queue().unwrap();
    let before = derived_state(&store);

    store.toggle_message_flagged(&[5]).unwrap();
    let changed = store.take_reclassify_queue().unwrap();
    assert_eq!(changed, vec![5], "only the toggled message is queued");

    let (outcomes, domain) = classify_changed(&store, &ruleset, NOW, &changed).unwrap();
    assert_eq!(domain, vec![5], "no thread: rule, so the domain is the change itself");
    store.apply_outcomes_within(&outcomes, Some(&domain)).unwrap();

    let after = derived_state(&store);
    assert_eq!(after[&5].0, ["starred"], "the flagged message picked up its tag");
    for id in [1, 2, 3, 4] {
        assert_eq!(before[&id], after[&id], "message {id} was not touched");
    }
    assert_eq!(
        after,
        derived_state(&twin("delta-flag-twin", &ruleset, |s| {
            s.toggle_message_flagged(&[5]).unwrap()
        })),
        "delta result diverged from a whole-store pass"
    );
}

#[test]
fn a_delta_widens_to_the_thread_when_rules_scope_by_thread() {
    // Message 2 changes; the rule that reads it fires on message 3, so the
    // delta has to carry the whole thread or 3 keeps stale state.
    let ruleset = rules(
        "from:peer@example.com thread:is:flagged -> tag hot-thread\n\
         from:ci@example.com -> file CI\n",
    );
    let mut store = seeded("delta-thread");
    let outcomes = classify_store(&store, &ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    store.take_reclassify_queue().unwrap();
    assert!(derived_state(&store)[&3].0.is_empty(), "nothing flagged yet");

    store.toggle_message_flagged(&[2]).unwrap();
    let changed = store.take_reclassify_queue().unwrap();
    let (outcomes, domain) = classify_changed(&store, &ruleset, NOW, &changed).unwrap();
    assert!(domain.contains(&3), "the thread mate joined the domain");
    store.apply_outcomes_within(&outcomes, Some(&domain)).unwrap();

    assert_eq!(derived_state(&store)[&3].0, ["hot-thread"]);
    assert_eq!(
        derived_state(&store),
        derived_state(&twin("delta-thread-twin", &ruleset, |s| {
            s.toggle_message_flagged(&[2]).unwrap()
        })),
        "delta result diverged from a whole-store pass"
    );
}

#[test]
fn chunked_pass_matches_a_single_pass_at_every_chunk_size() {
    let ruleset = rules(
        "from:ci@example.com -> file CI, tag ci\n\
         from:peer@example.com thread:from:boss@example.com -> tag boss-thread\n\
         not from:ci@example.com \"digest\" -> file Newsletters\n",
    );
    let expected = derived_state(&twin("chunk-twin", &ruleset, |_| {}));

    // 1 forces a chunk per thread; 100 puts the whole store in one.
    for size in [1, 2, 3, 100] {
        let mut store = seeded(&format!("chunked-{size}"));
        classify_store_chunked(&mut store, &ruleset, NOW, &[], size, &mut |_, _| {}).unwrap();
        assert_eq!(
            derived_state(&store),
            expected,
            "chunk size {size} diverged from a single whole-store pass"
        );
    }
}

#[test]
fn chunks_start_at_the_priority_rows_and_never_split_a_thread() {
    let store = seeded("chunk-order");
    // Message 5 is oldest, so date order would put it last; naming it as a
    // priority row moves its thread to the front.
    let chunks = store.classification_chunks(&[5], 2).unwrap();
    assert_eq!(chunks[0][0], 5, "the priority row's thread leads the pass");
    assert_eq!(
        store.classification_chunks(&[5], 1).unwrap()[0],
        vec![5],
        "at one message a chunk, the priority row is the whole first chunk"
    );

    let flat: Vec<i64> = chunks.iter().flatten().copied().collect();
    let mut sorted = flat.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, vec![1, 2, 3, 4, 5], "every message is covered exactly once");

    // Messages 2 and 3 are one thread and must land in the same chunk even
    // though the chunk size would otherwise cut between them.
    let chunk_of = |id: i64| chunks.iter().position(|c| c.contains(&id)).unwrap();
    assert_eq!(chunk_of(2), chunk_of(3), "a thread is never split across chunks");
}

#[test]
fn a_scoped_apply_leaves_the_rest_of_the_corpus_alone() {
    // The delta's outcomes say nothing about messages 1..4. Applying them
    // store-wide would strip those; scoped to message 5 it must not.
    let ruleset = rules(FLAG_RULES);
    let mut store = seeded("scoped-apply");
    let outcomes = classify_store(&store, &ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    let before = derived_state(&store);
    assert_eq!(before[&1].0, ["ci"], "the corpus starts classified");

    let (outcomes, domain) = classify_changed(&store, &ruleset, NOW, &[5]).unwrap();
    store.apply_outcomes_within(&outcomes, Some(&domain)).unwrap();

    let after = derived_state(&store);
    assert_eq!(after[&1], before[&1], "an unrelated message kept its derived state");
    assert_eq!(after[&4], before[&4], "so did the newsletter's placement");
}

#[test]
fn a_scoped_apply_resets_uncovered_domain_messages_to_their_server_folder() {
    let ruleset = rules(FLAG_RULES);
    let mut store = seeded("scoped-default");
    let outcomes = classify_store(&store, &ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    let before = derived_state(&store);
    assert_eq!(before[&1], (vec!["ci".to_string()], vec!["CI".to_string(), "INBOX".to_string()]));

    // Message 1 moved on the server and no outcome covers it any more;
    // message 4 is in the domain too, also uncovered.
    store
        .raw_connection()
        .execute("UPDATE messages SET imap_folder = 'Archive' WHERE id = 1", [])
        .unwrap();
    store.apply_outcomes_within(&[], Some(&[1, 4])).unwrap();

    let after = derived_state(&store);
    assert_eq!(after[&1], (vec![], vec!["Archive".to_string()]), "tag and filing dropped");
    assert_eq!(after[&4], (vec![], vec!["INBOX".to_string()]), "newsletter filing dropped");
    for id in [2, 3, 5] {
        assert_eq!(after[&id], before[&id], "message {id} is outside the domain");
    }
}
