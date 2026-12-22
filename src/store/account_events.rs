//! The account event log: what the reader did to an account that the
//! server has not yet been seen to carry, and how a folder listing resolves
//! against it.
//!
//! `message_events` (`events.rs`) answers for a message's flags and folder.
//! This log answers for the things that are not a message: the folders the
//! reader created, renamed or deleted, and the copies of sent letters that
//! belong in the account's Sent folder. The store is written first, so the
//! pane draws the folder at once; the server is told from the push thread,
//! and a listing fetched later is resolved against the open events the same
//! way a flag snapshot is:
//!
//! - not yet pushed, or inside [`EVENT_GRACE`]: the listing predates the
//!   command and is read as though the command had landed;
//! - pushed and agreeing: the server carries it; the event is retired;
//! - pushed and disagreeing: a dispute, answered by pushing again. After
//!   [`DISPUTE_LIMIT`] the server's listing is taken.
//!
//! A sent copy is settled by the APPEND's own answer: the server says it
//! holds the message, and the next pass reads it back from the folder.

use super::*;
use events::DISPUTE_LIMIT;

/// What the reader did to an account.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccountEventKind {
    FolderCreate,
    FolderDelete,
    FolderRename,
    /// A sent letter to be appended to a folder.
    Append,
}

impl AccountEventKind {
    fn as_str(self) -> &'static str {
        match self {
            AccountEventKind::FolderCreate => "folder_create",
            AccountEventKind::FolderDelete => "folder_delete",
            AccountEventKind::FolderRename => "folder_rename",
            AccountEventKind::Append => "append",
        }
    }

    fn parse(kind: &str) -> Option<Self> {
        Some(match kind {
            "folder_create" => AccountEventKind::FolderCreate,
            "folder_delete" => AccountEventKind::FolderDelete,
            "folder_rename" => AccountEventKind::FolderRename,
            "append" => AccountEventKind::Append,
            _ => return None,
        })
    }
}

/// An account event the server has not been sent at its current revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedAccountEvent {
    pub id: i64,
    /// The revision being sent; handed back to
    /// [`EmailStore::confirm_account_events`] once sent.
    pub rev: i64,
    pub kind: AccountEventKind,
    /// The folder: the one created or deleted, the one a rename leaves, or
    /// the one an append goes into.
    pub path: String,
    /// A rename's destination.
    pub target: Option<String>,
    /// An append's message.
    pub payload: Option<Vec<u8>>,
}

impl EmailStore {
    /// Every account event owed to the server, oldest first. Folder events
    /// come before appends: a copy into a folder the reader just created
    /// needs the folder there first.
    pub fn owed_account_events(&self, account: &str) -> Result<Vec<OwedAccountEvent>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, rev, kind, path, target, payload FROM account_events
             WHERE account = ?1 AND pushed_rev != rev
             ORDER BY CASE kind WHEN 'append' THEN 1 ELSE 0 END, id",
        )?;
        let rows = stmt
            .query_map(params![account], |row| {
                Ok(OwedAccountEvent {
                    id: row.get(0)?,
                    rev: row.get(1)?,
                    kind: AccountEventKind::parse(&row.get::<_, String>(2)?)
                        .unwrap_or(AccountEventKind::FolderCreate),
                    path: row.get(3)?,
                    target: row.get(4)?,
                    payload: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Whether the account owes its server an account event.
    pub fn owes_account_push(&self, account: &str) -> Result<bool, Box<dyn Error>> {
        let owed: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM account_events WHERE account = ?1 AND pushed_rev != rev)",
            params![account],
            |row| row.get(0),
        )?;
        Ok(owed)
    }

    /// Records that the server was sent these events, by revision, so a
    /// change made mid-push stays owed.
    pub fn confirm_account_events(&mut self, events: &[OwedAccountEvent]) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        {
            let mut confirm = tx.prepare_cached(
                "UPDATE account_events SET pushed_rev = rev WHERE id = ?1 AND rev = ?2",
            )?;
            for event in events {
                confirm.execute(params![event.id, event.rev])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops events the server is known to carry, or never will.
    pub fn retire_account_events(&mut self, events: &[OwedAccountEvent]) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        {
            let mut retire = tx.prepare_cached("DELETE FROM account_events WHERE id = ?1")?;
            for event in events {
                retire.execute(params![event.id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Queues a copy of a sent letter for the account's folder. The push
    /// thread appends it; a failed append stays owed.
    pub fn queue_append(&mut self, account: &str, folder: &str, raw: &[u8]) -> Result<(), Box<dyn Error>> {
        self.conn.execute(
            "INSERT INTO account_events (account, kind, path, payload, touched_at)
             VALUES (?1, 'append', ?2, ?3, ?4)",
            params![account, folder, raw, now_millis()],
        )?;
        Ok(())
    }

    /// The open folder events of an account, oldest first: for tests and
    /// diagnostics.
    pub fn account_events_of(&self, account: &str) -> Result<Vec<OwedAccountEvent>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, rev, kind, path, target, payload FROM account_events
             WHERE account = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![account], |row| {
                Ok(OwedAccountEvent {
                    id: row.get(0)?,
                    rev: row.get(1)?,
                    kind: AccountEventKind::parse(&row.get::<_, String>(2)?)
                        .unwrap_or(AccountEventKind::FolderCreate),
                    path: row.get(3)?,
                    target: row.get(4)?,
                    payload: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Resolves the folders a server listed against the folder events still
    /// open, and answers the list the pass should believe.
    ///
    /// A command the server has not heard yet, or was told inside the grace
    /// window, is read into the listing: a created folder is added, a
    /// deleted one taken out, a renamed one shown under its new name. A
    /// pushed command the listing carries is retired. A pushed command the
    /// listing contradicts is a dispute: the first is a listing fetched
    /// before the push landed and is answered by pushing again; past
    /// [`DISPUTE_LIMIT`] the server's listing stands and the event goes.
    pub fn resolve_folder_listing(
        &mut self,
        account: &str,
        listed: Vec<String>,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        let settled_before = self.settled_before();
        let mut listed = listed;
        let tx = self.write_transaction()?;
        let events: Vec<(i64, AccountEventKind, String, Option<String>, bool, i64)> = {
            let mut stmt = tx.prepare_cached(
                "SELECT id, kind, path, target, pushed_rev = rev AND touched_at <= ?2, disputes
                 FROM account_events
                 WHERE account = ?1 AND kind != 'append' ORDER BY id",
            )?;
            stmt.query_map(params![account, settled_before], |row| {
                Ok((
                    row.get(0)?,
                    AccountEventKind::parse(&row.get::<_, String>(1)?)
                        .unwrap_or(AccountEventKind::FolderCreate),
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<Vec<_>, _>>()?
        };
        for (id, kind, path, target, settled, disputes) in events {
            let has = |list: &[String], name: &str| list.iter().any(|folder| folder == name);
            // What the listing would say once the server carries the
            // command, and whether it says it now.
            let agrees = match kind {
                AccountEventKind::FolderCreate => has(&listed, &path),
                AccountEventKind::FolderDelete => !has(&listed, &path),
                AccountEventKind::FolderRename => {
                    let target = target.as_deref().unwrap_or_default();
                    !has(&listed, &path) && has(&listed, target)
                }
                AccountEventKind::Append => true,
            };
            if settled && agrees {
                tx.execute("DELETE FROM account_events WHERE id = ?1", params![id])?;
                continue;
            }
            if settled && disputes + 1 >= DISPUTE_LIMIT {
                // Told twice and still contradicted: another client, or a
                // server that refused. The listing is the truth now.
                tx.execute("DELETE FROM account_events WHERE id = ?1", params![id])?;
                continue;
            }
            if settled {
                tx.execute(
                    "UPDATE account_events SET disputes = disputes + 1, pushed_rev = 0 WHERE id = ?1",
                    params![id],
                )?;
            }
            // Open, or disputed once: the command stands and the listing is
            // read as though it had landed.
            match kind {
                AccountEventKind::FolderCreate => {
                    if !has(&listed, &path) {
                        listed.push(path);
                    }
                }
                AccountEventKind::FolderDelete => listed.retain(|folder| *folder != path),
                AccountEventKind::FolderRename => {
                    let target = target.unwrap_or_default();
                    listed.retain(|folder| *folder != path);
                    if !has(&listed, &target) {
                        listed.push(target);
                    }
                }
                AccountEventKind::Append => {}
            }
        }
        tx.commit()?;
        Ok(listed)
    }
}

/// Records a folder command inside the caller's transaction.
pub(super) fn record_folder_event(
    tx: &rusqlite::Transaction<'_>,
    account: &str,
    kind: AccountEventKind,
    path: &str,
    target: Option<&str>,
) -> Result<(), rusqlite::Error> {
    tx.execute(
        "INSERT INTO account_events (account, kind, path, target, touched_at)
         VALUES (?1, ?2, ?3, ?4, ?5)",
        params![account, kind.as_str(), path, target, now_millis()],
    )?;
    Ok(())
}

/// Sweeps pushed account events older than `horizon` (milliseconds since
/// the epoch), inside the caller's connection.
pub(super) fn sweep_account_events(conn: &Connection, horizon: i64) -> Result<usize, rusqlite::Error> {
    conn.execute(
        "DELETE FROM account_events WHERE pushed_rev = rev AND touched_at <= ?1",
        params![horizon],
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_store(name: &str) -> EmailStore {
        let path = std::env::temp_dir().join(format!(
            "inboxctl-account-events-{}-{}.db",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_file(&path);
        let mut store = EmailStore::open(&path).expect("open temp store");
        store.set_event_grace(Duration::ZERO);
        store
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    fn sorted(mut list: Vec<String>) -> Vec<String> {
        list.sort();
        list
    }

    #[test]
    fn a_created_folder_is_in_the_pane_before_the_server_hears_of_it() {
        let mut store = temp_store("create");
        store.replace_imap_folders("Mail", &names(&["INBOX"]), &[], &[]).unwrap();
        store.add_imap_folder("Mail", "Work").unwrap();
        assert_eq!(sorted(store.server_folders("Mail").unwrap()), names(&["INBOX", "Work"]));
        let owed = store.owed_account_events("Mail").unwrap();
        assert_eq!(owed.len(), 1);
        assert_eq!(owed[0].kind, AccountEventKind::FolderCreate);
        assert_eq!(owed[0].path, "Work");
        assert!(store.owes_account_push("Mail").unwrap());

        // A listing fetched before the push is read as though the folder
        // were there.
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX"])).unwrap();
        assert_eq!(sorted(listed), names(&["INBOX", "Work"]));
        assert_eq!(store.account_events_of("Mail").unwrap().len(), 1);
    }

    #[test]
    fn a_pushed_create_the_listing_carries_is_retired() {
        let mut store = temp_store("create-retire");
        store.add_imap_folder("Mail", "Work").unwrap();
        let owed = store.owed_account_events("Mail").unwrap();
        store.confirm_account_events(&owed).unwrap();
        assert!(!store.owes_account_push("Mail").unwrap());
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX", "Work"])).unwrap();
        assert_eq!(sorted(listed), names(&["INBOX", "Work"]));
        assert!(store.account_events_of("Mail").unwrap().is_empty());
    }

    #[test]
    fn a_pushed_create_the_listing_lacks_is_pushed_again_then_given_up() {
        let mut store = temp_store("create-dispute");
        store.add_imap_folder("Mail", "Work").unwrap();
        let owed = store.owed_account_events("Mail").unwrap();
        store.confirm_account_events(&owed).unwrap();
        // First contradiction: a listing fetched before the CREATE landed.
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX"])).unwrap();
        assert_eq!(sorted(listed), names(&["INBOX", "Work"]));
        assert!(store.owes_account_push("Mail").unwrap(), "pushed again");
        // Second, after the server was told twice: the listing wins.
        let owed = store.owed_account_events("Mail").unwrap();
        store.confirm_account_events(&owed).unwrap();
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX"])).unwrap();
        assert_eq!(listed, names(&["INBOX"]));
        assert!(store.account_events_of("Mail").unwrap().is_empty());
    }

    #[test]
    fn a_deleted_folder_leaves_the_listing_and_takes_its_events_with_it() {
        let mut store = temp_store("delete");
        store.replace_imap_folders("Mail", &names(&["INBOX", "Old"]), &[], &[]).unwrap();
        store.remove_imap_folder("Mail", "Old").unwrap();
        assert_eq!(store.server_folders("Mail").unwrap(), names(&["INBOX"]));
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX", "Old"])).unwrap();
        assert_eq!(listed, names(&["INBOX"]));
        let owed = store.owed_account_events("Mail").unwrap();
        assert_eq!(owed[0].kind, AccountEventKind::FolderDelete);
        store.confirm_account_events(&owed).unwrap();
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX"])).unwrap();
        assert_eq!(listed, names(&["INBOX"]));
        assert!(store.account_events_of("Mail").unwrap().is_empty());
    }

    #[test]
    fn a_renamed_folder_is_listed_under_its_new_name_until_the_server_agrees() {
        let mut store = temp_store("rename");
        store.replace_imap_folders("Mail", &names(&["INBOX", "Old"]), &[], &[]).unwrap();
        store.rename_imap_folder("Mail", "Old", "New").unwrap();
        assert_eq!(sorted(store.server_folders("Mail").unwrap()), names(&["INBOX", "New"]));
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX", "Old"])).unwrap();
        assert_eq!(sorted(listed), names(&["INBOX", "New"]));
        let owed = store.owed_account_events("Mail").unwrap();
        assert_eq!(owed[0].kind, AccountEventKind::FolderRename);
        assert_eq!(owed[0].target.as_deref(), Some("New"));
        store.confirm_account_events(&owed).unwrap();
        let listed = store.resolve_folder_listing("Mail", names(&["INBOX", "New"])).unwrap();
        assert_eq!(sorted(listed), names(&["INBOX", "New"]));
        assert!(store.account_events_of("Mail").unwrap().is_empty());
    }

    #[test]
    fn an_append_is_owed_after_folder_commands_and_carries_its_message() {
        let mut store = temp_store("append");
        store.queue_append("Mail", "Sent", b"raw letter").unwrap();
        store.add_imap_folder("Mail", "Work").unwrap();
        let owed = store.owed_account_events("Mail").unwrap();
        assert_eq!(owed.len(), 2);
        assert_eq!(owed[0].kind, AccountEventKind::FolderCreate);
        assert_eq!(owed[1].kind, AccountEventKind::Append);
        assert_eq!(owed[1].payload.as_deref(), Some(&b"raw letter"[..]));
        // A listing says nothing about an append.
        store.resolve_folder_listing("Mail", names(&["INBOX", "Work", "Sent"])).unwrap();
        assert!(store.owes_account_push("Mail").unwrap());
        store.retire_account_events(&owed[1..]).unwrap();
        // The folder command, not yet pushed, is still open.
        let left = store.account_events_of("Mail").unwrap();
        assert_eq!(left.len(), 1);
        assert_eq!(left[0].kind, AccountEventKind::FolderCreate);
    }

    #[test]
    fn a_pushed_event_nothing_observed_for_the_horizon_is_swept() {
        let mut store = temp_store("sweep");
        store.set_event_horizon(Duration::ZERO);
        store.add_imap_folder("Mail", "Work").unwrap();
        assert_eq!(store.sweep_settled_events().unwrap(), 0, "an owed event stays");
        let owed = store.owed_account_events("Mail").unwrap();
        store.confirm_account_events(&owed).unwrap();
        std::thread::sleep(Duration::from_millis(2));
        assert_eq!(store.sweep_settled_events().unwrap(), 1);
    }
}
