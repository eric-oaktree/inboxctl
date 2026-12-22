//! The rules `delete` action: the row leaves the store, the server
//! identity waits in a queue, and a sync that reads the folder before the
//! expunge lands does not bring the message back.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, EventKind, NewMessage, OwedEvent};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-delete-by-rule-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(folder: &str, uidvalidity: u32, uid: u32) -> NewMessage {
    NewMessage {
        account: "1".to_string(),
        imap_folder: folder.into(),
        uidvalidity,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{uid}@test>")),
        date: 1_760_000_000 + uid as i64,
        from_name: None,
        from_addr: "a@example.com".into(),
        to_addrs: "me@example.com".into(),
        cc_addrs: String::new(),
        subject: format!("message {uid}"),
        in_reply_to: None,
        flags: MessageFlags::default(),
        size_bytes: 1000,
        headers: vec![],
        body: vec![],
        body_text: String::new(),
        attachments: vec![],
    }
}

/// The deletes the account owes its server, as (folder, uidvalidity, uid).
fn queued_deletes(store: &EmailStore) -> Vec<(String, u32, u32)> {
    owed(store, EventKind::Delete).iter().map(|event| (event.folder.clone(), event.uidvalidity, event.uid)).collect()
}

fn owed(store: &EmailStore, kind: EventKind) -> Vec<OwedEvent> {
    store.owed_events("1").unwrap().into_iter().filter(|event| event.kind == kind).collect()
}

fn queued(folder: &str, uidvalidity: u32, uid: u32) -> (String, u32, u32) {
    (folder.to_string(), uidvalidity, uid)
}

#[test]
fn a_deleted_message_leaves_the_store_and_queues_its_server_identity() {
    let mut store = temp_store("queues");
    store.upsert_messages(&[message("INBOX", 7, 5), message("INBOX", 7, 6)]).unwrap();
    let rows = store.list_folder("INBOX", 10).unwrap();
    let doomed = rows.iter().find(|row| row.subject == "message 5").unwrap().id;

    assert_eq!(store.delete_by_rule(&[doomed]).unwrap(), 1);

    let left = store.list_folder("INBOX", 10).unwrap();
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].subject, "message 6");
    assert_eq!(queued_deletes(&store), vec![queued("INBOX", 7, 5)]);
}

#[test]
fn a_sync_before_the_expunge_does_not_bring_the_message_back() {
    let mut store = temp_store("resurrect");
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    let id = store.list_folder("INBOX", 10).unwrap()[0].id;
    store.delete_by_rule(&[id]).unwrap();

    // The server still lists it until the push reaches it.
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    assert!(store.list_folder("INBOX", 10).unwrap().is_empty());

    // Once the push is done and the folder's inventory no longer lists the
    // UID, the delete is settled: the server has retired that UID, and
    // anything arriving under it is new.
    store.confirm_events(&owed(&store, EventKind::Delete)).unwrap();
    assert!(queued_deletes(&store).is_empty(), "nothing owed once pushed");
    store.remove_absent_messages("1", "INBOX", 7, (1, 10), &[]).unwrap();
    store.set_event_grace(std::time::Duration::ZERO);
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    assert_eq!(store.list_folder("INBOX", 10).unwrap().len(), 1);
}

#[test]
fn a_message_whose_move_is_still_queued_is_deleted_where_the_server_holds_it() {
    let mut store = temp_store("moved");
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    let id = store.list_folder("INBOX", 10).unwrap()[0].id;
    store.move_messages(&[id], "1", "Lists").unwrap();

    assert_eq!(store.delete_by_rule(&[id]).unwrap(), 1);

    assert_eq!(queued_deletes(&store), vec![queued("INBOX", 7, 5)]);
    assert!(owed(&store, EventKind::Move).is_empty(), "the move has nothing left to move");
    assert!(store.list_folder("Lists", 10).unwrap().is_empty());
}

#[test]
fn a_row_with_no_server_identity_is_left_alone() {
    let mut store = temp_store("placeholder");
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    let id = store.list_folder("INBOX", 10).unwrap()[0].id;
    // A pushed move leaves a row with no UID until the target folder's
    // copy arrives; the server copy meets the rule again then.
    store.move_messages(&[id], "1", "Lists").unwrap();
    store.confirm_events(&owed(&store, EventKind::Move)).unwrap();

    assert_eq!(store.delete_by_rule(&[id]).unwrap(), 0);
    assert_eq!(store.list_folder("Lists", 10).unwrap().len(), 1);
    assert!(queued_deletes(&store).is_empty());
}

#[test]
fn deleting_twice_queues_once() {
    let mut store = temp_store("twice");
    store.upsert_messages(&[message("INBOX", 7, 5)]).unwrap();
    let id = store.list_folder("INBOX", 10).unwrap()[0].id;

    assert_eq!(store.delete_by_rule(&[id, id]).unwrap(), 1);
    assert_eq!(store.delete_by_rule(&[id]).unwrap(), 0);
    assert_eq!(queued_deletes(&store).len(), 1);
}
