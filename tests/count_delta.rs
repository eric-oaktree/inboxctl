//! A write moves the sidebar counters by the difference between the touched
//! messages' contributions before and after it. Adding that difference to a
//! whole-store count taken before the write has to land on the count a
//! whole-store read gives after it — otherwise the tree drifts from the
//! store with every mark.

use inboxctl::rules::badge::{BadgeRules, CountDelta, FolderCounts};
use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query::{classify_changed, classify_store};
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_100_000;

const RULES: &str = "is:unread -in:INBOX -> file Unread, count folder:Unread\n\
                     in:INBOX is:unread -> count folder\n\
                     is:flagged -> count folder:Flagged\n";

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-test-countdelta-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, folder: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: folder.into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: NOW - 3_600 - uid as i64,
        from_name: None,
        from_addr: "someone@example.com".into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: format!("message {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 100,
        headers: vec![("message-id".into(), "Message-Id".into(), format!("<{uid}@test>"))],
        body: b"raw".to_vec(),
        body_text: "body".into(),
        attachments: vec![],
    }
}

/// A store with every message read and classified.
fn seeded(name: &str) -> (EmailStore, BadgeRules, inboxctl::rules::rules_engine::RuleSet) {
    let mut store = temp_store(name);
    store
        .upsert_messages(&[message(1, "INBOX"), message(2, "INBOX"), message(3, "Archive")])
        .unwrap();
    store.rebuild_threads().unwrap();
    store.set_message_flags(&[1, 2, 3], Some(true), None, None).unwrap();
    let ruleset = parse_rules_str(RULES).expect("rules parse");
    let outcomes = classify_store(&store, &ruleset, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    store.take_reclassify_queue().unwrap();
    (store, BadgeRules::from_rule_set(&ruleset), ruleset)
}

/// `counts` moved by `delta`, with places left at zero dropped as a
/// whole-store count leaves them out.
fn moved(mut counts: FolderCounts, delta: &CountDelta) -> FolderCounts {
    fn add<K: Clone + Eq + std::hash::Hash>(
        places: &mut std::collections::HashMap<K, Vec<u64>>,
        steps: &std::collections::HashMap<K, Vec<i64>>,
        width: usize,
    ) {
        for (key, steps) in steps {
            let counts = places.entry(key.clone()).or_insert_with(|| vec![0; width]);
            for (count, step) in counts.iter_mut().zip(steps) {
                *count = count.checked_add_signed(*step).expect("a count never goes negative");
            }
        }
        places.retain(|_, counts| counts.iter().any(|count| *count != 0));
    }
    let width = counts.paints.len();
    add(&mut counts.accounts, &delta.accounts, width);
    add(&mut counts.folders, &delta.folders, width);
    counts
}

fn measured(badge: &BadgeRules, store: &EmailStore, ids: &[i64]) -> FolderCounts {
    badge.folder_counts_among(store, NOW, ids).unwrap().expect("no thread: rule")
}

#[test]
fn a_mark_moves_the_counts_by_its_delta() {
    let (mut store, badge, _) = seeded("mark");
    let marks: [(&[i64], Option<bool>, Option<bool>); 4] = [
        (&[3], Some(false), None), // unread outside INBOX: the Unread counter
        (&[1, 2], Some(false), None), // unread in INBOX: the account counter
        (&[2], None, Some(true)), // flagged
        (&[1, 3], Some(true), None), // read again
    ];
    for (ids, read, flagged) in marks {
        let whole_before = badge.folder_counts(&store, NOW).unwrap();
        let before = measured(&badge, &store, ids);
        store.set_message_flags(ids, read, flagged, None).unwrap();
        let delta = CountDelta::between(&before, &measured(&badge, &store, ids));
        assert_eq!(
            moved(whole_before, &delta),
            badge.folder_counts(&store, NOW).unwrap(),
            "marking {ids:?} read={read:?} flagged={flagged:?}"
        );
    }
}

#[test]
fn an_unread_mark_outside_inbox_reaches_the_unread_counter() {
    let (mut store, badge, _) = seeded("unread-counter");
    let before = measured(&badge, &store, &[3]);
    store.set_message_flags(&[3], Some(false), None, None).unwrap();
    let delta = CountDelta::between(&before, &measured(&badge, &store, &[3]));
    let unread = delta
        .folders
        .get(&("1".to_string(), "Unread".to_string()))
        .expect("the Unread counter moved");
    assert!(unread.contains(&1), "one more message counted under Unread: {unread:?}");
}

#[test]
fn a_rules_pass_moves_the_counts_by_its_delta() {
    let (mut store, badge, ruleset) = seeded("rules-pass");
    store.set_message_flags(&[3], Some(false), None, None).unwrap();
    let whole_before = badge.folder_counts(&store, NOW).unwrap();

    let changed = store.take_reclassify_queue().unwrap();
    let (outcomes, domain) = classify_changed(&store, &ruleset, NOW, &changed).unwrap();
    let before = measured(&badge, &store, &domain);
    store.apply_outcomes_within(&outcomes, Some(&domain)).unwrap();
    let delta = CountDelta::between(&before, &measured(&badge, &store, &domain));

    assert_eq!(moved(whole_before, &delta), badge.folder_counts(&store, NOW).unwrap());
}

#[test]
fn a_thread_scoped_counter_cannot_be_measured_per_message() {
    let ruleset = parse_rules_str("thread:is:flagged -> count folder\n").expect("rules parse");
    let (store, _, _) = seeded("thread");
    let badge = BadgeRules::from_rule_set(&ruleset);
    assert!(badge.folder_counts_among(&store, NOW, &[1]).unwrap().is_none());
}
