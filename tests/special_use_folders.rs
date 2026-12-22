//! Folders identified by the SPECIAL-USE role their server declared,
//! not by the name they carry. A Gmail account whose
//! folders are spelled in another language, or under `[Gmail]/`, has to
//! delete, archive and save drafts to the right places all the same.

use inboxctl::content::email::{MessageFlags, SpecialUse};
use inboxctl::store::{EmailStore, NewMessage};

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!(
        "inboxctl-special-use-{}-{}.db",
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

/// A Polish Gmail account: nothing in the folder names says trash,
/// drafts or archive.
fn localized_gmail(store: &mut EmailStore) {
    store
        .replace_imap_folders_with_roles(
            "1",
            &[
                "INBOX".into(),
                "[Gmail]/Kosz".into(),
                "[Gmail]/Wersje robocze".into(),
                "[Gmail]/Cała poczta".into(),
                "[Gmail]/Wysłane".into(),
            ],
            &[],
            &[],
            &[
                ("[Gmail]/Kosz".into(), SpecialUse::Trash),
                ("[Gmail]/Wersje robocze".into(), SpecialUse::Drafts),
                ("[Gmail]/Cała poczta".into(), SpecialUse::All),
                ("[Gmail]/Wysłane".into(), SpecialUse::Sent),
            ],
        )
        .unwrap();
}

#[test]
fn the_declared_role_names_the_trash_the_drafts_the_sent_and_the_archive() {
    let mut store = temp_store("lookups");
    localized_gmail(&mut store);

    assert_eq!(store.trash_folder("1").unwrap().as_deref(), Some("[Gmail]/Kosz"));
    assert_eq!(
        store.drafts_folder("1").unwrap().as_deref(),
        Some("[Gmail]/Wersje robocze")
    );
    assert_eq!(store.sent_folder("1").unwrap().as_deref(), Some("[Gmail]/Wysłane"));
    // Gmail declares no \Archive; \All is where archiving puts mail there.
    assert_eq!(
        store.archive_folder("1").unwrap().as_deref(),
        Some("[Gmail]/Cała poczta")
    );
}

#[test]
fn a_sent_folder_is_found_by_name_where_the_server_declares_none() {
    let mut store = temp_store("sent-by-name");
    store
        .replace_imap_folders("1", &["INBOX".into(), "Sent Items".into()], &[], &[])
        .unwrap();

    assert_eq!(store.sent_folder("1").unwrap().as_deref(), Some("Sent Items"));
    assert_eq!(store.sent_folder("2").unwrap(), None);
}

#[test]
fn a_declared_archive_wins_over_the_all_mail_folder() {
    let mut store = temp_store("archive-precedence");
    store
        .replace_imap_folders_with_roles(
            "1",
            &["INBOX".into(), "Everything".into(), "Filed".into()],
            &[],
            &[],
            &[
                ("Everything".into(), SpecialUse::All),
                ("Filed".into(), SpecialUse::Archive),
            ],
        )
        .unwrap();

    assert_eq!(store.archive_folder("1").unwrap().as_deref(), Some("Filed"));
}

#[test]
fn a_message_in_the_declared_trash_leaves_the_regular_views() {
    let mut store = temp_store("hidden");
    localized_gmail(&mut store);
    store
        .upsert_messages(&[message("1", "INBOX", 1), message("1", "INBOX", 2)])
        .unwrap();
    let id = store.list_recent(10).unwrap()[0].id;

    store.move_messages(&[id], "1", "[Gmail]/Kosz").unwrap();

    let recent = store.list_recent(10).unwrap();
    assert_eq!(recent.len(), 1);
    assert!(recent.iter().all(|row| row.id != id));
    assert!(store.list_account("1", 10).unwrap().iter().all(|row| row.id != id));
    // The trash's own view still lists it.
    assert_eq!(store.list_folder("[Gmail]/Kosz", 10).unwrap().len(), 1);
}

#[test]
fn a_move_into_the_declared_trash_drops_the_derived_state() {
    let mut store = temp_store("derived");
    localized_gmail(&mut store);
    store.upsert_messages(&[message("1", "INBOX", 1)]).unwrap();
    let id = store.list_recent(10).unwrap()[0].id;
    store.set_manual_tags(id, &["keep".into()], &[]).unwrap();

    store.move_messages(&[id], "1", "[Gmail]/Kosz").unwrap();

    assert!(store.list_tag("keep", 10).unwrap().is_empty());
}

#[test]
fn archiving_skips_what_sits_in_the_declared_trash() {
    let mut store = temp_store("archive-skips-trash");
    localized_gmail(&mut store);
    store
        .upsert_messages(&[
            message("1", "INBOX", 1),
            message("1", "[Gmail]/Kosz", 2),
        ])
        .unwrap();
    let ids: Vec<i64> = ["INBOX", "[Gmail]/Kosz"]
        .iter()
        .flat_map(|folder| store.list_folder(folder, 10).unwrap())
        .map(|row| row.id)
        .collect();
    assert_eq!(ids.len(), 2);

    assert_eq!(store.archive_except_trash(&ids).unwrap(), 1);
    assert_eq!(store.list_folder("[Gmail]/Cała poczta", 10).unwrap().len(), 1);
    assert_eq!(store.list_folder("[Gmail]/Kosz", 10).unwrap().len(), 1);
}

#[test]
fn folders_without_a_declared_role_keep_the_recognition_they_had() {
    let mut store = temp_store("fallback");
    store
        .replace_imap_folders(
            "1",
            &["INBOX".into(), "Trash".into(), "Drafts".into(), "Archive".into()],
            &[],
            &[],
        )
        .unwrap();

    assert_eq!(store.trash_folder("1").unwrap().as_deref(), Some("Trash"));
    assert_eq!(store.drafts_folder("1").unwrap().as_deref(), Some("Drafts"));
    assert_eq!(store.archive_folder("1").unwrap().as_deref(), Some("Archive"));
}

#[test]
fn a_role_is_forgotten_when_the_server_stops_declaring_it() {
    let mut store = temp_store("forgotten");
    localized_gmail(&mut store);
    store
        .replace_imap_folders_with_roles(
            "1",
            &["INBOX".into(), "[Gmail]/Kosz".into()],
            &[],
            &[],
            &[],
        )
        .unwrap();

    assert_eq!(store.trash_folder("1").unwrap(), None);
}
