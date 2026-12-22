//! Moving messages to a server folder: durable queueing, local rewrite,
//! and reconciliation when the server's copy arrives.

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, EventKind, NewMessage, OwedEvent};

/// Matches `jmap_sync::JMAP_UIDVALIDITY`.
const JMAP_UIDVALIDITY: u32 = 1;

/// The moves an account owes its server.
fn owed_moves(store: &EmailStore, account: &str) -> Vec<OwedEvent> {
    store.owed_events(account).unwrap().into_iter().filter(|event| event.kind == EventKind::Move).collect()
}

/// The flag changes an account owes its server, by the folder they address.
fn owed_flags(store: &EmailStore, account: &str, folder: &str) -> Vec<OwedEvent> {
    store
        .owed_events(account)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind.is_flag() && event.folder == folder)
        .collect()
}

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-move-messages-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(account: &str, folder: &str, uidvalidity: u32, uid: u32) -> NewMessage {
    NewMessage {
        account: account.to_string(),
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

fn from_sender(mut msg: NewMessage, from: &str) -> NewMessage {
    msg.from_addr = from.to_string();
    msg.headers.push(("from".into(), "From".into(), from.into()));
    msg
}

#[test]
fn move_queues_old_identity_and_rewrites_the_local_row() {
    let mut store = temp_store("queues");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();

    let pending = owed_moves(&store, "1");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].message_id, Some(id));
    assert_eq!(pending[0].folder, "INBOX");
    assert_eq!(pending[0].uidvalidity, 7);
    assert_eq!(pending[0].uid, 5);
    assert_eq!(pending[0].target.as_deref(), Some("Archive"));

    // The row now lives in the target folder locally...
    let archived = store.list_folder("Archive", 10).unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].id, id);
    assert!(store.list_folder("INBOX", 10).unwrap().is_empty());

    // ...but shed its IMAP identity: a flag change made afterwards addresses
    // the UID the message still has on the server, in the folder it left,
    // and is pushed ahead of the move.
    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    assert!(owed_flags(&store, "1", "Archive").is_empty());
    let flags = owed_flags(&store, "1", "INBOX");
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].uid, 5);
    let order: Vec<EventKind> = store.owed_events("1").unwrap().iter().map(|event| event.kind).collect();
    assert_eq!(order, [EventKind::Read, EventKind::Move]);
}

#[test]
fn remove_retargets_but_keeps_the_original_server_identity() {
    let mut store = temp_store("retargets");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();
    store.move_messages(&[id], "1", "Work").unwrap();

    let pending = owed_moves(&store, "1");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].folder, "INBOX");
    assert_eq!(pending[0].uid, 5);
    assert_eq!(pending[0].target.as_deref(), Some("Work"));
    assert_eq!(store.list_folder("Work", 10).unwrap().len(), 1);
    assert!(store.list_folder("Archive", 10).unwrap().is_empty());
}

#[test]
fn moves_skip_other_accounts_and_the_target_folder_itself() {
    let mut store = temp_store("skips");
    store
        .upsert_messages(&[message("1", "INBOX", 7, 1), message("2", "INBOX", 7, 2)])
        .unwrap();
    let rows = store.list_recent(10).unwrap();

    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    store.move_messages(&ids, "1", "INBOX").unwrap();
    assert!(owed_moves(&store, "1").is_empty(), "already there");

    store.move_messages(&ids, "2", "Archive").unwrap();
    assert!(owed_moves(&store, "1").is_empty(), "wrong account");
    assert_eq!(owed_moves(&store, "2").len(), 1);
}

#[test]
fn trashed_messages_hide_from_recent_account_and_tag_views() {
    let mut store = temp_store("trash-hidden");
    store
        .replace_imap_folders("1", &["INBOX".into(), "Trash".into()], &[], &[])
        .unwrap();
    store
        .upsert_messages(&[message("1", "INBOX", 7, 1), message("1", "INBOX", 7, 2)])
        .unwrap();
    let id = store.list_recent(10).unwrap()[0].id;
    store.set_manual_tags(id, &["keep".into()], &[]).unwrap();

    store.move_messages(&[id], "1", "Trash").unwrap();

    let recent = store.list_recent(10).unwrap();
    assert_eq!(recent.len(), 1, "trashed message left the recent view");
    assert!(recent.iter().all(|row| row.id != id));
    assert!(store.list_account("1", 10).unwrap().iter().all(|row| row.id != id));
    assert!(store.list_tag("keep", 10).unwrap().is_empty());

    // The trash folder's own view still lists it.
    let trash = store.list_folder("Trash", 10).unwrap();
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].id, id);
}

#[test]
fn trash_folders_are_recognized_by_conventional_names() {
    use inboxctl::store::folder_is_trash;
    assert!(folder_is_trash("Trash"));
    assert!(folder_is_trash("Deleted Messages"));
    assert!(folder_is_trash("INBOX.Trash"));
    assert!(folder_is_trash("[Gmail]/Trash"));
    assert!(!folder_is_trash("INBOX"));
    assert!(!folder_is_trash("Trashcan Research"));
}

#[test]
fn archive_moves_from_any_folder_except_trash() {
    let mut store = temp_store("archive");
    // The archive folder is excluded from sync (ignored) but still recorded,
    // so it resolves as the archive target.
    store
        .replace_imap_folders("1",
            &["INBOX".into(), "Lists".into(), "Trash".into()],
            &[],
            &["Archive".into()],
        )
        .unwrap();
    store
        .upsert_messages(&[
            message("1", "INBOX", 7, 1),
            message("1", "Lists", 7, 2),
            message("1", "Trash", 7, 3),
            message("1", "Archive", 7, 4),
        ])
        .unwrap();
    let ids: Vec<i64> = ["INBOX", "Lists", "Trash", "Archive"]
        .iter()
        .flat_map(|folder| store.list_folder(folder, 10).unwrap())
        .map(|row| row.id)
        .collect();
    assert_eq!(ids.len(), 4);

    // INBOX and Lists move; trash and already-archived stay put.
    let moved = store.archive_except_trash(&ids).unwrap();
    assert_eq!(moved, 2);
    assert!(store.list_folder("INBOX", 10).unwrap().is_empty());
    assert!(store.list_folder("Lists", 10).unwrap().is_empty());
    assert_eq!(store.list_folder("Archive", 10).unwrap().len(), 3);
    assert_eq!(store.list_folder("Trash", 10).unwrap().len(), 1);
    assert_eq!(owed_moves(&store, "1").len(), 2);

    // A second pass has nothing left to do.
    assert_eq!(store.archive_except_trash(&ids).unwrap(), 0);
}

#[test]
fn archive_folders_are_recognized_by_conventional_names() {
    use inboxctl::store::folder_is_archive;
    assert!(folder_is_archive("Archive"));
    assert!(folder_is_archive("Archives"));
    assert!(folder_is_archive("[Gmail]/All Mail"));
    assert!(!folder_is_archive("Archived Projects"));
    assert!(!folder_is_archive("INBOX"));
}

#[test]
fn drafts_folders_are_recognized_by_conventional_names() {
    use inboxctl::store::folder_is_drafts;
    assert!(folder_is_drafts("Drafts"));
    assert!(folder_is_drafts("Draft"));
    assert!(folder_is_drafts("INBOX.Drafts"));
    assert!(folder_is_drafts("[Gmail]/Drafts"));
    assert!(!folder_is_drafts("Draftsman"));
    assert!(!folder_is_drafts("INBOX"));
}

#[test]
fn sent_folders_are_recognized_by_conventional_names() {
    use inboxctl::store::folder_is_sent;
    assert!(folder_is_sent("Sent"));
    assert!(folder_is_sent("Sent Messages"));
    assert!(folder_is_sent("INBOX.Sent Items"));
    assert!(folder_is_sent("[Gmail]/Sent Mail"));
    assert!(!folder_is_sent("Sentinel"));
    assert!(!folder_is_sent("INBOX"));
}

#[test]
fn jmap_rows_keep_their_folder_independent_identity() {
    let mut store = temp_store("jmap");
    store
        .upsert_messages(&[message("1", "INBOX", JMAP_UIDVALIDITY, 5)])
        .unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();

    // A JMAP id stays valid across the move, so a queued flag change is
    // still pushable from the row's new folder.
    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    let flags: Vec<OwedEvent> = store.owed_events("1").unwrap().into_iter().filter(|event| event.kind.is_flag()).collect();
    assert_eq!(flags.len(), 1);
    assert_eq!(flags[0].uid, 5);
}

#[test]
fn server_copy_arriving_in_the_target_supersedes_the_placeholder() {
    let mut store = temp_store("supersedes");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();
    store.confirm_events(&owed_moves(&store, "1")).unwrap();
    // A mark made while the copy was on its way, and a tag put on by hand.
    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    store.set_manual_tags(id, &["keep".to_string()], &[]).unwrap();
    store.set_notes(&[id], "call back").unwrap();

    // The target folder's next sync delivers the server's copy under a new
    // UID; the shed-UID placeholder must not linger as a duplicate.
    let mut moved = message("1", "Archive", 9, 77);
    moved.rfc_message_id = Some("<5@test>".into());
    store.upsert_messages(&[moved]).unwrap();

    let archived = store.list_folder("Archive", 10).unwrap();
    assert_eq!(archived.len(), 1, "placeholder must be superseded");
    assert_eq!(store.list_recent(10).unwrap().len(), 1);
    // The move is done; the mark now addresses the server's copy and is
    // owed under its new identity; the tag came along.
    assert!(owed_moves(&store, "1").is_empty());
    let flags = owed_flags(&store, "1", "Archive");
    assert_eq!(flags.len(), 1);
    assert_eq!((flags[0].uidvalidity, flags[0].uid), (9, 77));
    assert_eq!(flags[0].message_id, Some(archived[0].id));
    assert!(!archived[0].unread, "the mark is on the row that now stands for the message");
    assert_eq!(store.tags_of(archived[0].id).unwrap(), vec!["keep".to_string()]);
    assert_eq!(archived[0].note.as_deref(), Some("call back"), "the note came along too");
}

#[test]
fn a_queued_move_keeps_the_source_folders_sync_from_putting_the_row_back() {
    let mut store = temp_store("no-resurrect");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();

    // A pass that read INBOX while the move sat in the queue still lists
    // the message there. Until the server has been told, the queued move
    // is what speaks for it.
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    assert!(
        store.list_folder("INBOX", 10).unwrap().is_empty(),
        "the moved message must not return to the folder it left"
    );
    let archived = store.list_folder("Archive", 10).unwrap();
    assert_eq!(archived.len(), 1);
    assert_eq!(archived[0].id, id);
    assert_eq!(store.list_recent(10).unwrap().len(), 1, "and not as a second copy");

    // Once the push has landed and the grace window has passed, a server
    // still listing the message there is a dispute: the move is pushed once
    // more, and a second such listing hands the message to the server — the
    // row moves back locally to where the server holds it, as one row.
    store.confirm_events(&owed_moves(&store, "1")).unwrap();
    store.set_event_grace(std::time::Duration::ZERO);
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    assert!(store.list_folder("INBOX", 10).unwrap().is_empty(), "the first contradiction is re-pushed");
    assert_eq!(owed_moves(&store, "1").len(), 1);
    store.confirm_events(&owed_moves(&store, "1")).unwrap();
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let inbox = store.list_folder("INBOX", 10).unwrap();
    assert_eq!(inbox.len(), 1, "the second one concedes");
    assert_eq!(inbox[0].id, id, "the same row, moved back");
    assert!(store.list_folder("Archive", 10).unwrap().is_empty());
    assert!(owed_moves(&store, "1").is_empty());
    assert_eq!(store.list_recent(10).unwrap().len(), 1);
}

#[test]
fn a_queued_move_holds_only_the_folder_the_message_left() {
    let mut store = temp_store("no-resurrect-scope");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;
    store.move_messages(&[id], "1", "Archive").unwrap();

    // Another account's mail under the same folder and UID, and the same
    // account's other UIDs in that folder, have no queued move of their own.
    store.upsert_messages(&[message("2", "INBOX", 7, 5), message("1", "INBOX", 7, 6)]).unwrap();
    assert_eq!(store.list_account_folder("2", "INBOX", 10).unwrap().len(), 1);
    let inbox = store.list_account_folder("1", "INBOX", 10).unwrap();
    assert_eq!(inbox.len(), 1);
    assert_ne!(inbox[0].id, id);
}

#[test]
fn confirming_skips_moves_retargeted_after_the_push_started() {
    let mut store = temp_store("clear-race");
    store.upsert_messages(&[message("1", "INBOX", 7, 5)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "Archive").unwrap();
    let pushed = owed_moves(&store, "1");
    store.move_messages(&[id], "1", "Work").unwrap();

    store.confirm_events(&pushed).unwrap();
    let pending = owed_moves(&store, "1");
    assert_eq!(pending.len(), 1, "the newer target must stay queued");
    assert_eq!(pending[0].target.as_deref(), Some("Work"));
}

#[test]
fn server_folders_lists_only_the_accounts_discovered_mailboxes() {
    let mut store = temp_store("folders");
    store
        .replace_imap_folders("1", &["INBOX".into(), "Archive".into()], &[], &[])
        .unwrap();
    store.replace_imap_folders("2", &["Other".into()], &[], &[]).unwrap();

    assert_eq!(store.server_folders("1").unwrap(), vec!["Archive", "INBOX"]);
    assert_eq!(store.server_folders("2").unwrap(), vec!["Other"]);
}

/// A `move` rule is a physical move: classification names the target and
/// the pass carries it out, so the message leaves the folder it arrived in.
#[test]
fn a_move_rule_moves_the_message_out_of_its_folder() {
    use inboxctl::rules::query::{classify_store, physical_moves};
    use inboxctl::rules::rules_engine::parse::parse_rules_str;

    const NOW: i64 = 1_760_100_000;
    let mut store = temp_store("rule-move");
    store
        .replace_imap_folders(
            "1",
            &["INBOX".into(), "GitHub".into(), "Trash".into()],
            &[],
            &[],
        )
        .unwrap();
    store
        .upsert_messages(&[
            from_sender(message("1", "INBOX", 7, 1), "notifications@github.com"),
            from_sender(message("1", "INBOX", 7, 2), "friend@example.com"),
            from_sender(message("1", "Trash", 7, 3), "notifications@github.com"),
        ])
        .unwrap();

    let rules = parse_rules_str("from:github.com -> move GitHub").expect("valid test rules");
    let outcomes = classify_store(&store, &rules, NOW).unwrap();
    let physical = physical_moves(&outcomes);
    store.apply_outcomes(&outcomes).unwrap();
    // The trashed one is named by the rule but never moved.
    assert_eq!(physical.moves.len(), 2);
    assert_eq!(store.move_by_rule(&physical.moves).unwrap(), 1);

    let moved = store.list_folder("GitHub", 10).unwrap();
    assert_eq!(moved.len(), 1);
    assert_eq!(store.list_folder("INBOX", 10).unwrap().len(), 1);
    assert_eq!(store.list_folder("Trash", 10).unwrap().len(), 1);

    // Queued for the server, and idempotent: the message is already there.
    let pending = owed_moves(&store, "1");
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].target.as_deref(), Some("GitHub"));
    assert_eq!(store.move_by_rule(&physical.moves).unwrap(), 0);
}

/// A target the account does not have moves nothing: queueing it would push
/// a folder the server refuses, which on IMAP fails the whole pass.
#[test]
fn a_move_to_a_folder_the_account_lacks_does_nothing() {
    let mut store = temp_store("rule-move-missing");
    store
        .replace_imap_folders("1", &["INBOX".into(), "GitHub".into()], &[], &[])
        .unwrap();
    store
        .upsert_messages(&[from_sender(message("1", "INBOX", 7, 1), "notifications@github.com")])
        .unwrap();
    let id = store.list_folder("INBOX", 10).unwrap()[0].id;

    // Right mailbox, wrong case: a folder this account does not have.
    assert_eq!(store.move_by_rule(&[(id, "Github".to_string())]).unwrap(), 0);
    assert_eq!(store.list_folder("INBOX", 10).unwrap().len(), 1);
    assert!(store.list_folder("Github", 10).unwrap().is_empty());
    assert!(owed_moves(&store, "1").is_empty());

    // The mailbox as the account spells it moves.
    assert_eq!(store.move_by_rule(&[(id, "GitHub".to_string())]).unwrap(), 1);
    assert_eq!(owed_moves(&store, "1").len(), 1);
}
