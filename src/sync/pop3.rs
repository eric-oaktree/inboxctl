//! Synchronization of one configured POP3 account into the local store.
//!
//! POP3 is the smallest of the three incoming protocols and the sync is
//! shaped by what it leaves out. A POP3 account has one mailbox, so there is
//! no folder discovery and every message is filed under the account's inbox. The
//! server keeps no per-message state a client may write, so there are no
//! flags to push, no keywords, and no move: a message read in inboxctl is
//! read only in inboxctl. The one identity a message keeps between sessions
//! is its UIDL string, and the store's alias table is what turns that into
//! the message identity the rest of the program already speaks.
//!
//! Deletion is the one change a POP3 client can make upstream, and it is off
//! unless [`crate::content::email::Account::leave_on_server`] is switched off. A DELE
//! only goes out after the message is committed to the store, and only ever
//! for a message this pass downloaded — or one a rule's `delete` removed.

use std::error::Error;

use crate::content::email::{Account, MessageFlags};
use crate::protocol::pop3_client::{self, MessageEntry};
use crate::store::{EmailStore, NewMessage};
use crate::sync::{self, Push};
use crate::protocol::progress::{SyncStage, SyncSummary};

/// The fixed `uidvalidity` POP3 messages are stored under; their `imap_uid`
/// is the per-account alias of the UIDL string.
pub const POP3_UIDVALIDITY: u32 = 1;

/// The single folder a POP3 account has. Spelled the way the IMAP path
/// spells the same role, so the inbox of a POP3 account sorts, queries and
/// renders like every other inbox.
pub const POP3_FOLDER: &str = "INBOX";

/// How many messages are downloaded before the batch is committed and the
/// caller hears about it. A POP3 RETR carries the whole message, so a first
/// pass over a full mailbox is long; committing in batches lets a window
/// show it filling instead of waiting for the end.
const BATCH: usize = 20;

/// What a pass needs from the mailbox. The session implements it; a test
/// drives the same code from a fake mailbox with no socket under it.
pub trait Mailbox {
    /// Every message the mailbox holds right now.
    fn entries(&mut self) -> Result<Vec<MessageEntry>, Box<dyn Error>>;
    /// The full raw message behind one of this session's numbers.
    fn retrieve(&mut self, number: u32) -> Result<Vec<u8>, Box<dyn Error>>;
    /// Marks a message for removal when the session ends.
    fn delete(&mut self, number: u32) -> Result<(), Box<dyn Error>>;
}

impl<S: std::io::Read + std::io::Write> Mailbox for pop3_client::Session<S> {
    fn entries(&mut self) -> Result<Vec<MessageEntry>, Box<dyn Error>> {
        pop3_client::Session::entries(self)
    }

    fn retrieve(&mut self, number: u32) -> Result<Vec<u8>, Box<dyn Error>> {
        pop3_client::Session::retrieve(self, number)
    }

    fn delete(&mut self, number: u32) -> Result<(), Box<dyn Error>> {
        pop3_client::Session::delete(self, number)
    }
}

/// Synchronizes a POP3 account: connect, download what the store is missing,
/// and quit, which is also what commits any deletion the account asked for.
///
/// This is the POP3 path's own entry point. Nothing about it runs through the
/// IMAP folder walk, because there is no second folder to walk to.
pub fn sync_account(
    store: &mut EmailStore,
    account: &Account,
    on_progress: impl FnMut(SyncSummary) -> Result<(), Box<dyn Error>>,
) -> Result<SyncSummary, Box<dyn Error>> {
    sync_account_reporting(store, account, |_| {}, on_progress)
}

/// [`sync_account`], naming each step of the pass as it starts. The window
/// draws a POP3 first run from these: the connection, the credential, and
/// the count climbing as batches commit.
pub fn sync_account_reporting(
    store: &mut EmailStore,
    account: &Account,
    mut on_stage: impl FnMut(SyncStage),
    on_progress: impl FnMut(SyncSummary) -> Result<(), Box<dyn Error>>,
) -> Result<SyncSummary, Box<dyn Error>> {
    let mut session = pop3_client::connect_reporting(account, &mut on_stage)?;
    let summary = sync_mailbox(store, account, &mut session, on_progress)?;
    session.quit()?;
    Ok(summary)
}

/// Settles everything this account owes a server, sending only what POP3
/// can carry.
///
/// A POP3 server keeps no per-message state a client may write and offers
/// one mailbox, so a mark or a move made on POP3 mail is local and stays
/// local: those events are settled without a send, and the message keeps
/// what the reader gave it. A rule's delete is a DELE for every message the
/// mailbox still holds; the server removes them when the session quits. A
/// message the mailbox no longer lists is already gone.
pub fn push_events(
    store: &mut EmailStore,
    account: &Account,
    mailbox: &mut dyn Mailbox,
    entries: &[MessageEntry],
) -> Result<(), Box<dyn Error>> {
    sync::push_owed_events(store, account, &mut |store, push| {
        let Push::Delete { uids, .. } = push else { return Ok(true) };
        for uid in uids {
            let Some(uidl) = store.pop3_uidl(&account.name, *uid)? else { continue };
            if let Some(entry) = entries.iter().find(|entry| entry.uidl == uidl) {
                mailbox.delete(entry.number)?;
            }
        }
        Ok(true)
    })
}

/// One pass over an already-open mailbox.
///
/// A message whose UIDL the store already carries is skipped without being
/// downloaded, which is what keeps a mailbox left on the server from arriving
/// again on every pass. The alias is allocated as the message is committed,
/// so a pass that fails halfway leaves the messages it did commit recognized
/// and the rest still waiting.
pub fn sync_mailbox(
    store: &mut EmailStore,
    account: &Account,
    mailbox: &mut dyn Mailbox,
    mut on_progress: impl FnMut(SyncSummary) -> Result<(), Box<dyn Error>>,
) -> Result<SyncSummary, Box<dyn Error>> {
    store.replace_imap_folders(&account.name, &[POP3_FOLDER.to_string()], &[], &[])?;
    let entries = mailbox.entries()?;
    push_events(store, account, mailbox, &entries)?;
    let mut fresh = Vec::new();
    for entry in &entries {
        if store.pop3_known_uid(&account.name, &entry.uidl)?.is_none() {
            fresh.push(entry.clone());
        }
    }
    crate::debug_log!("{}", crate::labels::diagnostics::message_s_mailbox_not_yet_stored(&account.name, entries.len(), fresh.len()));

    let mut summary = SyncSummary {
        folders: 1,
        // Nothing in the mailbox was recognized, so this pass is the one that
        // brought the whole account down, and is not a delta on top of it.
        full: !entries.is_empty() && fresh.len() == entries.len(),
        ..SyncSummary::default()
    };
    on_progress(summary)?;

    for chunk in fresh.chunks(BATCH) {
        let mut messages = Vec::with_capacity(chunk.len());
        for entry in chunk {
            let raw = mailbox.retrieve(entry.number)?;
            let uid = store.pop3_uid(&account.name, &entry.uidl)?;
            messages.push(NewMessage::from_raw_email(
                &account.name,
                POP3_FOLDER,
                POP3_UIDVALIDITY,
                uid,
                // POP3 carries no server-side flags, so every message starts
                // unread and every mark made on it afterwards is local.
                MessageFlags::default(),
                entry.size_bytes,
                &raw,
            )?);
        }
        store.upsert_messages(&messages)?;
        summary.new_messages += messages.len();
        on_progress(summary)?;

        // Only after the batch is in the store, so a failure between the two
        // costs a re-download and never a message.
        if !account.leave_on_server {
            for entry in chunk {
                mailbox.delete(entry.number)?;
                summary.removed_messages += 1;
            }
        }
    }

    // The one folder a POP3 account has is now committed, which is what the
    // window counts off to say the pass is done.
    summary.folders_done = 1;
    sync::finish_pass(store, &mut summary, true, &mut on_progress)?;
    Ok(summary)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A mailbox with no socket under it: the messages it holds, and a record
    /// of what the pass asked it to do.
    struct FakeMailbox {
        messages: Vec<(MessageEntry, Vec<u8>)>,
        retrieved: Vec<u32>,
        deleted: Vec<u32>,
    }

    impl FakeMailbox {
        fn new(uidls: &[&str]) -> Self {
            let messages = uidls
                .iter()
                .enumerate()
                .map(|(index, uidl)| {
                    let number = index as u32 + 1;
                    let raw = format!(
                        "From: sender@example.com\r\nSubject: {uidl}\r\n\
                         Message-ID: <{uidl}@example.com>\r\n\r\nbody of {uidl}\r\n"
                    );
                    (
                        MessageEntry {
                            number,
                            uidl: (*uidl).to_string(),
                            size_bytes: raw.len() as u64,
                        },
                        raw.into_bytes(),
                    )
                })
                .collect();
            FakeMailbox { messages, retrieved: Vec::new(), deleted: Vec::new() }
        }

        /// Drops what a DELE plus QUIT would have dropped, so a second pass
        /// sees the mailbox the server would show it.
        fn commit_deletions(&mut self) {
            let gone: Vec<u32> = std::mem::take(&mut self.deleted);
            self.messages.retain(|(entry, _)| !gone.contains(&entry.number));
            self.retrieved.clear();
        }
    }

    impl Mailbox for FakeMailbox {
        fn entries(&mut self) -> Result<Vec<MessageEntry>, Box<dyn Error>> {
            Ok(self.messages.iter().map(|(entry, _)| entry.clone()).collect())
        }

        fn retrieve(&mut self, number: u32) -> Result<Vec<u8>, Box<dyn Error>> {
            self.retrieved.push(number);
            self.messages
                .iter()
                .find(|(entry, _)| entry.number == number)
                .map(|(_, raw)| raw.clone())
                .ok_or_else(|| format!("no message {number}").into())
        }

        fn delete(&mut self, number: u32) -> Result<(), Box<dyn Error>> {
            self.deleted.push(number);
            Ok(())
        }
    }

    fn temp_store(name: &str) -> EmailStore {
        let path = std::env::temp_dir().join(format!(
            "inboxctl-pop3-{}-{}.db",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_file(&path);
        EmailStore::open(&path).expect("open temp store")
    }

    fn account(leave_on_server: bool) -> Account {
        let toml = format!(
            "name = \"Mail\"\nemail_address = \"jane@example.com\"\n\
             leave_on_server = {leave_on_server}\n\
             [incoming]\nprotocol = \"pop3\"\nhost = \"pop.example.com\"\nport = 995\n\
             security = \"tls\"\nusername = \"jane\"\nauth = \"password\"\n\
             [outgoing]\nprotocol = \"smtp\"\nhost = \"smtp.example.com\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"jane\"\nauth = \"password\"\n"
        );
        toml::from_str(&toml).expect("an account")
    }

    fn stored_subjects(store: &EmailStore, account: &str) -> Vec<String> {
        store
            .list_account_folder(account, POP3_FOLDER, 100)
            .expect("list the inbox")
            .into_iter()
            .map(|row| row.subject)
            .collect()
    }

    #[test]
    fn a_message_the_store_already_holds_is_not_downloaded_again() {
        let mut store = temp_store("uidl-dedup");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2"]);

        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("first pass");
        assert_eq!(mailbox.retrieved, vec![1, 2]);
        assert_eq!(stored_subjects(&store, &account.name).len(), 2);

        // The same mailbox, a third message added, numbers shifted the way a
        // server is free to shift them between sessions.
        mailbox.retrieved.clear();
        mailbox.messages.insert(
            0,
            (
                MessageEntry { number: 0, uidl: "u3".into(), size_bytes: 10 },
                b"From: a@example.com\r\nSubject: u3\r\n\r\nthird\r\n".to_vec(),
            ),
        );
        let summary =
            sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("second pass");
        assert_eq!(mailbox.retrieved, vec![0]);
        assert_eq!(summary.new_messages, 1);
        assert!(!summary.full);
        assert_eq!(stored_subjects(&store, &account.name).len(), 3);
    }

    #[test]
    fn a_rule_delete_reaches_the_server_and_the_message_stays_gone() {
        let mut store = temp_store("rule-delete");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2"]);
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("first pass");

        let doomed = store
            .list_account_folder(&account.name, POP3_FOLDER, 100)
            .expect("list the inbox")
            .into_iter()
            .find(|row| row.subject == "u2")
            .expect("u2 stored")
            .id;
        assert_eq!(store.delete_by_rule(&[doomed]).expect("delete"), 1);

        mailbox.retrieved.clear();
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("second pass");
        assert_eq!(mailbox.deleted, vec![2], "only the deleted message is sent a DELE");
        assert!(mailbox.retrieved.is_empty(), "nothing is downloaded again");
        assert!(!store.owes_push(&account.name).expect("queue"));
        assert_eq!(stored_subjects(&store, &account.name), vec!["u1".to_string()]);

        mailbox.commit_deletions();
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("third pass");
        assert!(mailbox.deleted.is_empty(), "a retired delete is not sent again");
    }

    #[test]
    fn a_mailbox_left_on_the_server_is_kept_and_its_messages_are_stored_once() {
        let mut store = temp_store("leave-on-server");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2", "u3"]);

        for _ in 0..3 {
            sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("a pass");
        }
        assert!(mailbox.deleted.is_empty());
        assert_eq!(mailbox.messages.len(), 3);
        let mut subjects = stored_subjects(&store, &account.name);
        subjects.sort();
        assert_eq!(subjects, ["u1", "u2", "u3"]);
    }

    #[test]
    fn removing_after_download_deletes_only_what_this_pass_committed() {
        let mut store = temp_store("remove-after-download");
        let account = account(false);
        let mut mailbox = FakeMailbox::new(&["u1", "u2"]);

        let summary =
            sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("first pass");
        assert_eq!(mailbox.deleted, vec![1, 2]);
        assert_eq!(summary.removed_messages, 2);
        assert_eq!(stored_subjects(&store, &account.name).len(), 2);

        mailbox.commit_deletions();
        let summary =
            sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("second pass");
        assert_eq!(summary.new_messages, 0);
        assert!(mailbox.retrieved.is_empty());
        assert_eq!(stored_subjects(&store, &account.name).len(), 2);
    }

    #[test]
    fn an_account_that_never_named_the_option_leaves_mail_where_it_is() {
        // The shape a configuration written before the option existed has.
        let toml = "name = \"Mail\"\nemail_address = \"jane@example.com\"\n\
             [incoming]\nprotocol = \"pop3\"\nhost = \"pop.example.com\"\nport = 995\n\
             security = \"tls\"\nusername = \"jane\"\nauth = \"password\"\n\
             [outgoing]\nprotocol = \"smtp\"\nhost = \"smtp.example.com\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"jane\"\nauth = \"password\"\n";
        let account: Account = toml::from_str(toml).expect("an account");

        let mut store = temp_store("leave-default");
        let mut mailbox = FakeMailbox::new(&["u1"]);
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("a pass");
        assert!(mailbox.deleted.is_empty());
        assert_eq!(mailbox.messages.len(), 1);
    }

    #[test]
    fn progress_is_reported_as_each_batch_lands() {
        let mut store = temp_store("progress");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2"]);
        let mut seen = Vec::new();
        sync_mailbox(&mut store, &account, &mut mailbox, |summary| {
            seen.push(summary.new_messages);
            Ok(())
        })
        .expect("a pass");
        // Nothing before the first batch, everything after the last, and the
        // counts never go backwards.
        assert_eq!(seen.first(), Some(&0));
        assert_eq!(seen.last(), Some(&2));
        assert!(seen.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn a_pass_records_the_single_folder_a_pop3_account_has() {
        let mut store = temp_store("one-folder");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1"]);
        let summary =
            sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("a pass");
        assert_eq!(summary.folders, 1);
        assert!(summary.full);
        let uid = store
            .pop3_known_uid(&account.name, "u1")
            .expect("read the alias")
            .expect("the message was stored");
        assert_eq!(store.pop3_uidl(&account.name, uid).unwrap().as_deref(), Some("u1"));
    }

    #[test]
    fn a_mark_on_pop3_mail_is_kept_locally_and_owes_no_push() {
        let mut store = temp_store("local-marks");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2"]);
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("first pass");

        let ids: Vec<i64> = store
            .list_account_folder(&account.name, POP3_FOLDER, 100)
            .expect("list the inbox")
            .into_iter()
            .map(|row| row.id)
            .collect();
        store.set_message_flags(&ids, Some(true), Some(true), None).expect("mark the mail");
        assert!(
            store.owes_push(&account.name).expect("read the queue"),
            "the mark queues a push the way any other account's would"
        );

        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("second pass");
        assert!(
            !store.owes_push(&account.name).expect("read the queue"),
            "there is no server to tell, so the pass retires what was queued"
        );

        // The mark itself is the reader's and survives the retirement.
        let rows = store
            .list_account_folder(&account.name, POP3_FOLDER, 100)
            .expect("list the inbox");
        assert!(rows.iter().all(|row| !row.unread && row.flagged));
    }

    #[test]
    fn the_last_progress_report_of_a_pass_says_the_folder_is_done() {
        let mut store = temp_store("stage-progress");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1", "u2", "u3"]);
        let mut stages = Vec::new();
        sync_mailbox(&mut store, &account, &mut mailbox, |summary| {
            stages.push(SyncStage::downloading(summary));
            Ok(())
        })
        .expect("a pass");

        assert_eq!(
            stages.last(),
            Some(&SyncStage::Downloading { folders_done: 1, folders: 1, messages: 3 })
        );
        // Nothing is committed before the first report, and the count only
        // ever climbs, so the window never shows a pass going backwards.
        let counts: Vec<usize> = stages
            .iter()
            .map(|stage| match stage {
                SyncStage::Downloading { messages, .. } => *messages,
                other => panic!("a pass reports its progress as downloading; got {other:?}"),
            })
            .collect();
        assert_eq!(counts.first(), Some(&0));
        assert!(counts.windows(2).all(|pair| pair[0] <= pair[1]));
    }

    #[test]
    fn a_queued_move_of_pop3_mail_is_settled_without_a_send_and_not_owed_forever() {
        let mut store = temp_store("local-moves");
        let account = account(true);
        let mut mailbox = FakeMailbox::new(&["u1"]);
        sync_mailbox(&mut store, &account, &mut mailbox, |_| Ok(())).expect("first pass");
        let id = store.list_recent(1).expect("listed")[0].id;
        store.move_messages(&[id], &account.name, "Archive").expect("moved");
        assert!(store.owes_push(&account.name).expect("read the queue"));

        let entries = mailbox.entries().expect("entries");
        push_events(&mut store, &account, &mut mailbox, &entries).expect("settle what is queued");
        assert!(!store.owes_push(&account.name).expect("read the queue"));
    }
}
