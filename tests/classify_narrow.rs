//! SQL-narrowed classification (`query::classify_store`) must produce the
//! same result as the whole-corpus evaluator over every message: identical
//! outcomes for the candidates it touches, and the default outcome (server
//! folder, no derived state) for everything it skips — including after
//! `apply_outcomes` writes both to a store.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::query::classify_store;
use inboxctl::rules::rules_engine::eval::{classify_all, Outcome};
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::rules_engine::{fact_needs, RuleSet};
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_760_100_000;

fn temp_store(name: &str) -> EmailStore {
    let path =
        std::env::temp_dir().join(format!("inboxctl-test-{}-{}.db", std::process::id(), name));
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
            ("subject".into(), "Subject".into(), subject.into()),
            ("message-id".into(), "Message-Id".into(), format!("<{uid}@test>")),
        ],
        body: format!("raw {uid}").into_bytes(),
        body_text: body.into(),
        attachments: vec![],
    }
}

fn with_header(mut msg: NewMessage, name: &str, value: &str) -> NewMessage {
    msg.headers.push((name.into(), name.into(), value.into()));
    msg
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

/// A corpus exercising every narrowing hazard: regex captures, rule
/// chaining through derived tags, a `thread:` scope whose witness matches
/// no rule itself, negation, and messages no rule can reach.
fn seeded_store(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store
        .upsert_messages(&[
            // CI notification: capture rule + chained tag rule.
            with_header(
                message(1, "ci@example.com", "deploy finished", "run succeeded"),
                "list-id",
                "acme/widgets <acme.widgets.ci>",
            ),
            // CI notification without the chained subject.
            with_header(
                message(2, "ci@example.com", "build log", "run succeeded"),
                "list-id",
                "acme/gadgets <acme.gadgets.ci>",
            ),
            // Thread: boss starts it (matches no rule directly)…
            message(3, "boss@example.com", "quarterly plan", "please review"),
            // …reply lands in the same thread and only matches via `thread:`.
            reply_to(message(4, "peer@example.com", "Re: quarterly plan", "sounds good"), 3),
            // Newsletter matched by the negated rule.
            message(5, "news@example.com", "weekly digest", "digest content"),
            // Reached by no rule at all: must default.
            message(6, "shop@example.com", "your order", "thanks"),
        ])
        .unwrap();
    store.rebuild_threads().unwrap();
    store
}

fn ruleset() -> RuleSet {
    parse_rules_str(
        "from:ci@example.com list-id:/^(?<proj>[a-z]+)\\// -> file CI/${proj}, tag ci\n\
         tag:ci subject:deploy -> tag deploy\n\
         from:peer@example.com thread:from:boss@example.com -> tag boss-thread\n\
         not from:ci@example.com \"digest\" -> file Newsletters\n",
    )
    .unwrap()
}

fn oracle(store: &EmailStore, rules: &RuleSet) -> Vec<(i64, Outcome)> {
    let facts = store.load_facts_for(&fact_needs(rules)).unwrap();
    classify_all(rules, &facts, NOW)
}

fn default_outcome(outcome: &Outcome) -> bool {
    outcome.placements.iter().eq(["INBOX"].iter())
        && outcome.tags.is_empty()
        && outcome.mark_read.is_none()
        && outcome.flagged.is_none()
        && outcome.move_to.is_none()
        && outcome.pending.is_empty()
        && outcome.conflicts.is_empty()
        && outcome.fired == 0
}

#[test]
fn narrowed_outcomes_match_whole_corpus_oracle() {
    let store = seeded_store("narrow-oracle");
    let rules = ruleset();

    let full = oracle(&store, &rules);
    let narrowed = classify_store(&store, &rules, NOW).unwrap();

    let narrowed_of: std::collections::HashMap<i64, &Outcome> =
        narrowed.iter().map(|(id, o)| (*id, o)).collect();
    for (id, expected) in &full {
        match narrowed_of.get(id) {
            Some(got) => assert_eq!(*got, expected, "outcome differs for message {id}"),
            None => assert!(
                default_outcome(expected),
                "message {id} skipped by narrowing but oracle outcome is not default: {expected:?}"
            ),
        }
    }

    // Spot-check the hazards actually happened.
    let by_addr = |addr: &str| {
        let facts = store.load_facts().unwrap();
        let id = facts
            .iter()
            .find(|(_, f)| f.from_addr == addr)
            .map(|(id, _)| *id)
            .unwrap();
        full.iter().find(|(i, _)| *i == id).unwrap().1.clone()
    };
    let ci = by_addr("ci@example.com");
    assert!(ci.placements.contains("CI/acme"), "capture template: {ci:?}");
    assert!(ci.tags.contains("deploy"), "chained tag rule fired: {ci:?}");
    let peer = by_addr("peer@example.com");
    assert!(
        peer.tags.contains("boss-thread"),
        "thread witness outside the active set must count: {peer:?}"
    );
}

#[test]
fn narrowed_apply_writes_the_same_derived_state() {
    let rules = ruleset();

    let mut full_store = seeded_store("narrow-apply-full");
    let full = oracle(&full_store, &rules);
    full_store.apply_outcomes(&full).unwrap();

    let mut narrow_store = seeded_store("narrow-apply-narrow");
    let narrowed = classify_store(&narrow_store, &rules, NOW).unwrap();
    assert!(
        narrowed.len() < full.len(),
        "narrowing must not touch the whole corpus ({} vs {})",
        narrowed.len(),
        full.len()
    );
    narrow_store.apply_outcomes(&narrowed).unwrap();

    assert_eq!(
        full_store.folders_with_counts().unwrap(),
        narrow_store.folders_with_counts().unwrap(),
        "folder placements must be identical"
    );
    for (id, _) in &full {
        assert_eq!(
            full_store.tags_of(*id).unwrap(),
            narrow_store.tags_of(*id).unwrap(),
            "tags of message {id} must be identical"
        );
    }
}

#[test]
fn reclassify_clears_stale_derived_state_of_uncovered_messages() {
    let mut store = seeded_store("narrow-restale");
    let rules = ruleset();
    let outcomes = classify_store(&store, &rules, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();

    // Drop the newsletter rule: its placement must vanish even though the
    // message is no longer a candidate of anything.
    let fewer = parse_rules_str(
        "from:ci@example.com list-id:/^(?<proj>[a-z]+)\\// -> file CI/${proj}, tag ci\n",
    )
    .unwrap();
    let outcomes = classify_store(&store, &fewer, NOW).unwrap();
    store.apply_outcomes(&outcomes).unwrap();

    let folders = store.folders_with_counts().unwrap();
    assert!(
        folders.iter().all(|(path, _)| path != "Newsletters"),
        "stale placement survived: {folders:?}"
    );
}
