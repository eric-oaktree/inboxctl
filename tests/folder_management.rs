//! Folders created, renamed and deleted from the pane, and the two ways a
//! folder leaves it: hidden (still synchronized) and ignored (not).

use inboxctl::content::email::MessageFlags;
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-folder-management-{}-{}.db",
        std::process::id(),
        name
    ));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn message(account: &str, folder: &str, uid: u32) -> NewMessage {
    NewMessage {
        account: account.to_string(),
        imap_folder: folder.into(),
        uidvalidity: 7,
        imap_uid: uid,
        rfc_message_id: Some(format!("<{folder}-{uid}@test>")),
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

#[test]
fn a_folder_created_in_the_pane_is_listed_before_the_next_pass() {
    let mut store = temp_store("created");
    store.replace_imap_folders("work", &["INBOX".into()], &[], &[]).unwrap();

    store.add_imap_folder("work", "Work/Clients").unwrap();

    let listed = store.account_folder_paths("work").unwrap();
    assert!(listed.contains(&"Work/Clients".to_string()));
    // Creating the same folder twice is what a second pass does; it neither
    // fails nor doubles the row.
    store.add_imap_folder("work", "Work/Clients").unwrap();
    let again = store.account_folder_paths("work").unwrap();
    assert_eq!(listed, again);
}

#[test]
fn a_deleted_folder_takes_its_mail_and_its_sync_state_with_it() {
    let mut store = temp_store("deleted");
    store
        .replace_imap_folders("work", &["INBOX".into(), "Notes".into()], &[], &[])
        .unwrap();
    store.upsert_messages(&[message("work", "Notes", 1), message("work", "INBOX", 2)]).unwrap();
    store.set_highest_modseq("work", "Notes", 7, 12).unwrap();

    let removed = store.remove_imap_folder("work", "Notes").unwrap();

    assert_eq!(removed, 1);
    assert!(!store.account_folder_paths("work").unwrap().contains(&"Notes".to_string()));
    assert!(store.list_folder("Notes", 10).unwrap().is_empty());
    assert_eq!(store.list_folder("INBOX", 10).unwrap().len(), 1);
    assert_eq!(store.highest_modseq("work", "Notes", 7).unwrap(), None);
}

#[test]
fn a_renamed_folder_carries_its_mail_and_needs_no_second_download() {
    let mut store = temp_store("renamed");
    store.replace_imap_folders("work", &["Notes".into()], &[], &[]).unwrap();
    store.upsert_messages(&[message("work", "Notes", 1)]).unwrap();
    store.set_highest_modseq("work", "Notes", 7, 12).unwrap();

    store.rename_imap_folder("work", "Notes", "Journal").unwrap();

    let listed = store.account_folder_paths("work").unwrap();
    assert!(listed.contains(&"Journal".to_string()));
    assert!(!listed.contains(&"Notes".to_string()));
    assert_eq!(store.list_folder("Journal", 10).unwrap().len(), 1);
    assert_eq!(store.highest_modseq("work", "Journal", 7).unwrap(), Some(12));
    assert_eq!(store.highest_modseq("work", "Notes", 7).unwrap(), None);
}

#[test]
fn a_hidden_folder_leaves_the_pane_and_keeps_its_mail() {
    let mut store = temp_store("hidden");
    store
        .replace_imap_folders("work", &["INBOX".into(), "Notes".into()], &[], &[])
        .unwrap();
    store.upsert_messages(&[message("work", "Notes", 1)]).unwrap();

    store.set_hidden_folders("work", &["Notes".into()]).unwrap();

    assert!(!store.account_folder_paths("work").unwrap().contains(&"Notes".to_string()));
    // Hidden is a presentation choice: the mail is still there, and still a
    // move target.
    assert_eq!(store.list_folder("Notes", 10).unwrap().len(), 1);
    assert!(store.server_folders("work").unwrap().contains(&"Notes".to_string()));
}

#[test]
fn an_ignored_folder_leaves_the_pane_and_stays_a_move_target() {
    let mut store = temp_store("ignored");
    store
        .replace_imap_folders("work", &["INBOX".into(), "Spam".into()], &[], &[])
        .unwrap();

    store.set_ignored_folders("work", &["Spam".into()]).unwrap();

    assert!(!store.account_folder_paths("work").unwrap().contains(&"Spam".to_string()));
    assert!(store.server_folders("work").unwrap().contains(&"Spam".to_string()));
    // The rules stay out of it, the way they stay out of the folders the
    // config file ignores.
    assert!(store.unruled_folders().unwrap().holds("work", "Spam"));
}

#[test]
fn a_folder_no_longer_ignored_comes_back_to_the_pane() {
    let mut store = temp_store("unignored");
    store
        .replace_imap_folders("work", &["INBOX".into()], &[], &["Spam".into()])
        .unwrap();
    assert!(!store.account_folder_paths("work").unwrap().contains(&"Spam".to_string()));

    store.set_ignored_folders("work", &[]).unwrap();

    assert!(store.account_folder_paths("work").unwrap().contains(&"Spam".to_string()));
}

#[test]
fn one_account_ignoring_a_folder_says_nothing_about_another() {
    let mut store = temp_store("per-account");
    store.replace_imap_folders("work", &["INBOX".into(), "Spam".into()], &[], &[]).unwrap();
    store.replace_imap_folders("home", &["INBOX".into(), "Spam".into()], &[], &[]).unwrap();

    store.set_ignored_folders("work", &["Spam".into()]).unwrap();

    assert!(!store.account_folder_paths("work").unwrap().contains(&"Spam".to_string()));
    assert!(store.account_folder_paths("home").unwrap().contains(&"Spam".to_string()));
}
