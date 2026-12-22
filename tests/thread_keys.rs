//! `thread <key>`: rules that join messages into one thread by a key they
//! read out of the mail, whatever the headers say.

use std::collections::HashMap;

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query::refresh_thread_keys;
use inboxctl::rules::rules_engine::eval::{classify_all, MessageFacts};
use inboxctl::rules::rules_engine::parse::{parse_rule, parse_rules_str};
use inboxctl::rules::rules_engine::RuleSet;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_000_000;

const PARCEL: &str = "620999672901780434577431";

/// The parcel number with the carrier's name in the first letter, bare in
/// the ones after it.
const PARCEL_RULES: &str = "from:inpost.pl body:/(?:Inpost )?(?<n>\\d{24})/ -> thread inpost:${n}\n";

// ---- parser ----

#[test]
fn a_thread_rule_may_read_what_a_message_says() {
    for line in [
        "from:inpost.pl body:/(?<n>\\d{24})/ -> thread inpost:${n}",
        "list-id:rust-users size>5k -> thread lists:${subject}",
        "has:attachment date>2025-01-01 -> thread quarterly, tag q",
    ] {
        assert!(parse_rule(line).is_ok(), "{line}");
    }
}

/// A key read from flags would regroup the mail as it is read, and a key
/// read from threads would loop.
#[test]
fn a_thread_rule_may_not_read_state() {
    for (line, term) in [
        ("is:unread -> thread x", "is:"),
        ("thread:from:boss@example.com -> thread x", "thread:"),
        ("thread_id:4 -> thread x", "thread_id:"),
        ("flag:1 -> thread x", "flag:"),
        ("from:a -(is:flagged) -> thread x", "is:"),
    ] {
        let error = parse_rule(line).expect_err(line);
        assert!(error.msg.contains(&format!("`{term}`")), "{line}: {}", error.msg);
    }
    // The same terms are fine on a rule that chooses no key.
    assert!(parse_rule("is:unread -> file Unread").is_ok());
}

/// The reader tags or files mail to say which thread it belongs to.
#[test]
fn a_thread_rule_may_read_tags_and_folders() {
    assert!(parse_rule("tag:trip -> thread trip").is_ok());
    assert!(parse_rule("in:Travel/Japan -> thread japan").is_ok());
}

#[test]
fn a_thread_rule_may_read_the_clock() {
    assert!(parse_rule("age<7d from:inpost.pl -> thread recent").is_ok());
    assert!(parse_rule("date:today -> thread today").is_ok());
}

#[test]
fn a_thread_key_names_only_captures_the_rule_has() {
    assert!(parse_rule("from:inpost.pl -> thread inpost:${n}").is_err());
}

// ---- evaluation ----

fn facts(from: &str, body: &str) -> MessageFacts {
    MessageFacts {
        from_addr: from.into(),
        body_text: body.into(),
        server_folder: "INBOX".into(),
        date: NOW - 60,
        ..MessageFacts::default()
    }
}

fn keys_of(rules: &RuleSet, corpus: &[(i64, MessageFacts)]) -> HashMap<i64, Vec<String>> {
    classify_all(rules, corpus, NOW)
        .into_iter()
        .map(|(id, outcome)| (id, outcome.thread_keys.into_iter().collect()))
        .collect()
}

#[test]
fn differently_worded_messages_choose_the_same_key() {
    let rules = parse_rules_str(PARCEL_RULES).unwrap();
    let corpus = vec![
        (1, facts("info@inpost.pl", &format!("Przesyłka w drodze: Inpost {PARCEL}"))),
        (2, facts("info@inpost.pl", &format!("Paczka {PARCEL} czeka w paczkomacie"))),
        (3, facts("shop@example.com", &format!("Order shipped: {PARCEL}"))),
    ];
    let keys = keys_of(&rules, &corpus);
    let expected = vec![format!("inpost:{PARCEL}")];
    assert_eq!(keys[&1], expected);
    assert_eq!(keys[&2], expected);
    assert!(keys[&3].is_empty(), "the rule is scoped to one sender");
}

/// A key made of its literal text alone would join every message the rule
/// matched into one thread.
#[test]
fn a_key_whose_capture_is_empty_is_not_chosen() {
    let rules = parse_rules_str(
        "from:inpost.pl (body:/Inpost (?<n>\\d{24})/ or subject:parcel) -> thread inpost:${n}\n",
    )
    .unwrap();
    let mut by_subject = facts("info@inpost.pl", "no number here");
    by_subject.subject = "Your parcel".into();
    let keys = keys_of(&rules, &[(1, by_subject)]);
    assert!(keys[&1].is_empty(), "{:?}", keys[&1]);
}

// ---- store ----

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-thread-keys-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str, body: &str) -> NewMessage {
    let msgid = format!("<{uid}@test>");
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(msgid.clone()),
        date: NOW + uid as i64,
        from_name: None,
        from_addr: from.into(),
        to_addrs: String::new(),
        cc_addrs: String::new(),
        subject: format!("msg {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 100,
        headers: vec![("message-id".into(), "Message-ID".into(), msgid)],
        body: body.as_bytes().to_vec(),
        body_text: body.into(),
        attachments: vec![],
    }
}

/// Thread id per IMAP uid.
fn threads(store: &EmailStore) -> HashMap<u32, i64> {
    let mut stmt = store
        .raw_connection()
        .prepare("SELECT imap_uid, COALESCE(thread_id, id) FROM messages")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn apply(store: &mut EmailStore, rules: &RuleSet) {
    apply_at(store, rules, NOW);
}

fn apply_at(store: &mut EmailStore, rules: &RuleSet, now: i64) {
    refresh_thread_keys(store, rules, now).expect("keys");
    store.ensure_threads().expect("threads");
}

#[test]
fn messages_sharing_a_key_share_a_thread() {
    let mut store = temp_store("share");
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Przesyłka w drodze: Inpost {PARCEL}")),
            message(2, "info@inpost.pl", &format!("Paczka {PARCEL} czeka")),
            message(3, "info@inpost.pl", "Paczka 111111111111111111111111 czeka"),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();
    let before = threads(&store);
    assert_ne!(before[&1], before[&2], "nothing in the headers joins them");

    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    let after = threads(&store);
    assert_eq!(after[&1], after[&2]);
    assert_ne!(after[&1], after[&3], "another parcel stays apart");
}

#[test]
fn a_message_arriving_later_joins_the_keyed_thread() {
    let mut store = temp_store("later");
    let rules = parse_rules_str(PARCEL_RULES).unwrap();
    store
        .upsert_messages(&[message(1, "info@inpost.pl", &format!("Inpost {PARCEL}"))])
        .unwrap();
    apply(&mut store, &rules);

    store
        .upsert_messages(&[message(2, "info@inpost.pl", &format!("Odebrano {PARCEL}"))])
        .unwrap();
    // What a sync does before the rules see the new mail.
    store.rebuild_threads().unwrap();
    apply(&mut store, &rules);
    let after = threads(&store);
    assert_eq!(after[&1], after[&2]);
}

#[test]
fn removing_the_rule_splits_the_thread_again() {
    let mut store = temp_store("split");
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            message(2, "info@inpost.pl", &format!("Paczka {PARCEL}")),
        ])
        .unwrap();
    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    assert_eq!(threads(&store)[&1], threads(&store)[&2]);

    apply(&mut store, &parse_rules_str("from:inpost.pl -> tag parcel\n").unwrap());
    assert_ne!(threads(&store)[&1], threads(&store)[&2]);
}

/// Regrouping changes what a `thread:` term sees of a message, so the rows
/// that moved go to the reclassification queue.
#[test]
fn regrouped_messages_are_reclassified() {
    let mut store = temp_store("requeue");
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            message(2, "info@inpost.pl", &format!("Paczka {PARCEL}")),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();
    store.take_reclassify_queue().unwrap();

    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    assert!(!store.take_reclassify_queue().unwrap().is_empty());
}

/// A changed rule looks at the whole store, which runs through SQL
/// narrowing and several rounds of facts instead of one.
#[test]
fn a_store_larger_than_one_round_is_keyed_throughout() {
    let mut store = temp_store("large");
    let mut mail: Vec<NewMessage> =
        (1..=4_500).map(|uid| message(uid, "news@example.com", "nothing to see")).collect();
    mail[0] = message(1, "info@inpost.pl", &format!("Inpost {PARCEL}"));
    mail[4_499] = message(4_500, "info@inpost.pl", &format!("Paczka {PARCEL}"));
    store.upsert_messages(&mail).unwrap();
    store.rebuild_threads().unwrap();

    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    let after = threads(&store);
    assert_eq!(after[&1], after[&4_500]);
    assert_ne!(after[&1], after[&2]);
}

fn reply(uid: u32, to: u32, from: &str, body: &str) -> NewMessage {
    let mut reply = message(uid, from, body);
    let parent = format!("<{to}@test>");
    reply.in_reply_to = Some(parent.clone());
    reply.headers.push(("in-reply-to".into(), "In-Reply-To".into(), parent.clone()));
    reply.headers.push(("references".into(), "References".into(), parent));
    reply
}

/// Two conversations whose replies carry the same number stay two
/// threads: the headers already say where each reply belongs.
#[test]
fn a_key_does_not_join_threads_the_headers_keep_apart() {
    let mut store = temp_store("header-threads");
    let rules = parse_rules_str("body:/(?<n>\\d{24})/ -> thread inpost:${n}\n").unwrap();
    store
        .upsert_messages(&[
            message(1, "notifications@github.com", "pull request one"),
            reply(2, 1, "notifications@github.com", &format!("badge {PARCEL}")),
            message(3, "notifications@github.com", "pull request two"),
            reply(4, 3, "notifications@github.com", &format!("badge {PARCEL}")),
            message(5, "notifications@github.com", &format!("pull request three, badge {PARCEL}")),
            reply(6, 5, "notifications@github.com", "a comment"),
        ])
        .unwrap();
    apply(&mut store, &rules);
    let after = threads(&store);
    assert_eq!(after[&1], after[&2]);
    assert_eq!(after[&3], after[&4]);
    assert_eq!(after[&5], after[&6]);
    assert_ne!(after[&1], after[&3]);
    assert_ne!(after[&1], after[&5]);
    assert_ne!(after[&3], after[&5]);
}

/// A reply whose parent never reached the store still has its headers'
/// thread, so a key leaves it alone too.
#[test]
fn a_key_skips_a_reply_whose_parent_is_missing() {
    let mut store = temp_store("orphan-reply");
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            reply(2, 99, "info@inpost.pl", &format!("Paczka {PARCEL}")),
            message(3, "info@inpost.pl", &format!("Odebrano {PARCEL}")),
        ])
        .unwrap();
    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    let after = threads(&store);
    assert_eq!(after[&1], after[&3]);
    assert_ne!(after[&1], after[&2]);
}

fn uid_ids(store: &EmailStore) -> HashMap<u32, i64> {
    let mut stmt = store.raw_connection().prepare("SELECT imap_uid, id FROM messages").unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

/// Tagging a message by hand puts it in the tagged thread, and taking the
/// tag off takes it out again.
#[test]
fn a_manual_tag_joins_and_leaves_a_thread() {
    let mut store = temp_store("manual-tag");
    let rules = parse_rules_str("tag:trip -> thread trip\n").unwrap();
    store
        .upsert_messages(&[
            message(1, "airline@example.com", "boarding pass"),
            message(2, "hotel@example.com", "booking confirmed"),
            message(3, "news@example.com", "weekly digest"),
        ])
        .unwrap();
    apply(&mut store, &rules);
    store.take_reclassify_queue().unwrap();
    let ids = uid_ids(&store);
    let trip = ["trip".to_string()];

    store.set_manual_tags(ids[&1], &trip, &[]).unwrap();
    store.set_manual_tags(ids[&2], &trip, &[]).unwrap();
    apply(&mut store, &rules);
    store.take_reclassify_queue().unwrap();
    let joined = threads(&store);
    assert_eq!(joined[&1], joined[&2]);
    assert_ne!(joined[&1], joined[&3]);

    store.set_manual_tags(ids[&2], &[], &trip).unwrap();
    apply(&mut store, &rules);
    let left = threads(&store);
    assert_ne!(left[&1], left[&2]);
}

/// Key rules run before the rest, so a tag another rule applies never
/// reaches them. Otherwise a key could hang on a `thread:` rule, which
/// hangs on the key.
#[test]
fn a_tag_another_rule_applies_chooses_no_key() {
    let mut store = temp_store("derived-tag");
    let rules = parse_rules_str("from:inpost.pl -> tag parcel\ntag:parcel -> thread parcel\n").unwrap();
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", "one"),
            message(2, "info@inpost.pl", "two"),
        ])
        .unwrap();
    apply(&mut store, &rules);
    let after = threads(&store);
    assert_ne!(after[&1], after[&2]);
}

/// `in:` reads the server folder the message sits in.
#[test]
fn a_server_folder_chooses_a_key() {
    let mut store = temp_store("folder");
    let mut filed = message(2, "hotel@example.com", "booking confirmed");
    filed.imap_folder = "Travel".into();
    let mut other = message(3, "airline@example.com", "boarding pass");
    other.imap_folder = "Travel".into();
    store
        .upsert_messages(&[message(1, "news@example.com", "digest"), filed, other])
        .unwrap();
    apply(&mut store, &parse_rules_str("in:Travel -> thread travel\n").unwrap());
    let after = threads(&store);
    assert_eq!(after[&2], after[&3]);
    assert_ne!(after[&1], after[&2]);
}

const DAY: i64 = 86_400;

/// `age` keeps a key rule to recent mail: older mail with the same number
/// stays in its own thread.
#[test]
fn age_keeps_a_key_rule_to_recent_mail() {
    let mut store = temp_store("age");
    let mut old = message(1, "info@inpost.pl", &format!("Inpost {PARCEL}"));
    old.date = NOW - 30 * DAY;
    store
        .upsert_messages(&[
            old,
            message(2, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            message(3, "info@inpost.pl", &format!("Paczka {PARCEL}")),
        ])
        .unwrap();
    let rules = format!("age<7d {PARCEL_RULES}");
    apply(&mut store, &parse_rules_str(&rules).unwrap());
    let after = threads(&store);
    assert_eq!(after[&2], after[&3]);
    assert_ne!(after[&1], after[&2], "a month-old message is past `age<7d`");
}

/// `age` is judged when the rules first look at a message. Looking again
/// later, because a tag changed, keeps that answer, so a thread does not
/// fall apart as its mail ages.
#[test]
fn a_key_chosen_for_recent_mail_outlasts_its_age() {
    let mut store = temp_store("age-lasts");
    let rules = parse_rules_str("tag:trip age<7d -> thread trip\n").unwrap();
    store
        .upsert_messages(&[
            message(1, "airline@example.com", "boarding pass"),
            message(2, "hotel@example.com", "booking confirmed"),
        ])
        .unwrap();
    let ids = uid_ids(&store);
    let trip = ["trip".to_string()];
    store.set_manual_tags(ids[&1], &trip, &[]).unwrap();
    store.set_manual_tags(ids[&2], &trip, &[]).unwrap();
    apply(&mut store, &rules);
    store.take_reclassify_queue().unwrap();
    assert_eq!(threads(&store)[&1], threads(&store)[&2]);

    // A month on, another tag queues message 2 for a second look.
    store.set_manual_tags(ids[&2], &["paid".to_string()], &[]).unwrap();
    apply_at(&mut store, &rules, NOW + 30 * DAY);
    assert_eq!(threads(&store)[&1], threads(&store)[&2]);
}

/// Saving a rule judges every message against that moment.
#[test]
fn a_changed_rule_judges_age_from_the_save() {
    let mut store = temp_store("age-save");
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            message(2, "info@inpost.pl", &format!("Paczka {PARCEL}")),
        ])
        .unwrap();
    let later = NOW + 30 * DAY;
    apply_at(&mut store, &parse_rules_str(&format!("age<7d {PARCEL_RULES}")).unwrap(), later);
    assert_ne!(threads(&store)[&1], threads(&store)[&2], "both are a month old by then");
}

/// A store keyed before `scanned_at` existed gains the column on open and
/// keeps threading.
#[test]
fn a_store_keyed_by_an_earlier_version_opens_and_keys() {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-thread-keys-{}-old-scan.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let store = EmailStore::open(&path).unwrap();
        store
            .raw_connection()
            .execute_batch(
                "DROP TABLE thread_key_scan;
                 CREATE TABLE thread_key_scan (
                     message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE
                 );",
            )
            .unwrap();
    }
    let mut store = EmailStore::open(&path).unwrap();
    store
        .upsert_messages(&[
            message(1, "info@inpost.pl", &format!("Inpost {PARCEL}")),
            message(2, "info@inpost.pl", &format!("Paczka {PARCEL}")),
        ])
        .unwrap();
    apply(&mut store, &parse_rules_str(PARCEL_RULES).unwrap());
    assert_eq!(threads(&store)[&1], threads(&store)[&2]);
}
