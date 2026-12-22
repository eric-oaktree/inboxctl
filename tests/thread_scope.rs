//! Thread scope: `thread:<term>` parsing, round-based cross-message
//! evaluation, corpus search, and thread-id rebuilding in the store.

use std::collections::BTreeSet;

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::eval::{classify_all, CompiledPred, MessageFacts};
use inboxctl::rules::rules_engine::parse::{parse_query, parse_rules_str};
use inboxctl::rules::rules_engine::{Lists, Pred};
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_000_000;

// ---- parser ----

#[test]
fn thread_with_nested_term_is_scope() {
    assert_eq!(
        parse_query("thread:has:attachment").unwrap(),
        Pred::ThreadScope(Box::new(Pred::HasAttachment))
    );
    assert_eq!(
        parse_query("thread:tag:ignore").unwrap(),
        Pred::ThreadScope(Box::new(Pred::HasTag("ignore".into())))
    );
    assert!(matches!(
        parse_query("thread:from:boss@example.com").unwrap(),
        Pred::ThreadScope(_)
    ));
}

#[test]
fn thread_with_plain_value_is_header_search() {
    assert_eq!(
        parse_query("thread:foo").unwrap(),
        Pred::FieldGlob { field: "thread".into(), pattern: "foo".into() }
    );
}

#[test]
fn thread_cannot_nest() {
    let err = parse_query("thread:thread:tag:x").unwrap_err();
    assert!(err.msg.contains("nest"), "got: {}", err.msg);
}

// ---- evaluation ----

fn facts(thread_id: i64, from: &str, subject: &str) -> MessageFacts {
    MessageFacts {
        from_addr: from.into(),
        subject: subject.into(),
        server_folder: "INBOX".into(),
        date: NOW - 60,
        thread_id,
        ..MessageFacts::default()
    }
}

#[test]
fn mute_thread_rule_hits_all_thread_members() {
    let rules = parse_rules_str("is:unread thread:tag:ignore -> mark read, file Muted\n").unwrap();
    let mut muted_root = facts(1, "noisy@example.com", "muted thread");
    // Manual tag on one message of thread 1.
    muted_root.tags = BTreeSet::from(["ignore".to_string()]);
    let corpus = vec![
        (10, muted_root),
        (11, facts(1, "other@example.com", "Re: muted thread")),
        (20, facts(2, "third@example.com", "unrelated")),
    ];

    let outcomes = classify_all(&rules, &corpus, NOW);
    let by_id = |id: i64| &outcomes.iter().find(|(i, _)| *i == id).unwrap().1;
    assert!(by_id(10).placements.contains("Muted"));
    assert!(by_id(11).placements.contains("Muted"), "sibling must be muted too");
    assert!(!by_id(20).placements.contains("Muted"));
    assert_eq!(by_id(20).fired, 0);
}

#[test]
fn cross_message_chaining_needs_a_second_round_and_gets_it() {
    // Rule 1 tags message 10; rule 2 fires for its sibling via thread truth
    // refrozen between rounds.
    let rules = parse_rules_str(
        "thread:tag:ci -> file CI/All\n\
         from:ci@builds.example.com -> tag ci\n",
    )
    .unwrap();
    let corpus = vec![
        (10, facts(1, "ci@builds.example.com", "build ok")),
        (11, facts(1, "human@example.com", "Re: build ok")),
        (20, facts(2, "human@example.com", "lunch?")),
    ];
    let outcomes = classify_all(&rules, &corpus, NOW);
    let by_id = |id: i64| &outcomes.iter().find(|(i, _)| *i == id).unwrap().1;
    assert!(by_id(10).placements.contains("CI/All"));
    assert!(by_id(11).placements.contains("CI/All"), "sibling via round 2");
    assert!(!by_id(20).placements.contains("CI/All"));
}

#[test]
fn negated_thread_predicate_reads_frozen_snapshot() {
    // -thread:tag:done is true in round 1 (nothing tagged yet), so the rule
    // fires and stays fired even though round 2 would see the tag.
    let rules = parse_rules_str(
        "-thread:tag:done -> file Pending\n\
         from:a@example.com -> tag done\n",
    )
    .unwrap();
    let corpus = vec![(10, facts(1, "a@example.com", "x"))];
    let outcomes = classify_all(&rules, &corpus, NOW);
    assert!(outcomes[0].1.placements.contains("Pending"), "fired rules never un-fire");
    assert!(outcomes[0].1.tags.contains("done"));
}

#[test]
fn corpus_search_returns_whole_threads() {
    let mut with_attachment = facts(1, "a@example.com", "report");
    with_attachment.has_attachment = true;
    let corpus = vec![
        (10, with_attachment),
        (11, facts(1, "b@example.com", "Re: report")),
        (20, facts(2, "c@example.com", "no files here")),
    ];
    let pred = CompiledPred::compile(&parse_query("thread:has:attachment").unwrap(), &Lists::default());
    let mut hits = pred.matches_corpus(&corpus, NOW);
    hits.sort();
    assert_eq!(hits, vec![10, 11], "both thread members, not just the carrier");
}

// ---- store ----

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-thread-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, msgid: &str, references: Option<&str>) -> NewMessage {
    let mut headers = vec![(
        "message-id".to_string(),
        "Message-ID".to_string(),
        format!("<{msgid}>"),
    )];
    if let Some(refs) = references {
        headers.push(("references".into(), "References".into(), refs.to_string()));
    }
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{msgid}>")),
        date: NOW + uid as i64,
        from_name: None,
        from_addr: "a@example.com".into(),
        to_addrs: String::new(),
        cc_addrs: String::new(),
        subject: format!("msg {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 100,
        headers,
        body: vec![],
        body_text: String::new(),
        attachments: vec![],
    }
}

#[test]
fn rebuild_threads_groups_by_references() {
    let mut store = temp_store("groups");
    store
        .upsert_messages(&[
            message(1, "root@test", None),
            message(2, "reply@test", Some("<root@test>")),
            message(3, "lone@test", None),
            // Deep reply referencing only the middle message.
            message(4, "deep@test", Some("<reply@test> <root@test>")),
        ])
        .unwrap();
    let threads = store.rebuild_threads().unwrap();
    assert_eq!(threads, 2);

    let facts = store.load_facts().unwrap();
    let tid = |subject: &str| {
        facts
            .iter()
            .find(|(_, f)| f.subject == subject)
            .map(|(_, f)| f.thread_id)
            .unwrap()
    };
    assert_eq!(tid("msg 1"), tid("msg 2"));
    assert_eq!(tid("msg 1"), tid("msg 4"));
    assert_ne!(tid("msg 1"), tid("msg 3"));

    // Idempotent.
    assert_eq!(store.rebuild_threads().unwrap(), 2);
}

#[test]
fn rebuild_threads_repairs_drift_and_writes_only_changes() {
    let mut store = temp_store("drift");
    store
        .upsert_messages(&[
            message(1, "root@test", None),
            message(2, "reply@test", Some("<root@test>")),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();

    // Drift: as if a crash left one thread id wrong.
    store
        .raw_connection()
        .execute("UPDATE messages SET thread_id = 999 WHERE id = 2", [])
        .unwrap();
    let threads = store.rebuild_threads().unwrap();
    assert_eq!(threads, 1, "both messages form one thread");

    let facts = store.load_facts().unwrap();
    let tids: Vec<i64> = facts.iter().map(|(_, f)| f.thread_id).collect();
    assert_eq!(tids[0], tids[1], "drifted id repaired: {tids:?}");

    // A later reply joins the thread: only that message's id changes.
    store
        .upsert_messages(&[message(3, "late@test", Some("<root@test>"))])
        .unwrap();
    let before: Vec<(i64, Option<i64>)> = store
        .raw_connection()
        .prepare("SELECT id, thread_id FROM messages ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(store.rebuild_threads().unwrap(), 1);
    let after: Vec<(i64, Option<i64>)> = store
        .raw_connection()
        .prepare("SELECT id, thread_id FROM messages ORDER BY id")
        .unwrap()
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    for (i, (b, a)) in before.iter().zip(&after).enumerate() {
        if i != 2 {
            assert_eq!(b, a, "message {} untouched by the late reply", i + 1);
        }
    }
    assert_eq!(after[2].1, Some(after[0].1.unwrap()), "late reply threaded");
}

#[test]
fn idempotent_rebuild_commits_nothing() {
    let mut store = temp_store("write-free");
    store
        .upsert_messages(&[
            message(1, "root@test", None),
            message(2, "reply@test", Some("<root@test>")),
            message(3, "lone@test", None),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();

    // A second connection observes whether the store's file was written:
    // `PRAGMA data_version` moves only when another connection commits.
    let path = std::env::temp_dir().join(format!(
        "inboxctl-thread-{}-{}.db",
        std::process::id(),
        "write-free"
    ));
    let watcher = EmailStore::open(&path).unwrap();
    let count = watcher
        .raw_connection()
        .query_row("SELECT COUNT(*) FROM messages", [], |r| r.get::<_, i64>(0))
        .unwrap();
    assert_eq!(count, 3, "watcher sees the same store");
    let version = |store: &EmailStore| -> i64 {
        store
            .raw_connection()
            .query_row("PRAGMA data_version", [], |r| r.get(0))
            .unwrap()
    };
    let before = version(&watcher);
    store.rebuild_threads().unwrap();
    assert_eq!(version(&watcher), before, "no-op rebuild wrote nothing");
}

#[test]
fn listed_rows_carry_their_thread_across_every_list_view() {
    let mut store = temp_store("listed");
    store
        .upsert_messages(&[
            message(1, "root@test", None),
            message(2, "reply@test", Some("<root@test>")),
            message(3, "lone@test", None),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();

    let threads_of = |rows: &[inboxctl::store::ListedRow]| {
        rows.iter()
            .map(|row| (row.subject.clone(), row.thread_id))
            .collect::<std::collections::BTreeMap<_, _>>()
    };
    // Every list path must agree: the reply shares the root's thread and the
    // unrelated message has one of its own.
    for rows in [
        store.list_recent(10).unwrap(),
        store.list_account("1", 10).unwrap(),
        store.list_account_folder("1", "INBOX", 10).unwrap(),
    ] {
        let threads = threads_of(&rows);
        assert_eq!(threads.len(), 3);
        assert_eq!(threads["msg 1"], threads["msg 2"]);
        assert_ne!(threads["msg 1"], threads["msg 3"]);
    }

    let root = store
        .list_recent(10)
        .unwrap()
        .into_iter()
        .find(|row| row.subject == "msg 1")
        .unwrap();
    store.set_manual_tags(root.id, &["work".to_string()], &[]).unwrap();
    let tagged = store.list_tag("work", 10).unwrap();
    assert_eq!(tagged.len(), 1);
    assert_eq!(tagged[0].thread_id, root.thread_id);
}

// ---- reply links ----

#[test]
fn prose_after_an_in_reply_to_id_does_not_merge_unrelated_threads() {
    let mut store = temp_store("prose");
    // Rmail writes the answered id followed by a sentence; every word in it
    // used to count as a message id, so two threads sharing "message" or
    // "from" collapsed into one.
    let rmail = |uid: u32, msgid: &str, answers: &str| {
        let mut message = message(uid, msgid, None);
        message.headers.push((
            "in-reply-to".into(),
            "In-Reply-To".into(),
            format!("<{answers}> (message from Eli Zaretskii on Sun, 10 Aug 2026 12:46:11 +0300)"),
        ));
        message
    };
    store
        .upsert_messages(&[
            message(1, "hermes-root@test", None),
            rmail(2, "hermes-reply@test", "hermes-root@test"),
            message(3, "copyright-root@test", None),
            rmail(4, "copyright-reply@test", "copyright-root@test"),
        ])
        .unwrap();
    assert_eq!(store.rebuild_threads().unwrap(), 2);

    let rows = store.list_recent(10).unwrap();
    let thread = |subject: &str| {
        rows.iter().find(|row| row.subject == subject).unwrap().thread_id
    };
    assert_eq!(thread("msg 1"), thread("msg 2"));
    assert_eq!(thread("msg 3"), thread("msg 4"));
    assert_ne!(thread("msg 1"), thread("msg 3"));
}

#[test]
fn a_reply_points_at_the_message_it_answers() {
    let mut store = temp_store("parents");
    store
        .upsert_messages(&[
            message(1, "root@test", None),
            message(2, "reply@test", Some("<root@test>")),
            // Answers the reply, naming the whole chain in References.
            message(3, "deep@test", Some("<root@test> <reply@test>")),
            // Answers a message this store never received.
            message(4, "orphan@test", Some("<elsewhere@test>")),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();

    let rows = store.list_recent(10).unwrap();
    let row = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap();
    assert_eq!(row("msg 2").parent_id, row("msg 1").id);
    assert_eq!(row("msg 3").parent_id, row("msg 2").id);
    assert_eq!(row("msg 1").parent_id, 0, "the opening message answers nothing");
    assert_eq!(row("msg 4").parent_id, 0, "an absent parent is no parent");
}

#[test]
fn message_ids_are_read_from_angle_brackets_and_bare_addresses() {
    use inboxctl::store::message_id_tokens;
    assert_eq!(
        message_id_tokens("<a@host> (message from Someone on Mon, 1 Jan 2026)"),
        vec!["a@host".to_string()]
    );
    assert_eq!(
        message_id_tokens("<a@host>\n\t<b@host>, <c@host>"),
        vec!["a@host".to_string(), "b@host".to_string(), "c@host".to_string()]
    );
    // No brackets at all: fall back to the tokens that look like ids.
    assert_eq!(message_id_tokens("a@host"), vec!["a@host".to_string()]);
    assert!(message_id_tokens("(no message id here)").is_empty());
}
