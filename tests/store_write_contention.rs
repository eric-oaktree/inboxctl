//! Two connections write the same store: the synchronization pass and the
//! rules worker each hold one while the mark worker holds a third. A write
//! that meets another writer's transaction waits for its commit rather than
//! failing at once with "database is locked".

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

fn temp_path(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-write-contention-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    path
}

fn message(uid: u32) -> NewMessage {
    NewMessage {
        account: "work".to_string(),
        imap_folder: "INBOX".into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<inbox-{uid}@test>")),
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

/// Holds the store's writer lock from another connection for `held`, and
/// only returns once the lock is taken.
fn hold_writer_lock(path: &std::path::Path, held: Duration) -> thread::JoinHandle<()> {
    let path = path.to_path_buf();
    let (taken, wait) = mpsc::channel();
    let holder = thread::spawn(move || {
        let other = rusqlite::Connection::open(path).expect("open a second connection");
        other.execute_batch("BEGIN IMMEDIATE").expect("take the writer lock");
        taken.send(()).expect("report the lock taken");
        thread::sleep(held);
        other.execute_batch("COMMIT").expect("release the writer lock");
    });
    wait.recv().expect("the lock is taken");
    holder
}

#[test]
fn a_synchronization_write_waits_for_a_busy_writer_instead_of_failing() {
    let path = temp_path("upsert");
    let mut store = EmailStore::open(&path).expect("open store");
    store.upsert_messages(&[message(1)]).unwrap();

    let holder = hold_writer_lock(&path, Duration::from_millis(400));
    // The pass reads the move queue before it writes a row: a deferred
    // transaction would be refused the upgrade here.
    let landed = store.upsert_messages(&[message(2)]);
    holder.join().unwrap();

    assert!(landed.is_ok(), "the write should wait for the other writer: {landed:?}");
    assert_eq!(store.count_synced_messages("work", "INBOX").unwrap(), 2);
}

#[test]
fn a_rules_write_waits_for_a_busy_writer_instead_of_failing() {
    let path = temp_path("rules");
    let mut store = EmailStore::open(&path).expect("open store");
    store.upsert_messages(&[message(1)]).unwrap();

    let holder = hold_writer_lock(&path, Duration::from_millis(400));
    // Applying outcomes reads which messages sit in folders the rules stay
    // out of before it rewrites placements.
    let applied = store.apply_outcomes(&[]);
    holder.join().unwrap();

    assert!(applied.is_ok(), "the write should wait for the other writer: {applied:?}");
}
