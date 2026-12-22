//! Manual tags: survive reclassification, visible to rule predicates,
//! protected from rule removal, and able to take a rule's own tag off.

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::eval::classify;
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::query;
use inboxctl::store::{parse_tag_specs, tag_specs_line, EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-manual-tags-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str, subject: &str) -> NewMessage {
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
        headers: vec![],
        body: vec![],
        body_text: String::new(),
        attachments: vec![],
    }
}

fn classify_all(store: &mut EmailStore, rules_text: &str) -> Vec<(i64, inboxctl::rules::rules_engine::eval::Outcome)> {
    let rules = parse_rules_str(rules_text).unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> = facts
        .iter()
        .map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000)))
        .collect();
    store.apply_outcomes(&outcomes).unwrap();
    outcomes
}

#[test]
fn manual_tag_survives_reclassification() {
    let mut store = temp_store("survives");
    store.upsert_messages(&[message(1, "a@example.com", "hello")]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.set_manual_tags(id, &["ignore".into()], &[]).unwrap();
    assert_eq!(store.tags_of(id).unwrap(), vec!["ignore"]);

    // Reclassify with rules that say nothing about the tag.
    classify_all(&mut store, "from:a@example.com -> file Somewhere\n");
    assert_eq!(store.tags_of(id).unwrap(), vec!["ignore"], "manual tag must survive");
}

#[test]
fn predicates_see_manual_tags() {
    let mut store = temp_store("predicates");
    store.upsert_messages(&[
        message(1, "a@example.com", "muted one"),
        message(2, "a@example.com", "normal one"),
    ]).unwrap();
    let rows = store.list_recent(10).unwrap();
    let muted = rows.iter().find(|r| r.subject == "muted one").unwrap().id;

    store.set_manual_tags(muted, &["ignore".into()], &[]).unwrap();

    // The mute rule: fires only for the manually tagged message.
    classify_all(&mut store, "tag:ignore -> file Muted, mark read\n");
    let filed = store.list_folder("Muted", 10).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].id, muted);
}

#[test]
fn rules_cannot_remove_manual_tags_and_warn() {
    let mut store = temp_store("protected");
    store.upsert_messages(&[message(1, "a@example.com", "hello")]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;
    store.set_manual_tags(id, &["keep".into()], &[]).unwrap();

    let outcomes = classify_all(&mut store, "from:a@example.com -> tag -keep\n");
    let (_, outcome) = &outcomes[0];
    assert!(
        outcome.warnings.iter().any(|w| w.contains("keep")),
        "expected a warning, got {:?}",
        outcome.warnings
    );
    assert_eq!(store.tags_of(id).unwrap(), vec!["keep"], "manual tag must remain");
}

#[test]
fn manual_add_upgrades_derived_and_manual_remove_takes_a_derived_tag_off() {
    let mut store = temp_store("upgrade");
    store.upsert_messages(&[message(1, "a@example.com", "hello")]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    // Rule derives the tag...
    classify_all(&mut store, "from:a@example.com -> tag auto\n");
    assert_eq!(store.tags_of(id).unwrap(), vec!["auto"]);

    // ...manual add upgrades it: it now survives a ruleless reclassify.
    store.set_manual_tags(id, &["auto".into()], &[]).unwrap();
    classify_all(&mut store, "# no rules\n");
    assert_eq!(store.tags_of(id).unwrap(), vec!["auto"]);

    // Manual removal of a derived tag takes it off, and the rule that
    // derives it does not put it back.
    classify_all(&mut store, "from:a@example.com -> tag derived\n");
    assert!(store.tags_of(id).unwrap().contains(&"derived".to_string()));
    store.set_manual_tags(id, &[], &["derived".into()]).unwrap();
    assert!(!store.tags_of(id).unwrap().contains(&"derived".to_string()));
    classify_all(&mut store, "from:a@example.com -> tag derived\n");
    assert!(!store.tags_of(id).unwrap().contains(&"derived".to_string()));

    // Manual removal of the manual tag works.
    store.set_manual_tags(id, &[], &["auto".into()]).unwrap();
    assert!(!store.tags_of(id).unwrap().contains(&"auto".to_string()));
}

#[test]
fn replacing_with_nothing_drops_manual_tags_and_leaves_derived_ones() {
    let mut store = temp_store("clear");
    store
        .upsert_messages(&[
            message(1, "a@example.com", "hello"),
            message(2, "b@example.com", "there"),
        ])
        .unwrap();
    let ids: Vec<i64> = store.list_recent(10).unwrap().iter().map(|row| row.id).collect();

    classify_all(&mut store, "from:a@example.com -> tag derived\n");
    for id in &ids {
        store.set_manual_tags(*id, &["mine".into()], &[]).unwrap();
    }

    store.replace_manual_tags(&ids, &[], &[]).unwrap();
    for id in &ids {
        assert!(
            !store.tags_of(*id).unwrap().contains(&"mine".to_string()),
            "manual tag must be gone",
        );
    }
    let derived_id = ids
        .iter()
        .copied()
        .find(|id| store.tags_of(*id).unwrap().contains(&"derived".to_string()));
    assert!(derived_id.is_some(), "the rule's tag must survive the clear");
}

#[test]
fn a_removed_tag_leaves_the_counts_and_the_tag_query() {
    let mut store = temp_store("counts");
    store
        .upsert_messages(&[
            message(1, "a@example.com", "hello"),
            message(2, "a@example.com", "there"),
        ])
        .unwrap();
    let ids: Vec<i64> = store.list_recent(10).unwrap().iter().map(|row| row.id).collect();
    classify_all(&mut store, "from:a@example.com -> tag derived\n");

    let count = |store: &EmailStore| {
        store
            .tags_with_counts()
            .unwrap()
            .into_iter()
            .find(|(tag, _)| tag == "derived")
            .map(|(_, count)| count)
    };
    assert_eq!(count(&store), Some(2));

    store.set_manual_tags(ids[0], &[], &["derived".into()]).unwrap();
    assert_eq!(count(&store), Some(1), "the sidebar counts what is on a message");

    let found: Vec<i64> = query::run_query(&store, "tag:derived", 10, 1_760_100_000)
        .unwrap()
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(found, vec![ids[1]], "the query must pass over the message it was taken off");

    // Every message's copy is its own: the second one still carries it.
    assert!(store.tags_of(ids[1]).unwrap().contains(&"derived".to_string()));
}

#[test]
fn the_written_edits_of_a_message_read_back_as_they_were_written() {
    let mut store = temp_store("edits");
    store.upsert_messages(&[message(1, "a@example.com", "hello")]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;
    classify_all(&mut store, "from:a@example.com -> tag derived\n");

    let (add, remove) = parse_tag_specs("work +urgent -derived".split_whitespace()).unwrap();
    store.replace_manual_tags(&[id], &add, &remove).unwrap();

    let (added, removed) = store.load_row_manual_tag_edits(id).unwrap();
    assert_eq!(tag_specs_line(&added, &removed), "urgent work -derived");
    assert_eq!(store.tags_of(id).unwrap(), vec!["urgent", "work"]);

    // Writing the line again without the removal drops the tag the line no
    // longer names, and lets the rule put its own back on the next pass.
    let (add, remove) = parse_tag_specs("work".split_whitespace()).unwrap();
    store.replace_manual_tags(&[id], &add, &remove).unwrap();
    assert_eq!(store.tags_of(id).unwrap(), vec!["work"]);
    classify_all(&mut store, "from:a@example.com -> tag derived\n");
    assert_eq!(store.tags_of(id).unwrap(), vec!["derived", "work"]);
}

#[test]
fn a_sign_naming_no_tag_is_refused() {
    assert!(parse_tag_specs(["-"]).is_err());
    assert!(parse_tag_specs(["+"]).is_err());
    assert!(parse_tag_specs(["-work"]).is_ok());
}
