//! The MCP Send folder: what `send_drafts` puts in it, and what pressing
//! Send Drafts takes out.

use inboxctl::content::email::Account;
use inboxctl::store::EmailStore;
use inboxctl::sync::mcp_send::{FOLDER, file, queue};

const NOW: &str = "Mon, 14 Dec 2026 10:00:00 +0000";

fn temp_store(name: &str) -> EmailStore {
    let path = std::env::temp_dir().join(format!("inboxctl-mcp-send-{}-{name}.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    EmailStore::open(&path).expect("open temp store")
}

fn accounts() -> Vec<Account> {
    let server = |protocol: &str| {
        format!("protocol = \"{protocol}\"\nhost = \"h\"\nport = 587\nsecurity = \"tls\"\nusername = \"u\"\nauth = \"password\"\n")
    };
    let account = format!(
        "name = \"Work\"\nemail_address = \"me@example.test\"\n[incoming]\n{}[outgoing]\n{}",
        server("imap"),
        server("smtp")
    );
    vec![toml::from_str(&account).expect("account should parse")]
}

fn raw(subject: &str, from: &str, to: &str) -> Vec<u8> {
    let cc = if to.is_empty() { "" } else { "Cc: Bob <bob@example.test>\r\n" };
    format!(
        "Date: Mon, 1 Sep 2025 10:00:00 +0000\r\n\
         Message-ID: <{subject}@example.test>\r\n\
         From: {from}\r\n\
         To: {to}\r\n\
         {cc}Subject: {subject}\r\n\
         MIME-Version: 1.0\r\n\
         Content-Type: text/plain; charset=\"utf-8\"\r\n\r\n\
         Hello"
    )
    .into_bytes()
}

fn draft(store: &mut EmailStore, subject: &str) -> i64 {
    store.save_draft("Work", "Drafts", &raw(subject, "Me <me@example.test>", "Anna <anna@example.test>"), None).unwrap()
}

fn waiting(store: &EmailStore) -> Vec<i64> {
    store.list_folder(FOLDER, 10).unwrap().iter().map(|row| row.id).collect()
}

#[test]
fn a_filed_draft_waits_in_the_folder_and_nothing_is_sent() {
    let mut store = temp_store("waits");
    let id = draft(&mut store, "Thursday");
    file(&mut store, &accounts(), id).unwrap();

    assert!(store.filed_folder_paths().unwrap().contains(&FOLDER.to_string()));
    assert!(store.list_folder("Drafts", 10).unwrap().is_empty());
    assert!(store.outbox_due(i64::MAX).unwrap().is_empty());

    // The agent's handle still names the draft, and filing again leaves it.
    let row = store.local_draft_by_message_id("Thursday@example.test").unwrap().unwrap();
    assert_eq!(waiting(&store), [row]);
    file(&mut store, &accounts(), row).unwrap();
    assert_eq!(waiting(&store), [row]);
}

#[test]
fn sending_empties_the_folder_into_the_outbox() {
    let mut store = temp_store("sends");
    for subject in ["First", "Second"] {
        let id = draft(&mut store, subject);
        file(&mut store, &accounts(), id).unwrap();
    }
    let ids = waiting(&store);
    let queued = queue(&mut store, &accounts(), &ids, NOW).unwrap();

    assert_eq!((queued.letters, queued.refused.len()), (2, 0));
    assert!(!store.filed_folder_paths().unwrap().contains(&FOLDER.to_string()));
    let due = store.outbox_due(0).unwrap();
    assert_eq!(due.len(), 2);
    assert_eq!(due[0].envelope.sender, "me@example.test");
    assert_eq!(due[0].envelope.recipients, ["anna@example.test", "bob@example.test"]);
    assert!(String::from_utf8_lossy(&due[0].raw).starts_with(&format!("Date: {NOW}\r\n")));
    // A letter on its way out is out of the agent's reach.
    assert_eq!(store.local_draft_by_message_id("First@example.test").unwrap(), None);
}

#[test]
fn a_draft_the_reader_took_off_the_list_is_not_sent() {
    let mut store = temp_store("left-out");
    for subject in ["Kept", "Deleted"] {
        let id = draft(&mut store, subject);
        file(&mut store, &accounts(), id).unwrap();
    }
    let kept = store.local_draft_by_message_id("Kept@example.test").unwrap().unwrap();
    let deleted = store.local_draft_by_message_id("Deleted@example.test").unwrap().unwrap();
    assert_eq!(queue(&mut store, &accounts(), &[kept], NOW).unwrap().letters, 1);
    assert_eq!(waiting(&store), [deleted]);
}

#[test]
fn a_draft_deleted_to_the_trash_is_not_sent() {
    let mut store = temp_store("trashed");
    store.replace_imap_folders("Work", &["INBOX".into(), "Trash".into()], &[], &[]).unwrap();
    let id = draft(&mut store, "Thursday");
    file(&mut store, &accounts(), id).unwrap();
    let ids = waiting(&store);
    store.delete_to_trash(&accounts(), &ids).unwrap();

    assert!(waiting(&store).is_empty());
    assert_eq!(queue(&mut store, &accounts(), &ids, NOW).unwrap().letters, 0);
    assert!(store.outbox_due(i64::MAX).unwrap().is_empty());
}

#[test]
fn a_draft_that_cannot_be_sent_is_not_filed() {
    let mut store = temp_store("refused");
    let nobody = store.save_draft("Work", "Drafts", &raw("A", "me@example.test", ""), None).unwrap();
    let stranger = store.save_draft("Work", "Drafts", &raw("B", "else@example.test", "anna@example.test"), None).unwrap();
    for id in [nobody, stranger] {
        assert!(file(&mut store, &accounts(), id).is_err());
        assert_eq!(store.get_message(id).unwrap().unwrap().imap_folder.as_deref(), Some("Drafts"));
    }
    assert!(waiting(&store).is_empty());
}

#[test]
fn a_draft_that_cannot_go_stays_and_does_not_hold_up_the_rest() {
    let mut store = temp_store("stays");
    let stranger = store.save_draft("Work", FOLDER, &raw("B", "else@example.test", "anna@example.test"), None).unwrap();
    let good = draft(&mut store, "Good");
    file(&mut store, &accounts(), good).unwrap();
    let ids = waiting(&store);
    let queued = queue(&mut store, &accounts(), &ids, NOW).unwrap();

    assert_eq!(queued.letters, 1);
    assert_eq!(queued.refused[0].0, "B");
    assert_eq!(waiting(&store), [stranger]);
}
