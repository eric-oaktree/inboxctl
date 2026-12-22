//! Address-book tests: reaping addresses out of stored messages and
//! keeping user customization (color) across re-reaps.

use inboxctl::content::email::MessageFlags;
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

fn message(uid: u32, from_name: Option<&str>, from: &str, to: &str, cc: &str) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + uid as i64,
        from_name: from_name.map(String::from),
        from_addr: from.into(),
        to_addrs: to.into(),
        cc_addrs: cc.into(),
        subject: format!("msg {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![("from".into(), "From".into(), from.into())],
        body: format!("raw {uid}").into_bytes(),
        body_text: "body".into(),
        attachments: vec![],
    }
}

#[test]
fn reap_collects_from_to_and_cc_addresses() {
    let mut store = temp_store("reap");
    store
        .upsert_messages(&[
            message(1, Some("Ada"), "ada@example.com", "me@example.com", ""),
            message(2, None, "ADA@example.com", "Me <me@example.com>, bob@shop.example", "carol@corp.example"),
        ])
        .unwrap();

    let reaped = store.reap_addresses().unwrap();
    assert_eq!(reaped, 4);

    let entries = store.address_book().unwrap();
    let get = |addr: &str| entries.iter().find(|e| e.addr == addr).unwrap();

    // From addresses are case-folded into one entry; the name sticks.
    let ada = get("ada@example.com");
    assert_eq!(ada.seen_count, 2);
    assert_eq!(ada.name.as_deref(), Some("Ada"));
    assert_eq!(ada.first_seen, 1_760_000_001);
    assert_eq!(ada.last_seen, 1_760_000_002);

    // To/Cc recipients are reaped too, with display names when present.
    assert_eq!(get("me@example.com").seen_count, 2);
    assert_eq!(get("me@example.com").name.as_deref(), Some("Me"));
    assert_eq!(get("bob@shop.example").seen_count, 1);
    assert_eq!(get("carol@corp.example").seen_count, 1);
}

#[test]
fn latest_name_wins() {
    let mut store = temp_store("names");
    store
        .upsert_messages(&[
            message(1, Some("Old Name"), "ada@example.com", "me@example.com", ""),
            message(2, Some("New Name"), "ada@example.com", "me@example.com", ""),
            message(3, None, "ada@example.com", "me@example.com", ""),
        ])
        .unwrap();
    store.reap_addresses().unwrap();
    let entries = store.address_book().unwrap();
    let ada = entries.iter().find(|e| e.addr == "ada@example.com").unwrap();
    assert_eq!(ada.name.as_deref(), Some("New Name"));
}

#[test]
fn color_survives_re_reap_and_feeds_lookup() {
    let mut store = temp_store("color");
    store
        .upsert_messages(&[message(1, Some("Ada"), "ada@example.com", "me@example.com", "")])
        .unwrap();
    store.reap_addresses().unwrap();

    store.set_address_color("Ada@Example.com", Some("#e06c75")).unwrap();
    store.reap_addresses().unwrap();

    let entries = store.address_book().unwrap();
    let ada = entries.iter().find(|e| e.addr == "ada@example.com").unwrap();
    assert_eq!(ada.color.as_deref(), Some("#e06c75"));
    assert_eq!(ada.seen_count, 1);

    let colors = store.address_colors().unwrap();
    assert_eq!(colors.get("ada@example.com").map(String::as_str), Some("#e06c75"));

    store.set_address_color("ada@example.com", None).unwrap();
    assert!(store.address_colors().unwrap().is_empty());
}

#[test]
fn choices_accumulate_and_outlive_reaping() {
    let mut store = temp_store("picks");
    store
        .upsert_messages(&[message(1, Some("Ada"), "ada@example.com", "me@example.com", "")])
        .unwrap();
    store.reap_addresses().unwrap();

    // Three choices in a composer, the second spelled as it was shown,
    // the third written out under a name of the writer's own.
    store.note_address_pick("ada@example.com", None, 1_800_000_100).unwrap();
    store.note_address_pick("Ada@Example.com", None, 1_800_000_200).unwrap();
    store
        .note_address_pick("ada@example.com ", Some("A. Lovelace"), 1_800_000_300)
        .unwrap();

    // Reaping rebuilds what the mail says and leaves the choices alone —
    // they are the user's, like the color.
    store.reap_addresses().unwrap();

    let offered = store.address_suggestions().unwrap();
    let ada = offered.iter().find(|entry| entry.addr == "ada@example.com").unwrap();
    // The name the mail carries is the one the row keeps; a name typed in
    // a composer only fills a row that has none.
    assert_eq!(ada.label, "Ada <ada@example.com>");
    assert_eq!(ada.picked_count, 3);
    assert_eq!(ada.last_picked, 1_800_000_300);
    assert_eq!(ada.seen_count, 1);

    // Most-picked leads the offered order, whatever the seen counts say.
    assert_eq!(offered[0].addr, "ada@example.com");

    let entry = store
        .address_book()
        .unwrap()
        .into_iter()
        .find(|entry| entry.addr == "ada@example.com")
        .unwrap();
    assert_eq!(entry.picked_count, 3);
}

#[test]
fn a_choice_creates_an_entry_for_an_address_never_seen() {
    let mut store = temp_store("pick-stub");
    store.note_address_pick("typed@example.com", None, 1_800_000_000).unwrap();
    let offered = store.address_suggestions().unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].addr, "typed@example.com");
    assert_eq!(offered[0].label, "typed@example.com");
    assert_eq!(offered[0].picked_count, 1);
    assert_eq!(offered[0].seen_count, 0);
}

#[test]
fn an_address_written_out_by_hand_is_offered_under_the_name_it_was_given() {
    let mut store = temp_store("pick-named");
    store
        .note_address_pick("Ada@Example.com", Some("Ada Lovelace"), 1_800_000_000)
        .unwrap();
    let offered = store.address_suggestions().unwrap();
    assert_eq!(offered.len(), 1);
    assert_eq!(offered[0].label, "Ada Lovelace <ada@example.com>");

    // A second message to the same address under a different name leaves
    // the first one standing rather than rewriting the row each time.
    store
        .note_address_pick("ada@example.com", Some("Ada"), 1_800_000_100)
        .unwrap();
    let offered = store.address_suggestions().unwrap();
    assert_eq!(offered[0].label, "Ada Lovelace <ada@example.com>");
    assert_eq!(offered[0].picked_count, 2);
}

#[test]
fn color_on_unseen_address_creates_a_stub_entry() {
    let mut store = temp_store("stub");
    store.set_address_color("future@example.com", Some("#61afef")).unwrap();

    let entries = store.address_book().unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].addr, "future@example.com");
    assert_eq!(entries[0].seen_count, 0);

    // A later reap fills in harvested fields without touching the color.
    store
        .upsert_messages(&[message(1, None, "future@example.com", "me@example.com", "")])
        .unwrap();
    store.reap_addresses().unwrap();
    let entries = store.address_book().unwrap();
    let entry = entries.iter().find(|e| e.addr == "future@example.com").unwrap();
    assert_eq!(entry.seen_count, 1);
    assert_eq!(entry.color.as_deref(), Some("#61afef"));
}
