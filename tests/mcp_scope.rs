//! What an MCP passphrase shows: the search box's `mcp:` term, the ids a
//! passphrase's search admits, and the drafts an agent reaches by the
//! Message-ID it was handed.

use inboxctl::content::email::MessageFlags;
use inboxctl::content::mime::{Format, Letter};
use inboxctl::content::markdown::Quote;
use inboxctl::rules::query;
use inboxctl::rules::rules_engine::Pred;
use inboxctl::rules::rules_engine::parse::{
    install_passphrase_lookup, parse_query, parse_query_without_passphrases,
};
use inboxctl::store::{EmailStore, NewMessage};

const NOW: i64 = 1_770_000_000;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!("inboxctl-mcp-scope-{}-{name}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(uid: u32, from: &str, subject: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".to_string(),
        uidvalidity: 1,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@example.com>")),
        date: 1_700_000_000 + uid as i64 * 60,
        from_name: None,
        from_addr: from.to_string(),
        to_addrs: String::new(),
        cc_addrs: String::new(),
        subject: subject.to_string(),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1_000,
        headers: vec![("message-id".to_string(), "Message-Id".to_string(), format!("<{uid}@example.com>"))],
        body: b"hello\r\n".to_vec(),
        body_text: "hello".to_string(),
        attachments: Vec::new(),
    }
}

/// Four messages, two from Alice; returns every id the store gave them.
fn seeded(name: &str) -> (EmailStore, Vec<i64>) {
    let mut store = temp_store(name);
    store
        .upsert_messages(&[
            message(1, "alice@example.com", "quarterly report"),
            message(2, "bob@example.com", "quarterly report"),
            message(3, "alice@example.com", "lunch"),
            message(4, "carol@example.com", "lunch"),
        ])
        .expect("upsert");
    let ids = query::run_query(&store, "", 100, NOW).expect("all").into_iter().map(|row| row.id).collect();
    (store, ids)
}

fn admitted(store: &EmailStore, scope: &str, ids: &[i64]) -> Vec<String> {
    let pred = parse_query_without_passphrases(scope).expect("scope parses");
    let mut from: Vec<String> = query::search_pred(store, &pred, Some(ids), u32::MAX, NOW)
        .expect("runs")
        .into_iter()
        .map(|row| format!("{} {}", row.from_addr, row.subject))
        .collect();
    from.sort();
    from
}

#[test]
fn only_the_ids_the_search_shows_are_admitted() {
    let (store, ids) = seeded("admitted");
    assert_eq!(
        admitted(&store, "from:alice@example.com", &ids),
        vec!["alice@example.com lunch", "alice@example.com quarterly report"]
    );
}

#[test]
fn a_text_search_admits_by_id_as_well() {
    let (store, ids) = seeded("text");
    assert_eq!(
        admitted(&store, "quarterly", &ids),
        vec!["alice@example.com quarterly report", "bob@example.com quarterly report"]
    );
}

#[test]
fn an_id_not_asked_about_is_not_answered_even_when_the_search_shows_it() {
    let (store, ids) = seeded("unasked");
    let bob_only: Vec<i64> = ids
        .iter()
        .copied()
        .filter(|&id| store.get_message(id).unwrap().unwrap().from_addr.starts_with("bob"))
        .collect();
    assert_eq!(admitted(&store, "quarterly", &bob_only), vec!["bob@example.com quarterly report"]);
    assert!(admitted(&store, "from:alice@example.com", &bob_only).is_empty());
}

#[test]
fn several_passphrases_show_what_any_of_them_shows() {
    let (store, ids) = seeded("several");
    let either = Pred::Or(vec![
        parse_query_without_passphrases("from:alice@example.com and lunch").unwrap(),
        parse_query_without_passphrases("from:carol@example.com").unwrap(),
    ]);
    let rows = query::search_pred(&store, &either, Some(&ids), u32::MAX, NOW).unwrap();
    assert_eq!(rows.len(), 2);
}

#[test]
fn no_passphrase_shows_nothing() {
    let (store, ids) = seeded("nothing");
    let rows = query::search_pred(&store, &Pred::Or(Vec::new()), Some(&ids), u32::MAX, NOW).unwrap();
    assert!(rows.is_empty());
}

#[test]
fn the_search_box_expands_a_passphrase_and_nothing_else_does() {
    fn lookup(phrase: &str) -> Option<String> {
        match phrase {
            "open sesame" => Some("from:alice@example.com".to_string()),
            "everything" => Some(String::new()),
            "loop" => Some("mcp:loop".to_string()),
            _ => None,
        }
    }
    install_passphrase_lookup(lookup);

    assert_eq!(
        parse_query("mcp:\"open sesame\" lunch").unwrap(),
        parse_query("from:alice@example.com lunch").unwrap()
    );
    // A passphrase nobody set matches nothing, and says nothing about why.
    assert_eq!(parse_query("mcp:guess").unwrap(), Pred::Or(Vec::new()));
    // One that stands for no search shows everything.
    assert_eq!(parse_query("mcp:everything").unwrap(), Pred::And(Vec::new()));
    // A passphrase's own search cannot name another.
    assert!(parse_query("mcp:loop").is_err());
    // Nor can what an agent types, or a rules file.
    assert!(parse_query_without_passphrases("mcp:\"open sesame\"").is_err());
    assert!(inboxctl::rules::rules_engine::parse::parse_rule("mcp:x -> tag y").is_err());
}

fn letter(body: &str) -> Letter {
    Letter {
        from: "Me <me@example.test>".to_string(),
        to: "anna@example.test".to_string(),
        subject: "Thursday".to_string(),
        extra: Vec::new(),
        in_reply_to: None,
        references: None,
        body: body.to_string(),
        quote: Quote::Markdown,
        format: Format::Text,
        attachments: Vec::new(),
    }
}

#[test]
fn a_draft_keeps_its_message_id_through_every_save() {
    let mut store = temp_store("draft-id");
    store.replace_imap_folders("1", &["INBOX".to_string(), "Drafts".to_string()], &[], &[]).unwrap();
    let draft_id = "0123456789abcdef0123456789abcdef@example.test";

    let first = store.save_draft("1", "Drafts", &letter("Can we?").render_draft_as(draft_id), None).unwrap();
    assert_eq!(store.local_draft_by_message_id(draft_id).unwrap(), Some(first));
    assert_eq!(store.local_draft_by_message_id(&format!("<{draft_id}>")).unwrap(), Some(first));

    let second = store
        .save_draft("1", "Drafts", &letter("Can we move it?").render_draft_as(draft_id), Some(first))
        .unwrap();
    assert_eq!(store.local_draft_by_message_id(draft_id).unwrap(), Some(second));
    let body = store.get_message(second).unwrap().unwrap().body_text.unwrap_or_default();
    assert!(body.contains("Can we move it?"), "{body}");
}

#[test]
fn a_draft_keeps_its_mark_when_the_window_saves_it_under_a_new_message_id() {
    let mut store = temp_store("draft-mark");
    let first = store.save_draft("1", "Drafts", &letter("Can we?").render_draft_as("one@example.test"), None).unwrap();
    store.mark_mcp_draft(first).unwrap();
    let second = store.save_draft("1", "Drafts", &letter("Could we?").render_draft(), Some(first)).unwrap();
    assert_eq!(store.mcp_drafts().unwrap().into_iter().collect::<Vec<_>>(), [second]);

    let unmarked = store.save_draft("1", "Drafts", &letter("Mine").render_draft(), None).unwrap();
    let resaved = store.save_draft("1", "Drafts", &letter("Mine too").render_draft(), Some(unmarked)).unwrap();
    assert!(!store.mcp_drafts().unwrap().contains(&resaved));
}

#[test]
fn a_message_is_found_by_its_message_id_with_or_without_brackets() {
    let (store, _) = seeded("by-message-id");
    let found = store.messages_by_message_id("2@example.com").unwrap();
    assert_eq!(found.len(), 1);
    assert!(store.get_message(found[0]).unwrap().unwrap().from_addr.starts_with("bob"));
    assert_eq!(store.messages_by_message_id("<2@example.com>").unwrap(), found);
    assert!(store.messages_by_message_id("absent@example.com").unwrap().is_empty());
    assert!(store.messages_by_message_id("").unwrap().is_empty());
}

#[test]
fn a_message_that_is_not_a_draft_is_not_reached_by_its_message_id() {
    let (store, _) = seeded("not-a-draft");
    assert_eq!(store.local_draft_by_message_id("1@example.com").unwrap(), None);
    assert_eq!(store.local_draft_by_message_id("").unwrap(), None);
}
