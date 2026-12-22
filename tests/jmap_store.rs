//! Store tests for the JMAP identity mapping: email-id aliases, account-wide
//! state, applying server changes, and destroy handling.

use inboxctl::content::email::MessageFlags;
use inboxctl::sync::jmap::JMAP_UIDVALIDITY;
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

fn jmap_message(store: &mut EmailStore, email_id: &str, folder: &str, seen: bool) -> u32 {
    let uid = store.jmap_uid("1", email_id).expect("allocate alias");
    let raw = format!(
        "From: a@example.com\r\nSubject: {email_id}\r\nMessage-ID: <{email_id}@test>\r\n\r\nbody\r\n"
    );
    let message = NewMessage::from_raw_email(
        "1",
        folder,
        JMAP_UIDVALIDITY,
        uid,
        MessageFlags { seen, ..MessageFlags::default() },
        raw.len() as u64,
        raw.as_bytes(),
    )
    .expect("parse raw message");
    store.upsert_messages(&[message]).expect("upsert");
    uid
}

#[test]
fn aliases_are_stable_and_allocated_densely() {
    let mut store = temp_store("jmap-alias");
    let first = store.jmap_uid("1", "Ma").unwrap();
    let second = store.jmap_uid("1", "Mb").unwrap();
    assert_eq!((first, second), (1, 2));
    assert_eq!(store.jmap_uid("1", "Ma").unwrap(), first);
    assert_eq!(store.jmap_known_uid("1", "Mb").unwrap(), Some(second));
    assert_eq!(store.jmap_known_uid("1", "Mc").unwrap(), None);
    assert_eq!(store.jmap_email_id("1", second).unwrap().as_deref(), Some("Mb"));
    // Accounts allocate independently.
    assert_eq!(store.jmap_uid("2", "Mz").unwrap(), 1);
}

#[test]
fn account_state_round_trips() {
    let mut store = temp_store("jmap-state");
    assert_eq!(store.jmap_state("1").unwrap(), None);
    store.set_jmap_state("1", "s1").unwrap();
    store.set_jmap_state("1", "s2").unwrap();
    assert_eq!(store.jmap_state("1").unwrap().as_deref(), Some("s2"));
    assert_eq!(store.jmap_state("2").unwrap(), None);
}

#[test]
fn server_changes_move_and_reflag_stored_messages() {
    let mut store = temp_store("jmap-apply");
    let uid = jmap_message(&mut store, "Ma", "Inbox", false);

    let applied = store
        .apply_jmap_message_state("1",
            JMAP_UIDVALIDITY,
            uid,
            "Archive/2026",
            MessageFlags { seen: true, ..MessageFlags::default() },
        )
        .unwrap();
    assert!(applied);
    let (folder, flags): (String, i64) = store
        .raw_connection()
        .query_row(
            "SELECT imap_folder, flags FROM messages WHERE account = 1 AND imap_uid = ?1",
            [uid],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(folder, "Archive/2026");
    assert_eq!(flags & 1, 1, "seen bit set");

    // An alias without a stored row asks the caller to ingest instead.
    let unknown = store.jmap_uid("1", "Mnew").unwrap();
    assert!(!store
        .apply_jmap_message_state("1", JMAP_UIDVALIDITY, unknown, "Inbox", MessageFlags::default())
        .unwrap());
}

#[test]
fn destroyed_emails_disappear_with_their_aliases() {
    let mut store = temp_store("jmap-destroy");
    jmap_message(&mut store, "Ma", "Inbox", false);
    jmap_message(&mut store, "Mb", "Inbox", true);

    let deleted = store
        .delete_jmap_messages("1", JMAP_UIDVALIDITY, &["Ma".into(), "Mgone".into()])
        .unwrap();
    assert_eq!(deleted, 1);
    assert_eq!(store.message_count().unwrap(), 1);
    assert_eq!(store.jmap_known_uid("1", "Ma").unwrap(), None);
    assert_eq!(store.jmap_known_uid("1", "Mb").unwrap(), Some(2));
}

/// The folder a message sits in, as the store resolves it.
fn folder_of(store: &EmailStore, uid: u32) -> String {
    store
        .raw_connection()
        .query_row(
            "SELECT imap_folder FROM messages WHERE account = '1' AND imap_uid = ?1",
            [uid],
            |row| row.get(0),
        )
        .unwrap()
}

/// `m r` then `m D` on a JMAP account. The keyword change shows up in the
/// next `Email/changes` as an update that still names the inbox, because
/// the move had not reached the server when the change set was taken. The
/// row stays in the trash: the reader's move speaks for it until the server
/// is seen to carry it out. The flag from the same delta lands.
#[test]
fn a_change_set_taken_before_a_move_landed_does_not_carry_the_row_back() {
    let mut store = temp_store("jmap-stale-mailbox");
    store.replace_imap_folders("1", &["Inbox".into(), "Trash".into()], &[], &[]).unwrap();
    let uid = jmap_message(&mut store, "Ma", "Inbox", false);
    let id = store.list_recent(1).unwrap()[0].id;

    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    store.move_messages(&[id], "1", "Trash").unwrap();
    assert_eq!(folder_of(&store, uid), "Trash");

    // The delta: still in Inbox, now read.
    let applied = store
        .apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Inbox", MessageFlags { seen: true, ..MessageFlags::default() })
        .unwrap();
    assert!(applied);
    assert_eq!(folder_of(&store, uid), "Trash", "the move the reader made stands");
    assert!(store.list_recent(10).unwrap().is_empty(), "and the trashed message stays out of the lists");

    // The push lands and the next delta agrees: the move is done with.
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    store
        .apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Trash", MessageFlags { seen: true, ..MessageFlags::default() })
        .unwrap();
    assert_eq!(folder_of(&store, uid), "Trash");
    assert!(store.owed_events("1").unwrap().is_empty());
    assert!(store.events_of(id).unwrap().iter().all(|event| event.kind.is_flag()), "only settled flags may linger");
}

/// Past the grace window, a server that keeps the message where it was
/// after being told twice is another client's doing: the row is moved back
/// locally to where the server holds it, once.
#[test]
fn a_server_that_keeps_the_message_where_it_was_takes_it_back() {
    let mut store = temp_store("jmap-move-concede");
    store.set_event_grace(std::time::Duration::ZERO);
    store.replace_imap_folders("1", &["Inbox".into(), "Archive".into()], &[], &[]).unwrap();
    let uid = jmap_message(&mut store, "Ma", "Inbox", true);
    let id = store.list_recent(1).unwrap()[0].id;
    store.move_messages(&[id], "1", "Archive").unwrap();

    let flags = MessageFlags { seen: true, ..MessageFlags::default() };
    // Not pushed yet: the report is stale whatever the clock says.
    store.apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Inbox", flags).unwrap();
    assert_eq!(folder_of(&store, uid), "Archive");

    // Pushed, contradicted once: pushed again, the row stays put.
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    store.apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Inbox", flags).unwrap();
    assert_eq!(folder_of(&store, uid), "Archive");
    let owed = store.owed_events("1").unwrap();
    assert_eq!(owed.len(), 1, "the move owes a push again");
    assert_eq!(owed[0].target.as_deref(), Some("Archive"));

    // Pushed twice, contradicted twice: the server's folder is taken.
    store.confirm_events(&owed).unwrap();
    store.apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Inbox", flags).unwrap();
    assert_eq!(folder_of(&store, uid), "Inbox");
    assert!(store.owed_events("1").unwrap().is_empty());
    assert_eq!(store.list_recent(10).unwrap().len(), 1, "one row throughout");
}

/// A delta naming only ignored mailboxes drops the local copy — unless the
/// reader's move still speaks for the message.
#[test]
fn an_email_seen_only_in_ignored_mailboxes_waits_for_the_readers_move() {
    let mut store = temp_store("jmap-ignored-held");
    let uid = jmap_message(&mut store, "Ma", "Inbox", true);
    let id = store.list_recent(1).unwrap()[0].id;
    store.move_messages(&[id], "1", "Archive").unwrap();

    assert!(store.jmap_move_held("1", JMAP_UIDVALIDITY, "Ma").unwrap(), "unpushed: held");
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    assert!(store.jmap_move_held("1", JMAP_UIDVALIDITY, "Ma").unwrap(), "in the grace window: held");
    store.set_event_grace(std::time::Duration::ZERO);
    assert!(store.jmap_move_held("1", JMAP_UIDVALIDITY, "Ma").unwrap(), "first contradiction: pushed again");
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    assert!(!store.jmap_move_held("1", JMAP_UIDVALIDITY, "Ma").unwrap(), "second: the server's");
    assert!(!store.jmap_move_held("1", JMAP_UIDVALIDITY, "Mnone").unwrap(), "unknown: nothing to hold");
    assert_eq!(folder_of(&store, uid), "Archive", "the caller drops the row; nothing moves it here");
}

/// Pushed events nothing observes are swept after the horizon; open ones
/// and ones inside it stay.
#[test]
fn settled_events_are_swept_after_the_horizon() {
    let mut store = temp_store("jmap-sweep");
    let uid = jmap_message(&mut store, "Ma", "Inbox", false);
    let _ = uid;
    let id = store.list_recent(1).unwrap()[0].id;
    store.set_message_flags(&[id], Some(true), None, None).unwrap();

    assert_eq!(store.sweep_settled_events().unwrap(), 0, "an unpushed event is owed, not settled");
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    assert_eq!(store.sweep_settled_events().unwrap(), 0, "a pushed event inside the horizon is kept");
    store.set_event_horizon(std::time::Duration::ZERO);
    assert_eq!(store.sweep_settled_events().unwrap(), 1);
    assert!(store.events_of(id).unwrap().is_empty());
    assert!(!store.list_recent(1).unwrap()[0].unread, "the mark itself stays on the row");
}

/// The reader's report: `account:… -> file "All Mail"`, `m r`, `m D`, and
/// the message came back to All Mail. The rules and the counts read the
/// resolved rows, so a stale change set must leave nothing for them to
/// refile: the message stays in the trash, and the rule folder stays empty
/// through the reclassification the delta queues.
#[test]
fn a_rule_folder_does_not_regain_a_trashed_message_from_a_stale_change_set() {
    use inboxctl::rules::rules_engine::eval::classify;
    use inboxctl::rules::rules_engine::parse::parse_rules_str;

    let mut store = temp_store("jmap-rule-folder");
    store.replace_imap_folders("1", &["Inbox".into(), "Trash".into()], &[], &[]).unwrap();
    let uid = jmap_message(&mut store, "Ma", "Inbox", false);
    let id = store.list_recent(1).unwrap()[0].id;
    let rules = parse_rules_str("account:1 -> file All Mail\n").unwrap();
    let reclassify = |store: &mut EmailStore| {
        let facts = store.load_facts().unwrap();
        let outcomes: Vec<_> =
            facts.iter().map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000))).collect();
        store.apply_outcomes(&outcomes).unwrap();
    };
    reclassify(&mut store);
    assert_eq!(store.list_folder("All Mail", 10).unwrap().len(), 1);

    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    store.move_messages(&[id], "1", "Trash").unwrap();
    assert!(store.list_folder("All Mail", 10).unwrap().is_empty());

    store
        .apply_jmap_message_state("1", JMAP_UIDVALIDITY, uid, "Inbox", MessageFlags { seen: true, ..MessageFlags::default() })
        .unwrap();
    reclassify(&mut store);
    assert!(store.list_folder("All Mail", 10).unwrap().is_empty(), "the message must not come back");
    assert_eq!(store.list_folder("Trash", 10).unwrap().len(), 1);
}
