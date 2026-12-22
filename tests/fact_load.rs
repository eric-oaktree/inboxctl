//! Store tests for needs-driven fact loading and diff-based outcome
//! application: classification reads only what the ruleset can see, and
//! unchanged outcomes rewrite nothing.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::eval::{Outcome, classify_all};
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::rules_engine::{BodyNeeds, FactNeeds, HeaderNeeds, fact_needs};
use inboxctl::store::{EmailStore, NewMessage};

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
        date: 1_760_000_000 + uid as i64,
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
            (
                "list-id".into(),
                "List-Id".into(),
                "<ci.example.com>".into(),
            ),
        ],
        body: format!("raw {uid}").into_bytes(),
        body_text: body.into(),
        attachments: vec![],
    }
}

fn store_with_mail(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store
        .upsert_messages(&[
            message(
                1,
                "notifications@github.com",
                "[a/b] Run succeeded",
                "the run succeeded ok",
            ),
            message(
                2,
                "hello@shop.example",
                "Your order",
                "thanks for your order",
            ),
            message(
                3,
                "newsletter@news.example",
                "Weekly digest",
                "noise noise noise",
            ),
        ])
        .unwrap();
    store
}

fn classify(store: &EmailStore, rules_text: &str) -> Vec<(i64, Outcome)> {
    let rules = parse_rules_str(rules_text).unwrap();
    let facts = store.load_facts_for(&fact_needs(&rules)).unwrap();
    classify_all(&rules, &facts, 1_760_100_000)
}

#[test]
fn needs_aware_load_matches_full_load() {
    let store = store_with_mail("needs-equiv");
    let full = store.load_facts().unwrap();
    let all = store.load_facts_for(&FactNeeds::everything()).unwrap();
    assert_eq!(full.len(), all.len());
    for ((id, a), (bid, b)) in full.iter().zip(&all) {
        assert_eq!(id, bid, "ids in lockstep");
        assert_eq!(a.headers, b.headers, "headers equal for {id}");
        assert_eq!(a.body_text, b.body_text, "bodies equal for {id}");
    }
}

#[test]
fn bodies_load_only_where_fts_gates_match() {
    let store = store_with_mail("gated-bodies");
    let needs = FactNeeds {
        headers: HeaderNeeds::Only(["list-id".to_string()].into_iter().collect()),
        bodies: BodyNeeds::Gated(vec!["\"Run succeeded\"".into()]),
    };
    let facts = store.load_facts_for(&needs).unwrap();

    let github = facts
        .iter()
        .find(|(_, f)| f.from_addr.contains("github"))
        .unwrap();
    let shop = facts
        .iter()
        .find(|(_, f)| f.from_addr.contains("shop"))
        .unwrap();
    // The gate phrase appears in message 1's subject, so its body loads;
    // nothing else needs one.
    assert_eq!(github.1.body_text, "the run succeeded ok");
    assert_eq!(shop.1.body_text, "");
    // Only the referenced header name is present — nothing else loads.
    assert!(
        github.1.headers.iter().all(|(n, _)| n == "list-id"),
        "{:?}",
        github.1.headers
    );
    assert!(
        shop.1.headers.iter().all(|(n, _)| n == "list-id"),
        "{:?}",
        shop.1.headers
    );
    assert_eq!(shop.1.headers.len(), 1, "only the referenced name loads");

    // And classification with the gated load still matches the body of the
    // gated message (the evaluator sees the real text where it can matter).
    let out = classify(&store, r#""Run succeeded" -> tag ci"#);
    let fired: Vec<(i64, usize)> = out
        .iter()
        .filter(|(_, o)| o.fired > 0)
        .map(|(id, o)| (*id, o.fired))
        .collect();
    assert_eq!(fired.len(), 1, "{fired:?}");
}

#[test]
fn ungated_rulesets_still_load_all_bodies() {
    let store = store_with_mail("ungated-bodies");
    let out = classify(&store, "-noise -> tag quiet");
    // The negated-word rule fires only where the body lacks `noise`.
    let fired: Vec<i64> = out
        .iter()
        .filter(|(_, o)| o.fired > 0)
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(fired.len(), 2, "two messages lack the word: {out:?}");
}

#[test]
fn applying_identical_outcomes_twice_rewrites_nothing() {
    let mut store = temp_store("apply-idempotent");
    store
        .upsert_messages(&[
            message(1, "notifications@github.com", "[a/b] Run succeeded", "ok"),
            message(2, "hello@shop.example", "Your order", "thanks"),
        ])
        .unwrap();
    let outcomes = classify(
        &store,
        r#"from:github list-id:ci -> tag ci, file CI, mark read"#,
    );
    store.apply_outcomes(&outcomes).unwrap();
    let fid_before: i64 = store
        .raw_connection()
        .query_row("SELECT id FROM folders WHERE path = 'CI'", [], |r| r.get(0))
        .unwrap();

    // Second apply of the same outcomes: no observable change.
    store.apply_outcomes(&outcomes).unwrap();
    let fid_after: i64 = store
        .raw_connection()
        .query_row("SELECT id FROM folders WHERE path = 'CI'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        fid_before, fid_after,
        "folder ids stay stable across applies"
    );

    let placements: i64 = store
        .raw_connection()
        .query_row("SELECT COUNT(*) FROM placements", [], |r| r.get(0))
        .unwrap();
    assert_eq!(placements, 3, "INBOX x2 + CI x1");
    let seen: i64 = store
        .raw_connection()
        .query_row("SELECT flags & 1 FROM messages WHERE id = 1", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(seen, 1, "mark read stuck");
}

#[test]
fn reclassify_without_rule_retracts_its_derived_state() {
    let mut store = temp_store("apply-retract");
    store
        .upsert_messages(&[message(
            1,
            "notifications@github.com",
            "[a/b] Run succeeded",
            "ok",
        )])
        .unwrap();

    store
        .apply_outcomes(&classify(&store, r#"list-id:ci -> tag ci, file CI/Runs"#))
        .unwrap();
    let before = store.folders_with_counts().unwrap();
    assert!(
        before.iter().any(|(p, n)| p == "CI/Runs" && *n == 1),
        "{before:?}"
    );

    // A ruleset that no longer files anything: the derived placement and
    // its now-orphaned folder row disappear.
    store
        .apply_outcomes(&classify(&store, r#"list-id:ci -> tag ci"#))
        .unwrap();
    let after = store.folders_with_counts().unwrap();
    assert!(!after.iter().any(|(p, _)| p == "CI/Runs"), "{after:?}");
    let tags: Vec<String> = store.tags_of(1).unwrap();
    assert_eq!(tags, vec!["ci".to_string()], "surviving rule's tag kept");
}

#[test]
fn manual_tags_survive_diffed_reapply() {
    let mut store = temp_store("apply-manual");
    store
        .upsert_messages(&[message(
            1,
            "notifications@github.com",
            "[a/b] Run succeeded",
            "ok",
        )])
        .unwrap();
    // A manual tag, applied the way the CLI does.
    store
        .raw_connection()
        .execute(
            "INSERT INTO tags (message_id, tag, manual) VALUES (1, 'keep', 1)",
            [],
        )
        .unwrap();
    // Reclassification must not retract it.
    let outcomes = classify(&store, "list-id:ci -> tag derived");
    store.apply_outcomes(&outcomes).unwrap();
    let tags = store.tags_of(1).unwrap();
    assert!(
        tags.contains(&"keep".to_string()),
        "manual tag kept: {tags:?}"
    );
    assert!(
        tags.contains(&"derived".to_string()),
        "derived tag added: {tags:?}"
    );
}
