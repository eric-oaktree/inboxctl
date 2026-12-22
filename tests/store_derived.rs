//! Store tests for the rule-derived state: placements, folders, tags,
//! and the classify round-trip (facts out, outcomes in).

use inboxctl::content::email::MessageFlags;
use inboxctl::rules::rules_engine::eval::classify;
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::store::{EventKind, OwedEvent, EmailStore, NewMessage, StoredSyncState};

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

/// A store whose flag grace window has already elapsed, for the tests about
/// what a server snapshot may do to a mark the reader has moved on from.
/// Marking and refreshing take microseconds here, so every mark would
/// otherwise sit inside its window for the whole test.
/// The flag changes an account owes its server for one folder.
fn owed_flags(store: &EmailStore, account: &str, folder: &str) -> Vec<OwedEvent> {
    store
        .owed_events(account)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind.is_flag() && event.folder == folder)
        .collect()
}

fn settled_store(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    store.set_event_grace(std::time::Duration::ZERO);
    store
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
            ("list-id".into(), "List-Id".into(), "<ci.example.com>".into()),
        ],
        body: format!("raw {uid}").into_bytes(),
        body_text: body.into(),
        attachments: vec![],
    }
}

#[test]
fn sync_state_includes_both_stored_uid_bounds() {
    let mut store = temp_store("sync-bounds");
    store
        .upsert_messages(&[
            message(65_495, "old@example.com", "old", "old"),
            message(66_994, "new@example.com", "new", "new"),
        ])
        .unwrap();

    assert_eq!(
        store.sync_state("1", "INBOX").unwrap(),
        Some(StoredSyncState {
            uidvalidity: 7,
            min_uid: 65_495,
            max_uid: 66_994,
        })
    );

    assert_eq!(store.highest_modseq("1", "INBOX", 7).unwrap(), None);
    store.set_highest_modseq("1", "INBOX", 7, 918_273).unwrap();
    assert_eq!(store.highest_modseq("1", "INBOX", 7).unwrap(), Some(918_273));
    assert_eq!(store.highest_modseq("1", "INBOX", 8).unwrap(), None);
}

#[test]
fn classify_round_trip_places_files_and_tags() {
    let mut store = temp_store("roundtrip");
    store
        .upsert_messages(&[
            message(1, "notifications@github.com", "[keyframe/app] Run succeeded", "ok"),
            message(2, "hello@shop.example", "Your order", "thanks"),
        ])
        .unwrap();

    let rules = parse_rules_str(
        r"from:notifications@github.com subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\] Run succeeded/ -> file ${org}/${repo}/Run Succeeded, tag ci, mark read
",
    )
    .unwrap();

    let facts = store.load_facts().unwrap();
    assert_eq!(facts.len(), 2);
    let outcomes: Vec<_> = facts
        .iter()
        .map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000)))
        .collect();
    store.apply_outcomes(&outcomes).unwrap();

    let folders = store.folders_with_counts().unwrap();
    let paths: Vec<&str> = folders.iter().map(|(p, _)| p.as_str()).collect();
    assert!(paths.contains(&"INBOX"), "{paths:?}");
    assert!(paths.contains(&"keyframe/app/Run Succeeded"), "{paths:?}");

    // Both messages keep the default INBOX placement; one is also filed.
    let inbox = folders.iter().find(|(p, _)| p == "INBOX").unwrap().1;
    assert_eq!(inbox, 2);
    let filed = store.list_folder("keyframe/app/Run Succeeded", 50).unwrap();
    assert_eq!(filed.len(), 1);
    assert_eq!(filed[0].from_addr, "notifications@github.com");

    let tags = store.tags_of(filed[0].id).unwrap();
    assert_eq!(tags, vec!["ci"]);
    assert_eq!(store.get_message(filed[0].id).unwrap().unwrap().tags, vec!["ci"]);

    // `mark read` reached the flags column: reload facts and check.
    let facts = store.load_facts().unwrap();
    let github = facts
        .iter()
        .find(|(_, f)| f.from_addr == "notifications@github.com")
        .unwrap();
    assert!(github.1.seen);
    let other = facts.iter().find(|(_, f)| f.from_addr == "hello@shop.example").unwrap();
    assert!(!other.1.seen);
    let listed = store.list_recent(10).unwrap();
    let github = listed
        .iter()
        .find(|row| row.from_addr == "notifications@github.com")
        .unwrap();
    assert!(!github.unread);
    let other = listed.iter().find(|row| row.from_addr == "hello@shop.example").unwrap();
    assert!(other.unread);
}

#[test]
fn synchronized_server_folders_are_immediately_browsable() {
    let mut store = temp_store("server-folders");
    let inbox = message(1, "inbox@example.com", "inbox", "body");
    let mut archive = message(2, "archive@example.com", "archive", "body");
    archive.imap_folder = "Archive/2025".into();
    store
        .replace_imap_folders("1",
            &["INBOX".into(), "Archive/2025".into(), "Empty".into()],
            &[],
            &[],
        )
        .unwrap();
    store.upsert_messages(&[inbox, archive]).unwrap();

    let folders = store.folders_with_counts().unwrap();
    assert!(folders.contains(&("INBOX".into(), 1)));
    assert!(folders.contains(&("Archive/2025".into(), 1)));
    assert!(folders.contains(&("Empty".into(), 0)));

    let rows = store.list_folder("Archive", 10).unwrap();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].subject, "archive");
}

/// Hidden folders (`hidden_folders`) are synchronized like any other folder;
/// the only difference is that the folder list leaves them out.
#[test]
fn hidden_folders_keep_their_mail_but_leave_the_folder_list() {
    let mut store = temp_store("hidden-folders");
    let inbox = message(1, "inbox@example.com", "inbox", "body");
    let mut archived = message(2, "list@example.com", "archived", "body");
    archived.imap_folder = "[Gmail]/All Mail".into();
    store
        .replace_imap_folders("1", &["INBOX".into()], &["[Gmail]/All Mail".into()], &[])
        .unwrap();
    store.upsert_messages(&[inbox, archived]).unwrap();

    let listed: Vec<String> =
        store.folders_with_counts().unwrap().into_iter().map(|(path, _)| path).collect();
    assert!(listed.contains(&"INBOX".to_string()), "{listed:?}");
    assert!(!listed.contains(&"[Gmail]/All Mail".to_string()), "{listed:?}");
    let per_account = store.account_folder_paths("1").unwrap();
    assert!(!per_account.contains(&"[Gmail]/All Mail".to_string()), "{per_account:?}");

    // The mail itself is stored, counted, browsable, and the folder stays a
    // move target.
    assert_eq!(store.account_unread_count("1").unwrap(), 2);
    let subjects: Vec<String> =
        store.list_account("1", 10).unwrap().into_iter().map(|row| row.subject).collect();
    assert!(subjects.contains(&"archived".to_string()), "{subjects:?}");
    assert_eq!(store.list_folder("[Gmail]/All Mail", 10).unwrap().len(), 1);
    assert!(store.server_folders("1").unwrap().contains(&"[Gmail]/All Mail".to_string()));
}

/// Classification mirrors server folders of rule-uncovered messages into the
/// derived folder table; that mirror must not bring a hidden folder back
/// into the folder list.
#[test]
fn classification_does_not_resurrect_hidden_folders() {
    let mut store = temp_store("hidden-derived");
    let inbox = message(1, "inbox@example.com", "inbox", "body");
    let mut listed = message(2, "list@example.com", "listed", "body");
    listed.imap_folder = "Lists".into();
    store.replace_imap_folders("1", &["INBOX".into()], &["Lists".into()], &[]).unwrap();
    store.upsert_messages(&[inbox, listed]).unwrap();
    // No rule covers either message: both get default placements, which
    // creates derived twins of their server folders.
    store.apply_outcomes(&[]).unwrap();

    let listed: Vec<String> =
        store.folders_with_counts().unwrap().into_iter().map(|(path, _)| path).collect();
    assert!(listed.contains(&"INBOX".to_string()), "{listed:?}");
    assert!(!listed.contains(&"Lists".to_string()), "{listed:?}");
    let per_account = store.account_folder_paths("1").unwrap();
    assert!(per_account.contains(&"INBOX".to_string()), "{per_account:?}");
    assert!(!per_account.contains(&"Lists".to_string()), "{per_account:?}");

    // The folder and its mail stay browsable; only the listing skips it.
    assert_eq!(store.list_folder("Lists", 10).unwrap().len(), 1);

    // Un-hiding brings the folder back, derived twin and all.
    store.set_hidden_folders("1", &[]).unwrap();
    let listed: Vec<String> =
        store.folders_with_counts().unwrap().into_iter().map(|(path, _)| path).collect();
    assert!(listed.contains(&"Lists".to_string()), "{listed:?}");
}

/// Editing `hidden_folders` reaches the folder list without waiting for a
/// sync pass to rediscover the folders.
#[test]
fn folder_visibility_is_reflagged_in_place() {
    let mut store = temp_store("hidden-reflag");
    store
        .replace_imap_folders("1", &["INBOX".into(), "Lists".into()], &[], &["Spam".into()])
        .unwrap();
    let shown = |store: &EmailStore| -> Vec<String> { store.account_folder_paths("1").unwrap() };
    assert_eq!(shown(&store), vec!["INBOX", "Lists"]);

    store.set_hidden_folders("1", &["Lists".into()]).unwrap();
    assert_eq!(shown(&store), vec!["INBOX"]);

    // Dropping the pattern brings the folder straight back.
    store.set_hidden_folders("1", &[]).unwrap();
    assert_eq!(shown(&store), vec!["INBOX", "Lists"]);

    // An ignored folder is nobody's hidden folder: it stays unsynchronized
    // and off the list, and the folders around it are untouched.
    store.set_hidden_folders("1", &["Spam".into()]).unwrap();
    assert_eq!(shown(&store), vec!["INBOX", "Lists"]);
    assert!(store.server_folders("1").unwrap().contains(&"Spam".to_string()));
}

/// The window moves its own counts the moment a message is marked, so the
/// store has to name every count that message is in — the server folder and
/// each folder a rule filed it into — whatever its flags say today.
#[test]
fn unread_count_sites_name_the_server_and_derived_folders_of_a_message() {
    let mut store = temp_store("unread-sites");
    let unread = message(1, "unread@example.com", "unread", "body");
    let mut read = message(2, "read@example.com", "read", "body");
    read.flags.seen = true;
    store.replace_imap_folders("1", &["INBOX".into()], &[], &[]).unwrap();
    store.upsert_messages(&[unread, read]).unwrap();
    let rules = parse_rules_str("from:unread@example.com -> file Work/Clients\n").unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> = facts
        .iter()
        .map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000)))
        .collect();
    store.apply_outcomes(&outcomes).unwrap();
    let ids: Vec<i64> = store.list_account("1", 10).unwrap().into_iter().map(|row| row.id).collect();

    // The filed message is counted in the server folder and in the folder
    // the rule filed it into; the other only in the server folder. Both are
    // named — which of them a mark actually moves is the window's to decide,
    // from the rows it has painted.
    let sites = store.count_sites(&ids).unwrap();
    assert_eq!(sites.len(), 2, "{sites:?}");
    let mut paths: Vec<Vec<String>> = sites
        .iter()
        .map(|site| {
            assert_eq!(site.account, "1");
            let mut paths = site.paths.clone();
            paths.sort();
            paths
        })
        .collect();
    paths.sort();
    assert_eq!(
        paths,
        vec![
            vec!["INBOX".to_string()],
            vec!["INBOX".to_string(), "Work/Clients".to_string()],
        ]
    );
}

#[test]
fn account_root_and_folders_only_list_that_accounts_messages() {
    let mut store = temp_store("account-scope");
    let personal = message(1, "personal@example.com", "personal", "body");
    let mut read = message(2, "read@example.com", "read", "body");
    read.flags.seen = true;
    read.date = 1_759_999_999;
    let mut work = message(1, "work@example.com", "work", "body");
    work.account = "2".to_string();
    store.replace_imap_folders("1", &["INBOX".into()], &[], &[]).unwrap();
    store.replace_imap_folders("2", &["INBOX".into()], &[], &[]).unwrap();
    store.upsert_messages(&[personal, read, work]).unwrap();

    assert_eq!(store.account_unread_count("1").unwrap(), 1);
    assert_eq!(store.account_folder_paths("1").unwrap(), vec!["INBOX"]);
    assert_eq!(store.list_account("1", 10).unwrap()[0].subject, "personal");
    assert_eq!(store.list_account_folder("2", "INBOX", 10).unwrap()[0].subject, "work");
}

#[test]
fn list_rows_expose_unread_and_flagged_state() {
    let mut store = temp_store("list-flags");
    let mut flagged = message(1, "flagged@example.com", "flagged", "body");
    flagged.flags.seen = true;
    flagged.flags.flagged = true;
    store.upsert_messages(&[
        flagged,
        message(2, "unread@example.com", "unread", "body"),
    ])
    .unwrap();

    let rows = store.list_recent(10).unwrap();
    let flagged = rows.iter().find(|row| row.subject == "flagged").unwrap();
    assert!(!flagged.unread);
    assert!(flagged.flagged);
    let unread = rows.iter().find(|row| row.subject == "unread").unwrap();
    assert!(unread.unread);
    assert!(!unread.flagged);
}

#[test]
fn direct_flag_changes_update_only_requested_state_and_messages() {
    let mut store = temp_store("direct-flags");
    let mut already_flagged = message(1, "one@example.com", "one", "body");
    already_flagged.flags.flagged = true;
    store
        .upsert_messages(&[
            already_flagged,
            message(2, "two@example.com", "two", "body"),
            message(3, "three@example.com", "three", "body"),
        ])
        .unwrap();
    let rows = store.list_recent(10).unwrap();
    let id = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap().id;

    store.set_message_flags(&[id("one"), id("two")], Some(true), None, None).unwrap();
    store.set_message_flags(&[id("two")], Some(false), Some(true), None).unwrap();

    let rows = store.list_recent(10).unwrap();
    let row = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap();
    assert!(!row("one").unread);
    assert!(row("one").flagged, "changing read state must preserve flagged state");
    assert!(row("two").unread);
    assert!(row("two").flagged);
    assert!(row("three").unread);
    assert!(!row("three").flagged);

    store.toggle_message_flagged(&[id("one"), id("three")]).unwrap();
    let rows = store.list_recent(10).unwrap();
    let row = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap();
    assert!(!row("one").flagged);
    assert!(row("two").flagged);
    assert!(row("three").flagged);

    store.toggle_message_flagged(&[id("three")]).unwrap();
    let rows = store.list_recent(10).unwrap();
    assert!(!rows.iter().find(|row| row.subject == "three").unwrap().flagged);
}

#[test]
fn a_rule_can_set_a_numbered_flag_and_two_that_disagree_set_none() {
    let mut store = temp_store("rule-numbered-flags");
    store
        .upsert_messages(&[
            message(1, "boss@example.com", "from the boss", "body"),
            message(2, "argue@example.com", "two rules want it", "body"),
        ])
        .unwrap();
    let rules = parse_rules_str(
        "from:boss@example.com -> flag 4\n         from:argue@example.com -> flag 2\n         from:argue@example.com -> flag 6\n",
    )
    .unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> =
        facts.iter().map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000))).collect();
    store.apply_outcomes(&outcomes).unwrap();

    let rows = store.list_recent(10).unwrap();
    let row = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap();
    assert!(row("from the boss").flagged);
    assert_eq!(row("from the boss").flag_color, 4);
    // Two rules asking for different numbers is a conflict, and a conflict
    // withholds the flag entirely rather than picking one.
    assert!(!row("two rules want it").flagged);
    assert_eq!(row("two rules want it").flag_color, 0);
}

#[test]
fn a_numbered_flag_is_stored_beside_the_flag_and_the_queue_carries_it() {
    let mut store = temp_store("numbered-flags");
    store
        .upsert_messages(&[
            message(1, "one@example.com", "one", "body"),
            message(2, "two@example.com", "two", "body"),
        ])
        .unwrap();
    let rows = store.list_recent(10).unwrap();
    let id = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap().id;

    store.set_message_flags(&[id("one")], None, Some(true), Some(4)).unwrap();
    let rows = store.list_recent(10).unwrap();
    let row = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap();
    assert!(row("one").flagged);
    assert_eq!(row("one").flag_color, 4);
    assert_eq!(row("two").flag_color, 0);

    // The push queue carries the number, so the server hears about it.
    let queued = owed_flags(&store, "1", "INBOX");
    let queued = queued.iter().find(|event| event.message_id == Some(id("one")) && event.kind == EventKind::FlagColor).unwrap();
    assert_eq!(queued.color(), Some(4));

    // Recoloring replaces the number rather than adding to it.
    store.set_message_flags(&[id("one")], None, Some(true), Some(7)).unwrap();
    assert_eq!(
        store.list_recent(10).unwrap().iter().find(|row| row.subject == "one").unwrap().flag_color,
        7
    );

    // Toggling lands on the plain flag both ways: off, then on with no number.
    store.toggle_message_flagged(&[id("one")]).unwrap();
    let rows = store.list_recent(10).unwrap();
    let one = rows.iter().find(|row| row.subject == "one").unwrap();
    assert!(!one.flagged);
    assert_eq!(one.flag_color, 0);
    store.toggle_message_flagged(&[id("one")]).unwrap();
    let rows = store.list_recent(10).unwrap();
    let one = rows.iter().find(|row| row.subject == "one").unwrap();
    assert!(one.flagged);
    assert_eq!(one.flag_color, 0);
}

#[test]
fn a_numbered_flag_survives_a_server_snapshot_that_has_not_caught_up() {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-numbered-flag-overlay.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut store = EmailStore::open(&path).unwrap();
    store.upsert_messages(&[message(42, "one@example.com", "one", "body")]).unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    store.set_message_flags(&[id], None, Some(true), Some(5)).unwrap();
    // The server still reports the message as it was before the mark.
    store.update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())]).unwrap();

    let row = store.list_recent(1).unwrap().remove(0);
    assert!(row.flagged, "the flag itself is held against the stale snapshot");
    assert_eq!(row.flag_color, 5, "and so is its number");
}

#[test]
fn user_flag_changes_survive_restart_and_stale_server_refresh() {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-pending-flags.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut store = EmailStore::open(&path).unwrap();
    store
        .upsert_messages(&[message(42, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    store.set_message_flags(&[id], Some(true), Some(true), None).unwrap();
    drop(store);

    let mut reopened = EmailStore::open(&path).unwrap();
    // The server still reports its old flags during the next refresh.
    reopened
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())])
        .unwrap();
    let row = reopened.list_recent(1).unwrap().remove(0);
    assert!(!row.unread);
    assert!(row.flagged);

    assert!(reopened.owed_events("2").unwrap().is_empty());
    let pending = owed_flags(&reopened, "1", "INBOX");
    assert_eq!(pending.len(), 2, "one event per flag");
    assert!(pending.iter().all(|event| event.uid == 42));
    assert_eq!(pending.iter().find_map(|event| event.read()), Some(true));
    assert_eq!(pending.iter().find_map(|event| event.flagged()), Some(true));

    // Sending the change stops it owing a push, but it stays the message's
    // state until a snapshot shows the server carrying it.
    reopened.confirm_events(&pending).unwrap();
    assert!(owed_flags(&reopened, "1", "INBOX").is_empty());
    reopened
        .update_flags("1",
            "INBOX",
            7,
            &[(42, MessageFlags { seen: true, flagged: true, ..Default::default() })],
        )
        .unwrap();
    let row = reopened.list_recent(1).unwrap().remove(0);
    assert!(!row.unread);
    assert!(row.flagged);
}

/// The `m u` race: the mark worker pushes the change to the server while a
/// synchronization pass holds a flags snapshot fetched before that push.
/// Applying that stale snapshot must not undo the user's change; the app is
/// the message's read state until the server is seen carrying it.
#[test]
fn pushed_but_unconfirmed_flags_survive_an_in_flight_stale_refresh() {
    let mut store = settled_store("stale-refresh-race");
    let mut seen = message(42, "one@example.com", "one", "body");
    seen.flags.seen = true;
    store.upsert_messages(&[seen]).unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    // `m u`: local write plus durable queue entry; the mark worker pushes it.
    store.set_message_flags(&[id], Some(false), None, None).unwrap();
    let pushed = owed_flags(&store, "1", "INBOX");
    assert_eq!(pushed.len(), 1);
    store.confirm_events(&pushed).unwrap();

    // A pass that fetched INBOX before the push applies its stale snapshot.
    store
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags { seen: true, ..Default::default() })])
        .unwrap();
    assert!(
        store.list_recent(1).unwrap()[0].unread,
        "a stale server snapshot must not undo a pushed-but-unconfirmed unread"
    );
    // Disagreeing with a change it was already sent puts the server back in
    // debt: the pass pushes again rather than adopting what it reported.
    assert!(store.owes_push("1").unwrap());
    let repushed = owed_flags(&store, "1", "INBOX");
    assert_eq!(repushed.len(), 1);
    assert_eq!(repushed[0].read(), Some(false));
    store.confirm_events(&repushed).unwrap();

    // The next refresh reports flags fetched after that push: the server has
    // the user's state, so the change is retired.
    store
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())])
        .unwrap();
    assert!(store.list_recent(1).unwrap()[0].unread);
    assert!(!store.owes_push("1").unwrap());
}

/// `m u`, `m r`, `m u`, `m r` faster than the pushes behind it. Confirming a
/// push by value alone would retire the mark made while it was in flight
/// whenever the toggle had returned to the pushed value, leaving the message
/// with no local state to defend it — and the next server snapshot deciding
/// what the user had marked.
#[test]
fn a_mark_made_during_a_push_survives_a_toggle_back_to_the_pushed_value() {
    let mut store = temp_store("toggled-during-push");
    store
        .upsert_messages(&[message(42, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    // `m u`, and the push that carries it takes the queue snapshot here.
    store.set_message_flags(&[id], Some(false), None, None).unwrap();
    let in_flight = owed_flags(&store, "1", "INBOX");

    // `m r`, `m u` land while that push is still out: same value, later mark.
    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    store.set_message_flags(&[id], Some(false), None, None).unwrap();

    store.confirm_events(&in_flight).unwrap();
    assert!(
        store.owes_push("1").unwrap(),
        "marks made after the pushed one still owe the server a push"
    );

    // The server, which only ever heard the first push, reports the state it
    // had before any of this — the message stays as the user last left it.
    store
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags { seen: true, ..Default::default() })])
        .unwrap();
    assert!(store.list_recent(1).unwrap()[0].unread);
}

/// Another client changing a message is not the stale-snapshot race: after
/// the app has pushed its state twice and been contradicted twice, the
/// message is handed over rather than pushed back at forever.
#[test]
fn a_server_that_keeps_disagreeing_takes_the_message_back() {
    let mut store = settled_store("persistent-disagreement");
    store
        .upsert_messages(&[message(42, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    // Each round: the app pushes "read", the server answers "unread".
    for _ in 0..2 {
        let pending = owed_flags(&store, "1", "INBOX");
        assert_eq!(pending.len(), 1);
        store.confirm_events(&pending).unwrap();
        store.update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())]).unwrap();
    }
    assert!(
        store.list_recent(1).unwrap()[0].unread,
        "the other client's unread state stands once the app has stopped arguing"
    );
    assert!(!store.owes_push("1").unwrap());
}

/// The grace window: for `EVENT_GRACE` after a mark, the app answers for the
/// message by itself. A run of `m u` `m r` puts several snapshots in flight
/// at once, and the revision and dispute machinery can only compare what the
/// two sides *said* — not who said it last. Inside the window a snapshot is
/// not consulted at all, however many arrive and whatever they claim.
#[test]
fn a_just_marked_message_ignores_every_snapshot_in_its_grace_window() {
    let mut store = temp_store("grace-window");
    store
        .upsert_messages(&[message(42, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    // `m r`, pushed and confirmed — the state the app has just asserted.
    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    let pushed = owed_flags(&store, "1", "INBOX");
    store.confirm_events(&pushed).unwrap();

    // Snapshots contradicting it keep arriving. Without the window the
    // second would reach the dispute limit and hand the message over.
    for _ in 0..3 {
        store.update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())]).unwrap();
        assert!(
            !store.list_recent(1).unwrap()[0].unread,
            "a message marked read seconds ago is the app's, not the server's"
        );
    }
    // Nothing was disputed, so nothing was re-pushed: the app already sent
    // this state and the window says the disagreement means nothing yet.
    assert!(!store.owes_push("1").unwrap());

    // A message the user has *not* just touched is settled by the same
    // snapshot as always — the window is per message, not a global pause.
    store
        .upsert_messages(&[message(43, "two@example.com", "two", "body")])
        .unwrap();
    store
        .update_flags("1", "INBOX", 7, &[(43, MessageFlags { seen: true, ..Default::default() })])
        .unwrap();
    let two = store.list_recent(2).unwrap().into_iter().find(|row| row.subject == "two").unwrap();
    assert!(!two.unread);
}

/// The window holds the assertion open rather than settling it early: a
/// server agreeing inside the window has not been *checked* against, so the
/// message stays the app's until a snapshot from outside the window says so.
#[test]
fn agreement_inside_the_window_leaves_the_assertion_standing() {
    let mut store = temp_store("grace-agreement");
    store
        .upsert_messages(&[message(42, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    store.set_message_flags(&[id], Some(true), None, None).unwrap();
    let pushed = owed_flags(&store, "1", "INBOX");
    store.confirm_events(&pushed).unwrap();
    store
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags { seen: true, ..Default::default() })])
        .unwrap();
    assert!(!store.list_recent(1).unwrap()[0].unread);

    // Past the window the same agreeing snapshot retires it, and a later
    // disagreement is then the server's to make.
    store.set_event_grace(std::time::Duration::ZERO);
    store
        .update_flags("1", "INBOX", 7, &[(42, MessageFlags { seen: true, ..Default::default() })])
        .unwrap();
    store.update_flags("1", "INBOX", 7, &[(42, MessageFlags::default())]).unwrap();
    assert!(
        store.list_recent(1).unwrap()[0].unread,
        "with the assertion retired, an unread message is unread"
    );
}

/// Folders dropped from a sync pass — ignored by configuration or deleted
/// on the server — are purged from the store automatically. The local copy
/// of a move into such a folder survives while the move is queued, and goes
/// once the move has reached the server. Local drafts are never purged.
#[test]
fn rows_of_ignored_or_deleted_folders_are_purged_placeholders_kept() {
    let mut store = temp_store("purge-ignored");
    let mut archived = message(5, "b@example.com", "old archived", "body");
    archived.imap_folder = "Archive".into();
    store
        .upsert_messages(&[
            message(1, "a@example.com", "inbox mail", "body"),
            message(2, "c@example.com", "archived locally", "body"),
            archived,
        ])
        .unwrap();
    let rows = store.list_recent(10).unwrap();
    let id = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap().id;
    // A local move into the ignored folder: UID shed until (never) synced.
    store.move_messages(&[id("archived locally")], "1", "Archive").unwrap();

    let purged = store.remove_messages_outside_folders("1", &["INBOX".to_string()]).unwrap();
    assert_eq!(purged, 1);

    let subjects: Vec<String> =
        store.list_recent(10).unwrap().into_iter().map(|row| row.subject).collect();
    assert!(subjects.contains(&"inbox mail".to_string()));
    assert!(
        subjects.contains(&"archived locally".to_string()),
        "local-move placeholders must survive the purge"
    );
    assert!(!subjects.contains(&"old archived".to_string()));

    // Idempotent once clean.
    assert_eq!(store.remove_messages_outside_folders("1", &["INBOX".to_string()]).unwrap(), 0);

    let draft = b"From: me@example.com\r\nSubject: unsent\r\n\r\nNot yet.\r\n";
    store.save_draft("1", "/Drafts", draft, None).unwrap();

    // The move reached the server and its grace window has passed: nothing
    // will ever sync the copy back.
    store.confirm_events(&store.owed_events("1").unwrap()).unwrap();
    assert_eq!(store.remove_messages_outside_folders("1", &["INBOX".to_string()]).unwrap(), 0, "held through the window");
    store.set_event_grace(std::time::Duration::ZERO);
    assert_eq!(store.remove_messages_outside_folders("1", &["INBOX".to_string()]).unwrap(), 1);
    let subjects: Vec<String> =
        store.list_recent(10).unwrap().into_iter().map(|row| row.subject).collect();
    assert!(!subjects.contains(&"archived locally".to_string()));
    assert_eq!(store.imap_folder_message_count("1", "Drafts").unwrap(), 1);
}

/// Search leaves out mail in the trash and in ignored folders, and keeps
/// hidden folders searchable. Naming a folder with `in:` reaches any of them.
#[test]
fn search_skips_trash_and_ignored_folders_unless_named() {
    let mut store = temp_store("search-trash");
    let in_folder = |uid, folder: &str| {
        let mut m = message(uid, "a@example.com", &format!("invoice {folder}"), "body");
        m.imap_folder = folder.into();
        m
    };
    store
        .upsert_messages(&[
            in_folder(1, "INBOX"),
            in_folder(2, "Trash"),
            in_folder(3, "Lists"),
            in_folder(4, "Old"),
        ])
        .unwrap();
    store
        .replace_imap_folders(
            "1",
            &["INBOX".to_string(), "Trash".to_string()],
            &["Lists".to_string()],
            &["Old".to_string()],
        )
        .unwrap();

    let subjects = |query: &str| -> Vec<String> {
        let mut subjects: Vec<String> = inboxctl::rules::query::run_search(&store, query, 50, 1_800_000_000)
            .unwrap()
            .into_iter()
            .map(|row| row.subject)
            .collect();
        subjects.sort();
        subjects
    };
    assert_eq!(subjects("invoice"), ["invoice INBOX", "invoice Lists"]);
    assert_eq!(subjects(""), ["invoice INBOX", "invoice Lists"]);
    assert_eq!(subjects("invoice in:Trash"), ["invoice Trash"]);
    assert_eq!(subjects("in:Old"), ["invoice Old"]);
}

/// Server-side moves and deletes (another client, a server rule) expunge a
/// folder's copy; reconciliation must drop the matching local rows — and
/// rows from a voided UIDVALIDITY — while keeping live messages and the
/// UID-less placeholders of local moves still awaiting their server copy.
#[test]
fn absent_and_void_uidvalidity_rows_are_removed_live_rows_kept() {
    let mut store = temp_store("expunge-reconcile");
    let mut void = message(9, "old@example.com", "void incarnation", "body");
    void.uidvalidity = 6;
    store
        .upsert_messages(&[
            message(1, "a@example.com", "kept", "body"),
            message(2, "b@example.com", "moved away on server", "body"),
            message(3, "c@example.com", "moved locally", "body"),
            void,
        ])
        .unwrap();
    let rows = store.list_recent(10).unwrap();
    let id = |subject: &str| rows.iter().find(|row| row.subject == subject).unwrap().id;
    // A local move's placeholder: filed under the target with its UID shed
    // until the target folder's sync delivers the server's copy.
    store.move_messages(&[id("moved locally")], "1", "Trash").unwrap();

    assert_eq!(store.count_synced_messages("1", "INBOX").unwrap(), 3);

    // The server inventory holds only UID 1: UID 2 was expunged, the
    // uidvalidity-6 row belongs to a voided incarnation.
    let removed = store.remove_absent_messages("1", "INBOX", 7, (1, 2), &[1]).unwrap();
    assert_eq!(removed, 2);
    assert_eq!(store.count_synced_messages("1", "INBOX").unwrap(), 1);

    // An empty Trash inventory must not drop the UID-less placeholder.
    assert_eq!(
        store.remove_absent_messages("1", "Trash", 7, (1, u32::MAX), &[]).unwrap(),
        0
    );

    let subjects: Vec<String> =
        store.list_recent(10).unwrap().into_iter().map(|row| row.subject).collect();
    assert!(subjects.contains(&"kept".to_string()));
    assert!(subjects.contains(&"moved locally".to_string()));
    assert!(!subjects.contains(&"moved away on server".to_string()));
    assert!(!subjects.contains(&"void incarnation".to_string()));
}

#[test]
fn direct_flag_changes_wait_for_a_concurrent_writer() {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-locked-flags.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut store = EmailStore::open(&path).unwrap();
    store
        .upsert_messages(&[message(1, "one@example.com", "one", "body")])
        .unwrap();
    let id = store.list_recent(1).unwrap()[0].id;

    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    let worker_path = path.clone();
    let worker = std::thread::spawn(move || {
        let mut worker_store = EmailStore::open(worker_path).unwrap();
        worker_store.set_message_flags(&[id], Some(true), None, None).unwrap();
    });
    std::thread::sleep(std::time::Duration::from_millis(50));
    writer.execute_batch("COMMIT").unwrap();
    worker.join().unwrap();

    let rows = store.list_recent(1).unwrap();
    assert!(!rows[0].unread);
}

/// The window's own connection is read-only, and the whole point of that is
/// that a reader is never made to wait for a writer. A writer holding an
/// open transaction — a synchronization pass, a mark, a draft — must not
/// hold up anything the window draws.
#[test]
fn a_read_only_store_answers_while_a_writer_holds_the_lock() {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-test-{}-reader-not-blocked.db",
        std::process::id()
    ));
    let _ = std::fs::remove_file(&path);
    let mut store = EmailStore::open(&path).unwrap();
    store
        .upsert_messages(&[message(1, "one@example.com", "one", "body")])
        .unwrap();

    let reader = EmailStore::open_read_only(&path).unwrap();

    // A writer that has taken the lock and written inside it, so the
    // transaction is holding something and not merely open.
    let writer = rusqlite::Connection::open(&path).unwrap();
    writer.execute_batch("BEGIN IMMEDIATE").unwrap();
    writer
        .execute("UPDATE messages SET subject = 'held' WHERE subject = 'one'", [])
        .unwrap();

    let started = std::time::Instant::now();
    let rows = reader.list_recent(10).unwrap();
    let waited = started.elapsed();

    writer.execute_batch("COMMIT").unwrap();

    assert_eq!(rows.len(), 1);
    // The uncommitted change is not the reader's business; the committed
    // row is what it must still be able to see.
    assert_eq!(rows[0].subject, "one");
    // The busy timeout is measured in tens of seconds. A reader that waited
    // for the writer at all would show up here by orders of magnitude.
    assert!(
        waited < std::time::Duration::from_secs(1),
        "the reader waited {waited:?} for a writer holding the lock"
    );
}

#[test]
fn parent_paths_browse_distinct_messages_from_descendants() {
    let mut store = temp_store("parent-paths");
    store
        .upsert_messages(&[
            message(1, "a@example.com", "alpha", "body"),
            message(2, "b@example.com", "beta", "body"),
            message(3, "c@example.com", "unrelated", "body"),
        ])
        .unwrap();

    let rules = parse_rules_str(
        "from:a@example.com -> file Work, file Work/Alpha, tag projects, tag projects/alpha\n\
         from:b@example.com -> file Work/Beta, tag projects/beta\n\
         from:c@example.com -> file Workshop/Other, tag projects-other/child\n",
    )
    .unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> = facts
        .iter()
        .map(|(id, f)| (*id, classify(&rules, f, 0)))
        .collect();
    store.apply_outcomes(&outcomes).unwrap();

    let folders = store.list_folder("Work", 10).unwrap();
    assert_eq!(
        folders.iter().map(|row| row.subject.as_str()).collect::<Vec<_>>(),
        ["beta", "alpha"]
    );

    let tags = store.list_tag("projects", 10).unwrap();
    assert_eq!(
        tags.iter().map(|row| row.subject.as_str()).collect::<Vec<_>>(),
        ["beta", "alpha"]
    );
}

#[test]
fn reclassify_replaces_derived_state() {
    let mut store = temp_store("reclassify");
    store
        .upsert_messages(&[message(1, "a@example.com", "hello", "body")])
        .unwrap();
    let facts = store.load_facts().unwrap();

    let first = parse_rules_str("from:a@example.com -> file One, tag t1\n").unwrap();
    let outcomes: Vec<_> =
        facts.iter().map(|(id, f)| (*id, classify(&first, f, 0))).collect();
    store.apply_outcomes(&outcomes).unwrap();
    assert!(store.folders_with_counts().unwrap().iter().any(|(p, _)| p == "One"));

    // New ruleset: old folder/tag must vanish, new appear.
    let second = parse_rules_str("from:a@example.com -> file Two, tag t2\n").unwrap();
    let outcomes: Vec<_> =
        facts.iter().map(|(id, f)| (*id, classify(&second, f, 0))).collect();
    store.apply_outcomes(&outcomes).unwrap();

    let folders = store.folders_with_counts().unwrap();
    assert!(!folders.iter().any(|(p, _)| p == "One"), "{folders:?}");
    assert!(folders.iter().any(|(p, _)| p == "Two"));
    let id = store.list_folder("Two", 10).unwrap()[0].id;
    assert_eq!(store.tags_of(id).unwrap(), vec!["t2"]);
}

#[test]
fn facts_expose_headers_and_attachment_flag() {
    let mut store = temp_store("facts");
    let mut msg = message(1, "a@example.com", "s", "b");
    msg.attachments.push(inboxctl::store::NewAttachment {
        mime_type: "application/pdf".into(),
        file_name: Some("invoice.pdf".into()),
        content_id: None,
        size_bytes: 3,
    });
    store.upsert_messages(&[msg]).unwrap();

    let facts = store.load_facts().unwrap();
    let (_, f) = &facts[0];
    assert!(f.has_attachment);
    assert!(f.headers.iter().any(|(n, v)| n == "list-id" && v == "<ci.example.com>"));
    assert_eq!(f.server_folder, "INBOX");
    assert_eq!(f.account, "1");
}

/// Marking a read message unread makes it match `is:unread`, so the rule's
/// folder has to hold it — the state a rule reads is the message's, and only
/// a fresh classification pass writes what that state now implies.
#[test]
fn marking_unread_files_the_message_on_the_next_pass() {
    let mut store = temp_store("mark-unread-files");
    let mut msg = message(1, "a@example.com", "s", "b");
    msg.flags.seen = true;
    store.upsert_messages(&[msg]).unwrap();

    let rules = parse_rules_str("is:unread -> file Unread\n").unwrap();
    let outcomes = inboxctl::rules::query::classify_store(&store, &rules, 1_760_100_000).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    let folders = store.folders_with_counts().unwrap();
    assert!(!folders.iter().any(|(p, _)| p == "Unread"), "{folders:?}");

    let id = store.list_folder("INBOX", 10).unwrap()[0].id;
    store.set_message_flags(&[id], Some(false), None, None).unwrap();

    let outcomes = inboxctl::rules::query::classify_store(&store, &rules, 1_760_100_000).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    let folders = store.folders_with_counts().unwrap();
    assert!(folders.iter().any(|(p, _)| p == "Unread"), "{folders:?}");
    assert_eq!(store.list_folder("Unread", 10).unwrap()[0].id, id);
}

/// A folder a `file` action names is part of the filing scheme, so it is
/// listed while nothing matches it — and it goes when no rule names it and
/// nothing is filed there.
#[test]
fn folders_named_by_a_rule_are_listed_while_empty() {
    let mut store = temp_store("declared-folders");
    let mut msg = message(1, "a@example.com", "s", "b");
    msg.flags.seen = true;
    store.upsert_messages(&[msg]).unwrap();

    let rules = parse_rules_str("is:unread -> file Unread\nfrom:nobody@example.com -> file Ghost\n")
        .unwrap();
    let declared = inboxctl::rules::rules_engine::declared_folders(&rules);
    assert_eq!(declared, vec!["Ghost".to_string(), "Unread".to_string()]);

    store.declare_folders(&declared).unwrap();
    let outcomes = inboxctl::rules::query::classify_store(&store, &rules, 1_760_100_000).unwrap();
    store.apply_outcomes(&outcomes).unwrap();

    // Nothing matches either rule, yet both folders are listed, empty.
    let folders = store.folders_with_counts().unwrap();
    assert_eq!(folders.iter().find(|(p, _)| p == "Unread").map(|(_, c)| *c), Some(0));
    assert_eq!(folders.iter().find(|(p, _)| p == "Ghost").map(|(_, c)| *c), Some(0));
    assert!(store.list_folder("Unread", 10).unwrap().is_empty());

    // Dropping the rule undeclares the folder; the empty row goes with it.
    let fewer = parse_rules_str("is:unread -> file Unread\n").unwrap();
    store.declare_folders(&inboxctl::rules::rules_engine::declared_folders(&fewer)).unwrap();
    let outcomes = inboxctl::rules::query::classify_store(&store, &fewer, 1_760_100_000).unwrap();
    store.apply_outcomes(&outcomes).unwrap();
    let folders = store.folders_with_counts().unwrap();
    assert!(folders.iter().any(|(p, _)| p == "Unread"), "{folders:?}");
    assert!(!folders.iter().any(|(p, _)| p == "Ghost"), "{folders:?}");
}

/// A templated target is not a path until a message expands it, so it is not
/// declared; the folder still appears with the first message filed into it.
#[test]
fn templated_file_targets_are_not_declared() {
    let rules = parse_rules_str(
        "from:notifications@github.com list-id:/^(?<owner>[^\\/ <]+)/ -> file GH/${owner}\n\
         \"Meta Ads\" -> file Race//Ads/Meta/\n",
    )
    .unwrap();
    // The literal target is normalized the same way filing normalizes it.
    assert_eq!(
        inboxctl::rules::rules_engine::declared_folders(&rules),
        vec!["Race/Ads/Meta".to_string()]
    );
}

/// A folder kept off the tree is a folder the rules stay out of: mail that
/// ends up in one is filed and tagged by nothing, so it cannot reach a
/// rules view through a folder the reader chose not to see.
#[test]
fn mail_in_a_folder_off_the_tree_is_filed_by_no_rule() {
    let mut store = temp_store("off-the-tree-derived");
    let mut hidden = message(1, "notifications@github.com", "Run succeeded", "ok");
    hidden.imap_folder = "[Gmail]/All Mail".into();
    let mut ignored = message(2, "notifications@github.com", "Run failed", "oh");
    ignored.imap_folder = "Spam".into();
    store
        .replace_imap_folders(
            "1",
            &["INBOX".into()],
            &["[Gmail]/All Mail".into()],
            &["Spam".into()],
        )
        .unwrap();
    store
        .upsert_messages(&[
            hidden,
            ignored,
            message(3, "notifications@github.com", "Run queued", "hm"),
        ])
        .unwrap();
    let rules = parse_rules_str("from:notifications@github.com -> file CI, tag ci
").unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> = facts
        .iter()
        .map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000)))
        .collect();
    store.apply_outcomes(&outcomes).unwrap();

    let filed = store.list_folder("CI", 10).unwrap();
    assert_eq!(filed.len(), 1, "only the message on the tree");
    assert_eq!(filed[0].subject, "Run queued");
    assert_eq!(store.list_tag("ci", 10).unwrap().len(), 1);

    // Each message still sits in the folder holding it.
    assert_eq!(store.list_folder("[Gmail]/All Mail", 10).unwrap().len(), 1);
    assert_eq!(store.list_folder("Spam", 10).unwrap().len(), 1);
}

/// Deleting mail takes it out of the rule folders it was filed in — the
/// reader is looking at one of those views when they press the key, and a
/// message they just deleted must not stay in it. The move strips the
/// derived state at once, and the reclassification that follows leaves a
/// trashed message with the default outcome, so no rule files it back.
#[test]
fn trashed_messages_leave_the_rule_folders_and_are_not_filed_back() {
    let mut store = temp_store("trash-derived");
    store
        .replace_imap_folders("1", &["INBOX".into()], &[], &["Trash".into()])
        .unwrap();
    store
        .upsert_messages(&[
            message(1, "notifications@github.com", "Run succeeded", "ok"),
            message(2, "notifications@github.com", "Run failed", "oh"),
        ])
        .unwrap();
    let rules =
        parse_rules_str("from:notifications@github.com -> file CI, tag ci\n").unwrap();
    let classify_all = |store: &mut EmailStore| {
        let facts = store.load_facts().unwrap();
        let outcomes: Vec<_> = facts
            .iter()
            .map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000)))
            .collect();
        store.apply_outcomes(&outcomes).unwrap();
    };
    classify_all(&mut store);
    let filed = store.list_folder("CI", 10).unwrap();
    assert_eq!(filed.len(), 2);
    let id = filed
        .iter()
        .find(|row| row.subject == "Run succeeded")
        .unwrap()
        .id;

    store.move_messages(&[id], "1", "Trash").unwrap();

    // Gone from the rule folder the reader was looking at, and from the
    // rule's tag, without waiting for a classification pass.
    let filed = store.list_folder("CI", 10).unwrap();
    assert_eq!(filed.len(), 1);
    assert!(filed.iter().all(|row| row.id != id));
    assert!(store.list_tag("ci", 10).unwrap().iter().all(|row| row.id != id));

    // The pass that follows agrees: the rule does not file it back.
    classify_all(&mut store);
    let filed = store.list_folder("CI", 10).unwrap();
    assert_eq!(filed.len(), 1, "the trashed message stayed out of the rule folder");
    assert!(filed.iter().all(|row| row.id != id));

    // The trash folder's own view still lists it.
    let trash = store.list_folder("Trash", 10).unwrap();
    assert_eq!(trash.len(), 1);
    assert_eq!(trash[0].id, id);
}

/// Classifies every message under `rules_text`, writes the outcomes, and
/// ranks the folders the way a whole-store pass does.
fn file_and_rank(store: &mut EmailStore, rules_text: &str) {
    let rules = parse_rules_str(rules_text).unwrap();
    let facts = store.load_facts().unwrap();
    let outcomes: Vec<_> =
        facts.iter().map(|(id, f)| (*id, classify(&rules, f, 1_760_100_000))).collect();
    store.apply_outcomes(&outcomes).unwrap();
    store.rank_folders(&inboxctl::rules::rules_engine::folder_rankings(&rules)).unwrap();
}

/// Three orgs whose name order and message counts disagree, so a sort has
/// something to say: `beta` holds three, `gamma` two, `alpha` one.
fn org_store(name: &str) -> EmailStore {
    let mut store = temp_store(name);
    let mut uid = 0;
    let mut mail = Vec::new();
    for (org, held) in [("alpha", 1), ("beta", 3), ("gamma", 2)] {
        for _ in 0..held {
            uid += 1;
            mail.push(message(uid, &format!("bot@{org}.example"), "build", "ok"));
        }
    }
    store.upsert_messages(&mail).unwrap();
    store
}

#[test]
fn a_sort_orders_the_folders_its_path_names() {
    let mut store = org_store("sort-count");

    file_and_rank(
        &mut store,
        "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} sort count\n",
    );

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/beta", "GH/gamma", "GH/alpha", "INBOX"]
    );
}

#[test]
fn the_sort_turns_around_when_the_key_is_written_with_a_minus() {
    let mut store = org_store("sort-count-reversed");

    file_and_rank(
        &mut store,
        "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} sort -count\n",
    );

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/alpha", "GH/gamma", "GH/beta", "INBOX"]
    );
}

#[test]
fn a_limit_leaves_the_folders_past_it_out_of_the_list() {
    let mut store = org_store("limit-count");

    file_and_rank(
        &mut store,
        "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} sort count limit 2\n",
    );

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/beta", "GH/gamma", "INBOX"]
    );
    let listed: Vec<String> =
        store.folders_with_counts().unwrap().into_iter().map(|(path, _)| path).collect();
    assert!(!listed.contains(&"GH/alpha".to_string()), "{listed:?}");
}

#[test]
fn a_limit_with_no_sort_keeps_the_first_folders_by_name() {
    let mut store = org_store("limit-by-name");

    file_and_rank(
        &mut store,
        "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} limit 2\n",
    );

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/alpha", "GH/beta", "INBOX"]
    );
}

/// The limit speaks about the folder list, not about the filing: the mail
/// is still where the rule put it, so the folder comes back whole as soon
/// as the rule stops limiting it.
#[test]
fn a_folder_the_limit_left_out_keeps_what_was_filed_there() {
    let mut store = org_store("limit-keeps-mail");
    let rule = "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org}";

    file_and_rank(&mut store, &format!("{rule} sort count limit 2\n"));
    file_and_rank(&mut store, &format!("{rule}\n"));

    let counts = store.folders_with_counts().unwrap();
    assert_eq!(counts.iter().find(|(path, _)| path == "GH/alpha").map(|(_, held)| *held), Some(1));
}

/// The rank moves a folder among its own siblings; every other branch
/// keeps the place its name gives it.
#[test]
fn a_ranked_folder_moves_among_its_siblings_only() {
    let mut store = temp_store("rank-siblings");
    store
        .upsert_messages(&[
            message(1, "bot@ant.example", "build", "ok"),
            message(2, "bot@zoo.example", "build", "ok"),
            message(3, "bot@zoo.example", "build", "ok"),
        ])
        .unwrap();

    file_and_rank(
        &mut store,
        "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} sort count, file Zebra\n",
    );

    // `zoo` holds more than `ant` and leads it; `GH` and `Zebra` are not
    // what the sort spoke about, so they stay in name order around INBOX.
    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/zoo", "GH/ant", "INBOX", "Zebra"]
    );
}

/// New mail re-ranks: the folder that takes the lead is the one holding
/// the most as of this pass, not as of the pass that first ranked them.
#[test]
fn mail_arriving_moves_a_folder_up_the_ranking() {
    let mut store = org_store("rank-follows-the-mail");
    let rule = "from:/@(?<org>[^.]+)\\.example/ -> file GH/${org} sort count limit 2\n";

    file_and_rank(&mut store, rule);
    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/beta", "GH/gamma", "INBOX"]
    );

    store
        .upsert_messages(&[
            message(20, "bot@alpha.example", "build", "ok"),
            message(21, "bot@alpha.example", "build", "ok"),
            message(22, "bot@alpha.example", "build", "ok"),
        ])
        .unwrap();
    file_and_rank(&mut store, rule);

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/alpha", "GH/beta", "INBOX"]
    );
}

/// A message whose subject names the org and the repo it came from, so a
/// two-level templated path has something to expand.
fn build_notice(uid: u32, org: &str, repo: &str) -> NewMessage {
    let mut mail = message(uid, "bot@ci.example", &format!("[{org}/{repo}] build"), "ok");
    mail.headers = vec![("subject".into(), "Subject".into(), mail.subject.clone())];
    mail
}

const TWO_LEVELS: &str = r"subject:/^\[(?<org>[^\/]+)\/(?<repo>[^\]]+)\]/ -> file GH/${org}/${repo}";

/// Both levels a path expands are ordered, the orgs along with the repos:
/// the org holding the newest mail leads the orgs.
#[test]
fn a_date_sort_orders_the_orgs_as_well_as_the_repos() {
    let mut store = temp_store("sort-date-two-levels");
    // The message date rises with the uid, so `old` is behind both repos
    // of `new`, and `b` is the newest of all.
    store
        .upsert_messages(&[
            build_notice(1, "old", "a"),
            build_notice(2, "new", "c"),
            build_notice(3, "new", "b"),
        ])
        .unwrap();

    file_and_rank(&mut store, &format!("{TWO_LEVELS} sort date\n"));

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["GH/new/b", "GH/new/c", "GH/old/a", "INBOX"]
    );
}

/// Owner totals must not outweigh the leading repo's count.
#[test]
fn a_count_sort_orders_orgs_by_their_leading_leaf() {
    let mut store = temp_store("sort-count-two-levels");
    let mut messages = Vec::new();
    for (org, repo, count) in [
        ("torp", "comet-docs", 60),
        ("torp", "quill-runner", 31),
        ("rcorkery", "lumen-service", 78),
        ("abernathy", "ledger-docs", 85),
        ("breitenberg", "cinder-cli", 85),
    ] {
        for _ in 0..count {
            messages.push(build_notice(messages.len() as u32 + 1, org, repo));
        }
    }
    store.upsert_messages(&messages).unwrap();

    file_and_rank(&mut store, &format!("{TWO_LEVELS} sort count\n"));
    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec![
            "GH/abernathy/ledger-docs",
            "GH/breitenberg/cinder-cli",
            "GH/rcorkery/lumen-service",
            "GH/torp/comet-docs",
            "GH/torp/quill-runner",
            "INBOX",
        ]
    );

    file_and_rank(&mut store, &format!("{TWO_LEVELS} sort -count\n"));
    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec![
            "GH/torp/quill-runner",
            "GH/torp/comet-docs",
            "GH/rcorkery/lumen-service",
            "GH/abernathy/ledger-docs",
            "GH/breitenberg/cinder-cli",
            "INBOX",
        ]
    );
}

/// The levels a path spells out name one folder each, so they stay where
/// their names put them: `GH` does not jump the list because the orgs
/// under it are sorted.
#[test]
fn a_literal_level_of_the_path_keeps_its_place() {
    let mut store = temp_store("literal-level-unmoved");
    store
        .upsert_messages(&[build_notice(1, "acme", "app"), message(9, "a@b.example", "hi", "hi")])
        .unwrap();

    file_and_rank(
        &mut store,
        &format!("{TWO_LEVELS} sort count\nfrom:a@b.example -> file Archive\n"),
    );

    assert_eq!(
        store.filed_folder_paths().unwrap(),
        vec!["Archive", "GH/acme/app", "INBOX"]
    );
}

/// The sidebar asks which folders a rule speaks for, so it can leave those
/// alone and let the reader's own order have the rest. Both levels of a
/// two-level path are named, the branches along with the folders.
#[test]
fn the_ranked_paths_name_every_level_the_sort_reached() {
    let mut store = temp_store("ranked-paths");
    store
        .upsert_messages(&[build_notice(1, "acme", "app"), build_notice(2, "acme", "api")])
        .unwrap();

    file_and_rank(&mut store, &format!("{TWO_LEVELS} sort count\n"));

    let mut ranked = store.ranked_folder_paths().unwrap();
    ranked.sort();
    assert_eq!(ranked, vec!["GH/acme", "GH/acme/api", "GH/acme/app"]);
}

/// Nothing is ranked while no rule sorts, so the reader's order has the
/// whole tree to itself.
#[test]
fn a_ruleset_that_sorts_nothing_ranks_no_path() {
    let mut store = temp_store("ranked-paths-none");
    store.upsert_messages(&[build_notice(1, "acme", "app")]).unwrap();

    file_and_rank(&mut store, &format!("{TWO_LEVELS}\n"));

    assert!(store.ranked_folder_paths().unwrap().is_empty());
}

/// Two passes read one folder at once: while the pass that keeps up with the
/// server takes its inventory of the window the store claims to hold, the
/// backfill pass is writing rows below it. Those rows were never asked about
/// and must survive the inventory — without this the backfill's night of
/// work would be deleted by the next pass.
#[test]
fn an_inventory_leaves_rows_below_the_window_it_covered() {
    let mut store = temp_store("expunge-window");
    store
        .upsert_messages(&[
            message(500, "a@example.com", "backfilled", "body"),
            message(1000, "b@example.com", "in the window", "body"),
            message(1001, "c@example.com", "expunged on the server", "body"),
        ])
        .unwrap();

    // The pass searched UID 1000:1001 and the server answered with 1000
    // alone. UID 500 sits below what it asked about.
    let removed = store
        .remove_absent_messages("1", "INBOX", 7, (1000, 1001), &[1000])
        .unwrap();
    assert_eq!(removed, 1);

    let subjects: Vec<String> =
        store.list_recent(10).unwrap().into_iter().map(|row| row.subject).collect();
    assert!(subjects.contains(&"backfilled".to_string()), "{subjects:?}");
    assert!(subjects.contains(&"in the window".to_string()), "{subjects:?}");
    assert!(!subjects.contains(&"expunged on the server".to_string()), "{subjects:?}");
}

/// `file` names no account, so the folder it makes holds what every account
/// filed there and is nobody's: it is not listed under any account.
#[test]
fn a_filed_folder_holds_what_every_account_filed_there() {
    let mut store = temp_store("filed-across-accounts");
    let personal = message(1, "personal@example.com", "personal", "body");
    let mut work = message(2, "work@example.com", "work", "body");
    work.account = "2".to_string();
    store.replace_imap_folders("1", &["INBOX".into()], &[], &[]).unwrap();
    store.replace_imap_folders("2", &["INBOX".into()], &[], &[]).unwrap();
    store.upsert_messages(&[personal, work]).unwrap();

    file_and_rank(&mut store, "is:unread -> file Unread\n");

    assert_eq!(store.filed_folder_paths().unwrap(), vec!["Unread"]);
    for account in ["1", "2"] {
        let listed = store.account_folder_paths(account).unwrap();
        assert_eq!(listed, vec!["INBOX"], "{account}");
    }

    let subjects: Vec<String> =
        store.list_folder("Unread", 10).unwrap().into_iter().map(|row| row.subject).collect();
    assert_eq!(subjects, vec!["work", "personal"]);
    // Narrowed to one account it holds only that account's mail.
    let mine: Vec<String> = store
        .list_account_folder("1", "Unread", 10)
        .unwrap()
        .into_iter()
        .map(|row| row.subject)
        .collect();
    assert_eq!(mine, vec!["personal"]);
}

/// A folder term names that folder wherever it is; the account is a term of
/// its own, and only that one narrows the search to one account.
#[test]
fn a_folder_term_names_that_folder_in_every_account() {
    let mut store = temp_store("folder-term-across-accounts");
    let personal = message(1, "personal@example.com", "personal", "body");
    let mut work = message(2, "work@example.com", "work", "body");
    work.account = "2".to_string();
    store.replace_imap_folders("1", &["INBOX".into()], &[], &[]).unwrap();
    store.replace_imap_folders("2", &["INBOX".into()], &[], &[]).unwrap();
    store.upsert_messages(&[personal, work]).unwrap();

    let subjects = |query: &str| -> Vec<String> {
        inboxctl::rules::query::run_query(&store, query, 10, 1_760_100_000)
            .unwrap()
            .into_iter()
            .map(|row| row.subject)
            .collect()
    };

    assert_eq!(subjects("in:INBOX"), vec!["work", "personal"]);
    assert_eq!(subjects("account:2 in:INBOX"), vec!["work"]);
    assert_eq!(subjects("account:1 folder:INBOX"), vec!["personal"]);
}

/// An account with nothing stored is one whose first synchronization has
/// not brought anything down, which is what the window reports in place of
/// an empty list.
#[test]
fn only_accounts_holding_mail_are_listed_as_stored() {
    let mut store = temp_store("accounts-with-mail");
    assert!(store.accounts_with_messages().unwrap().is_empty());

    let mut second = message(3, "her@example.com", "hello", "hello");
    second.account = "2".to_string();
    store
        .upsert_messages(&[message(1, "him@example.com", "hi", "hi"), second])
        .unwrap();

    let mut stored = store.accounts_with_messages().unwrap();
    stored.sort();
    assert_eq!(stored, vec!["1".to_string(), "2".to_string()]);
}
