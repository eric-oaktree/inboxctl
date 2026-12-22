//! Display rules: rule queries are the normal message matcher, evaluated
//! only against the given (loaded) rows; actions restyle the From and
//! message (subject) parts for display.

use inboxctl::rules::display_rules::{parse_display_rules, MatchSpan, Part};
use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::eval::Outcome;
use inboxctl::store::{EmailStore, NewMessage};

/// A store backed by a unique temp file (FTS + WAL need a real file).
fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from_name: Option<&str>, from: &str, subject: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + uid as i64,
        from_name: from_name.map(String::from),
        from_addr: from.into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: subject.into(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![("from".into(), "From".into(), from.into())],
        body: format!("raw {uid}").into_bytes(),
        body_text: "body".into(),
        attachments: vec![],
    }
}

/// Message id by IMAP uid, via the recent listing (newest first).
fn ids_by_uid(store: &EmailStore, uids: &[u32]) -> Vec<i64> {
    let rows = store.list_recent(100).expect("list recent");
    uids.iter()
        .map(|uid| {
            rows.iter()
                .find(|row| row.date == 1_760_000_000 + *uid as i64)
                .expect("uid listed")
                .id
        })
        .collect()
}

const NOW: i64 = 1_760_100_000;
const RED: (u8, u8, u8) = (0xe0, 0x6c, 0x75);
const GREEN: (u8, u8, u8) = (0x98, 0xc3, 0x79);

#[test]
fn queries_match_and_untargeted_actions_style_both_parts() {
    let mut store = temp_store("display-rules");
    store
        .upsert_messages(&[
            message(1, Some("Nintendo News"), "news@nintendo.example", "sale"),
            message(2, Some("\u{17b}abka"), "hello@zabka.example", "hi"),
            message(3, Some("Sega"), "news@sega.example", "other"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2, 3]);

    let rules = parse_display_rules(
        "from:nintendo -> color red, background #ffffff\n\
         \u{17b}abka -> prefix:from \u{1f438}\n",
    )
    .unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();

    let nintendo = rewrites.get(&ids[0]).expect("nintendo matched");
    assert_eq!(nintendo.from.color, Some(RED));
    assert_eq!(nintendo.msg.color, Some(RED));
    assert_eq!(nintendo.from.background, Some((0xff, 0xff, 0xff)));
    assert_eq!(nintendo.msg.background, Some((0xff, 0xff, 0xff)));
    assert_eq!(nintendo.from.prefix, "");

    let zabka = rewrites.get(&ids[1]).expect("\u{17b}abka matched");
    assert_eq!(zabka.from.prefix, "\u{1f438} ");
    assert_eq!(zabka.msg.prefix, "", "targeted prefix styles only the From part");
    assert_eq!(zabka.from.color, None);

    assert!(!rewrites.contains_key(&ids[2]), "sega matches no rule");
}

#[test]
fn conjunctions_with_tags_read_stored_derived_state() {
    let mut store = temp_store("display-tags");
    store
        .upsert_messages(&[
            message(1, Some("Nintendo Store"), "store@nintendo.example", "receipt"),
            message(2, Some("Nintendo News"), "news@nintendo.example", "news"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2]);
    // Tag only the store message, like a classify run would.
    let outcome = Outcome {
        tags: std::iter::once("store".to_string()).collect(),
        ..Outcome::default()
    };
    store.apply_outcomes(&[(ids[0], outcome)]).unwrap();

    let rules =
        parse_display_rules("Nintendo and tag:store -> suffix:msg \u{1f4b8}\n").unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();

    let tagged = rewrites.get(&ids[0]).expect("tagged matched");
    assert_eq!(tagged.msg.suffix, " \u{1f4b8}");
    assert_eq!(tagged.from.suffix, "");
    assert!(!rewrites.contains_key(&ids[1]), "untagged does not match");
}

#[test]
fn match_spans_color_the_matching_text_of_a_matched_row() {
    let mut store = temp_store("display-match");
    store
        .upsert_messages(&[message(
            1,
            Some("Billing"),
            "billing@corp.example",
            "Invoice 42 due",
        )])
        .unwrap();
    let ids = ids_by_uid(&store, &[1]);

    let rules =
        parse_display_rules(r"subject:invoice -> match /\d+/ color green uppercase suffix !").unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();
    let rewrite = rewrites.get(&ids[0]).expect("invoice matched");

    let (drawn, spans) = rewrite.apply_matches(Part::Msg, "Invoice 42 due", 0);
    assert_eq!(drawn, "Invoice 42! due");
    assert_eq!(
        spans,
        vec![MatchSpan { start: 8, end: 11, color: Some(GREEN), background: None }],
    );
    // Untargeted match also scans the From part — no digits there.
    let (drawn, spans) = rewrite.apply_matches(Part::From, "Billing", 0);
    assert_eq!(drawn, "Billing");
    assert!(spans.is_empty());
}

#[test]
fn align_marks_the_gap_of_every_row_the_rule_matched() {
    let mut store = temp_store("display-align");
    store
        .upsert_messages(&[
            message(1, None, "a@corp.example", "This is email about [MY PROJECT]"),
            message(2, None, "b@corp.example", "Other [MY PROJECT]"),
            message(3, None, "c@corp.example", "Nothing tagged here"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2, 3]);

    let rules =
        parse_display_rules(r#"subject:"MY PROJECT" -> align:msg /\S/ /\[MY PROJECT\]/"#).unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();

    // Both tagged rows point at the same action, each at its own subject's
    // gap; the drawing side is what turns the two into one column.
    let long = rewrites.get(&ids[0]).expect("long subject matched");
    let short = rewrites.get(&ids[1]).expect("short subject matched");
    let (long_action, long_at) = long.alignment(Part::Msg, "This is email about [MY PROJECT]").unwrap();
    let (short_action, short_at) = short.alignment(Part::Msg, "Other [MY PROJECT]").unwrap();
    assert_eq!((long_at, short_at), (20, 6));
    assert_eq!(long_action.id(), short_action.id());
    assert!(!rewrites.contains_key(&ids[2]), "untagged does not match");
}

#[test]
fn only_the_given_ids_are_evaluated() {
    let mut store = temp_store("display-scope");
    store
        .upsert_messages(&[
            message(1, Some("Nintendo"), "a@nintendo.example", "x"),
            message(2, Some("Nintendo"), "b@nintendo.example", "y"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2]);

    let rules = parse_display_rules("from:nintendo -> color red\n").unwrap();
    let rewrites = rules.evaluate(&store, &ids[..1], NOW, &[]).unwrap();
    assert!(rewrites.contains_key(&ids[0]));
    assert!(!rewrites.contains_key(&ids[1]), "unlisted row is never evaluated");
}

#[test]
fn the_badge_actions_belong_to_the_rules_file() {
    // Display rules only ever see the loaded rows, so a mark about the
    // whole store cannot be written here.
    for text in ["is:flagged -> dot", "from:nintendo -> count folder"] {
        let errors = parse_display_rules(text).expect_err("a rules-file action");
        assert!(errors.contains("is a rules-file action"), "{text}: {errors}");
    }
}

#[test]
fn flag_predicates_apply() {
    let mut store = temp_store("display-flags");
    let mut flagged = message(1, Some("Boss"), "boss@corp.example", "urgent");
    flagged.flags = MessageFlags { flagged: true, ..MessageFlags::default() };
    store
        .upsert_messages(&[flagged, message(2, Some("Boss"), "boss@corp.example", "later")])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2]);

    let rules = parse_display_rules("is:flagged -> prefix \u{1f525}\n").unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();
    assert!(rewrites.contains_key(&ids[0]));
    assert!(!rewrites.contains_key(&ids[1]));
}

/// The rewrites are computed per evaluation, but the compiled rules behind
/// them are built once and kept. A second evaluation must therefore answer
/// about the rows it is given, not about the rows the first one saw.
#[test]
fn a_reused_ruleset_answers_about_each_call_s_own_rows() {
    let mut store = temp_store("display-reuse");
    store
        .upsert_messages(&[
            message(1, Some("Nintendo News"), "news@nintendo.example", "sale"),
            message(2, Some("Sega"), "news@sega.example", "other"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2]);
    let rules = parse_display_rules("from:nintendo -> prefix:from *\n").unwrap();

    let first = rules.evaluate(&store, &ids[..1], NOW, &[]).unwrap();
    assert!(first.contains_key(&ids[0]));

    // Only the message that matches nothing: an evaluation that reused the
    // first one's answer would still report a rewrite.
    let second = rules.evaluate(&store, &ids[1..], NOW, &[]).unwrap();
    assert!(second.is_empty());

    // And back to both, after the cache is warm.
    let third = rules.evaluate(&store, &ids, NOW, &[]).unwrap();
    assert_eq!(third.len(), 1);
    assert!(third.contains_key(&ids[0]));
}

/// Derived state is loaded for the whole set at once. Every row must come
/// back with its own tags, and a row with none must come back with none.
#[test]
fn batched_state_gives_each_row_its_own_tags() {
    let mut store = temp_store("display-batch-state");
    store
        .upsert_messages(&[
            message(1, Some("One"), "one@example.com", "Nintendo"),
            message(2, Some("Two"), "two@example.com", "Nintendo"),
            message(3, Some("Three"), "three@example.com", "Nintendo"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2, 3]);
    let tagged = |name: &str| Outcome {
        tags: std::iter::once(name.to_string()).collect(),
        ..Outcome::default()
    };
    // The first and last are tagged, the middle one is not, so a batch that
    // mixed rows up would be visible either way.
    store
        .apply_outcomes(&[(ids[0], tagged("store")), (ids[2], tagged("other"))])
        .unwrap();

    let rules = parse_display_rules("tag:store -> suffix:msg !\n").unwrap();
    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).unwrap();

    assert_eq!(rewrites.get(&ids[0]).expect("tagged matched").msg.suffix, " !");
    assert!(!rewrites.contains_key(&ids[1]), "untagged does not match");
    assert!(!rewrites.contains_key(&ids[2]), "a different tag does not match");
}

#[test]
fn a_column_action_fills_a_custom_column_only_in_the_view_it_names() {
    let mut store = temp_store("display-rules-view");
    store
        .upsert_messages(&[
            message(1, Some("CI"), "ci@github.example", "Run failed"),
            message(2, Some("CI"), "ci@github.example", "Run succeeded"),
        ])
        .unwrap();
    let ids = ids_by_uid(&store, &[1, 2]);

    let rules = parse_display_rules(
        "view:GitHub, s:\"Run failed\" -> column :github \u{2717}\n\
         s:\"Run succeeded\" -> column :github \u{2713}\n",
    )
    .unwrap();

    let github = rules.evaluate(&store, &ids, NOW, &["folder:Work/GitHub".to_string()]).unwrap();
    assert_eq!(github.get(&ids[0]).expect("failed run").column("github").map(|c| c.text.as_str()), Some("\u{2717}"));
    assert_eq!(github.get(&ids[1]).expect("good run").column("github").map(|c| c.text.as_str()), Some("\u{2713}"));

    // Another view: the rule guarded by `view:` stays out of it, the
    // unguarded one still applies.
    let archive = rules.evaluate(&store, &ids, NOW, &["folder:Archive".to_string()]).unwrap();
    assert!(!archive.contains_key(&ids[0]));
    assert_eq!(archive.get(&ids[1]).expect("good run").column("github").map(|c| c.text.as_str()), Some("\u{2713}"));
}
