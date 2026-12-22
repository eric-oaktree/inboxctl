//! The outbox as the store keeps it: what queuing a letter writes, which
//! letters come due, and what a failed or finished attempt leaves.

use inboxctl::content::mime::Envelope;
use inboxctl::store::EmailStore;

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-outbox-queue-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn raw(subject: &str) -> Vec<u8> {
    format!(
        "Date: Mon, 1 Sep 2025 10:00:00 +0000\r\n\
         Message-ID: <{subject}@example.test>\r\n\
         From: Me <me@example.test>\r\n\
         To: Anna <anna@example.test>\r\n\
         Subject: {subject}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=\"utf-8\"\r\n\r\n\
         Hello"
    )
    .into_bytes()
}

fn envelope() -> Envelope {
    Envelope {
        sender: "me@example.test".into(),
        recipients: vec!["anna@example.test".into(), "bob@example.test".into()],
    }
}

#[test]
fn a_queued_letter_lists_in_the_outbox_folder_and_is_due_at_once() {
    let mut store = temp_store("lists");
    let letter = raw("Thursday");
    let id = store.enqueue_outbox("Work", "Outbox", &envelope(), &letter, None).unwrap();

    assert!(store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));
    let listed = store.list_folder("Outbox", 10).unwrap();
    assert_eq!(listed.iter().map(|row| row.id).collect::<Vec<_>>(), [id]);

    let due = store.outbox_due(0).unwrap();
    assert_eq!(due.len(), 1);
    assert_eq!(due[0].message_id, id);
    assert_eq!(due[0].account, "Work");
    assert_eq!(due[0].envelope, envelope());
    assert_eq!(due[0].raw, letter);
    assert_eq!(due[0].attempts, 0);
}

#[test]
fn a_letter_without_recipients_is_not_queued() {
    let mut store = temp_store("no-recipients");
    let nobody = Envelope { sender: "me@example.test".into(), recipients: Vec::new() };
    assert!(store.enqueue_outbox("Work", "Outbox", &nobody, &raw("Empty"), None).is_err());
    assert!(store.outbox_due(i64::MAX).unwrap().is_empty());
}

#[test]
fn queuing_a_reopened_letter_replaces_the_row_it_came_from() {
    let mut store = temp_store("replaces");
    let first = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("First"), None).unwrap();
    let draft = store.save_draft("Work", "Drafts", &raw("Draft"), None).unwrap();

    let second = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Second"), Some(first)).unwrap();
    let third = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Third"), Some(draft)).unwrap();

    let due: Vec<i64> = store.outbox_due(0).unwrap().iter().map(|letter| letter.message_id).collect();
    assert_eq!(due, [second, third]);
    assert!(store.get_message(first).unwrap().is_none());
    assert!(store.get_message(draft).unwrap().is_none());
}

#[test]
fn a_failed_attempt_waits_for_its_retry_and_a_held_one_waits_for_good() {
    let mut store = temp_store("failed");
    let retrying = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Retry"), None).unwrap();
    let held = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Held"), None).unwrap();

    store.outbox_failed(retrying, "timed out", Some(1_000)).unwrap();
    store.outbox_failed(held, "550 no such user", None).unwrap();

    assert!(store.outbox_due(999).unwrap().is_empty());
    let due = store.outbox_due(1_000).unwrap();
    assert_eq!(due.iter().map(|letter| letter.message_id).collect::<Vec<_>>(), [retrying]);
    assert_eq!(due[0].attempts, 1);
    assert_eq!(store.outbox_next_attempt().unwrap(), Some(1_000));
    assert!(store.outbox_due(i64::MAX).unwrap().iter().all(|letter| letter.message_id != held));

    let status = store.outbox_status().unwrap();
    let held_status = status.iter().find(|entry| entry.message_id == held).unwrap();
    assert!(held_status.held);
    assert_eq!(held_status.last_error.as_deref(), Some("550 no such user"));
    // A held letter is still a row in the Outbox folder.
    assert!(store.get_message(held).unwrap().is_some());
}

#[test]
fn a_delivered_letter_leaves_the_queue_and_the_folder() {
    let mut store = temp_store("delivered");
    let id = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Gone"), None).unwrap();

    store.outbox_delivered(id).unwrap();

    assert!(store.outbox_due(i64::MAX).unwrap().is_empty());
    assert!(store.outbox_status().unwrap().is_empty());
    assert_eq!(store.outbox_next_attempt().unwrap(), None);
    assert!(store.list_folder("Outbox", 10).unwrap().is_empty());
    assert!(!store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));
}

#[test]
fn the_outbox_stays_listed_while_a_letter_is_left_in_it() {
    let mut store = temp_store("one-left");
    let sent = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Sent"), None).unwrap();
    let held = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Held"), None).unwrap();
    store.outbox_failed(held, "550 no such user", None).unwrap();

    store.outbox_delivered(sent).unwrap();

    assert!(store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));
}

#[test]
fn an_emptied_outbox_left_listed_is_dropped_and_a_full_one_kept() {
    let mut store = temp_store("sweep");
    let id = store.enqueue_outbox("Work", "Outbox", &envelope(), &raw("Old"), None).unwrap();
    store.drop_folder_if_empty("Outbox").unwrap();
    assert!(store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));

    // What an older build left: the letter gone, the folder still declared.
    store.delete_draft(id).unwrap();
    assert!(store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));

    store.drop_folder_if_empty("Outbox").unwrap();
    assert!(!store.filed_folder_paths().unwrap().contains(&"Outbox".to_string()));
}
