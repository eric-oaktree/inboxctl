//! Server folders: the registered set, their roles, and the ones the rules
//! stay out of.

use super::*;

/// The folders the rules file does not act in: every account's trash, the
/// folders `ui.hidden_folders` keeps off the tree, and the ones
/// `ignored_folders` never syncs. Mail sitting in one of them takes the
/// default outcome whatever the rules said, and the marks they ask for
/// count it nowhere: a number for mail that is thrown away, or filed where
/// the tree does not go, reports a message no rules view holds.
#[derive(Debug, Clone, Default)]
pub struct UnruledFolders {
    /// Paths per account, as `imap_folders` spells them.
    paths: std::collections::HashMap<String, std::collections::HashSet<String>>,
    /// The trash of each account, by the role its server declared.
    trash: TrashFolders,
}

impl UnruledFolders {
    /// Whether this folder is one of them. A trash folder counts whatever
    /// the account listed, so mail in one is out too.
    pub fn holds(&self, account: &str, folder: &str) -> bool {
        self.trash.holds(account, folder)
            || self.paths.get(account).is_some_and(|paths| paths.contains(folder))
    }

    fn insert(&mut self, account: String, path: String) {
        self.paths.entry(account).or_default().insert(path);
    }
}

/// The trash folders of every account, as their servers declared them
/// with the `\\Trash` SPECIAL-USE attribute. A folder with a
/// conventional trash name counts as well, so an account whose server
/// declares nothing keeps the recognition it always had.
#[derive(Debug, Clone, Default)]
pub struct TrashFolders {
    /// Account (lowercased, the way `imap_folders` compares them) and path.
    paths: std::collections::HashSet<(String, String)>,
}

impl TrashFolders {
    /// Whether this account's folder is its trash.
    pub fn holds(&self, account: &str, folder: &str) -> bool {
        folder_is_trash(folder)
            || self.paths.contains(&(account.to_lowercase(), folder.to_string()))
    }

    fn insert(&mut self, account: &str, path: String) {
        self.paths.insert((account.to_lowercase(), path));
    }
}

/// A trash folder recognized by its conventional name; the last path
/// segment decides, so "INBOX.Trash" and "[Gmail]/Trash" count too.
pub fn folder_is_trash(path: &str) -> bool {
    let name = path.rsplit(['/', '.']).next().unwrap_or(path);
    matches!(
        name.to_ascii_lowercase().as_str(),
        "trash" | "deleted messages" | "deleted items" | "deleted"
    )
}

/// An archive folder recognized by its conventional name; "all mail"
/// covers Gmail's "[Gmail]/All Mail", its archive over IMAP.
pub fn folder_is_archive(path: &str) -> bool {
    let name = path.rsplit(['/', '.']).next().unwrap_or(path);
    matches!(
        name.to_ascii_lowercase().as_str(),
        "archive" | "archives" | "all mail"
    )
}

/// A drafts folder recognized by its conventional name, like the trash;
/// the plural covers "Draft" too.
pub fn folder_is_drafts(path: &str) -> bool {
    let name = path.rsplit(['/', '.']).next().unwrap_or(path);
    matches!(name.to_ascii_lowercase().as_str(), "drafts" | "draft")
}

/// A sent folder recognized by its conventional name.
pub fn folder_is_sent(path: &str) -> bool {
    let name = path.rsplit(['/', '.']).next().unwrap_or(path);
    matches!(
        name.to_ascii_lowercase().as_str(),
        "sent" | "sent messages" | "sent items" | "sent mail"
    )
}

impl EmailStore {
    /// The account's discovered server folders, as move targets.
    pub fn server_folders(&self, account: &str) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = self
            .conn
            .prepare("SELECT path FROM imap_folders WHERE account = ?1 ORDER BY path")?;
        let folders = stmt
            .query_map(params![account], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(folders)
    }

    /// The folders the rules stay out of, read once per pass: see
    /// [`UnruledFolders`].
    pub fn unruled_folders(&self) -> Result<UnruledFolders, Box<dyn Error>> {
        self.trash_and_folders(
            "SELECT account, path FROM imap_folders WHERE hidden = 1 OR synced = 0",
        )
    }

    /// The folders search leaves out unless the query names one: every
    /// account's trash, and the folders `ignored_folders` never syncs.
    /// Hidden folders stay searchable.
    pub fn unsearched_folders(&self) -> Result<UnruledFolders, Box<dyn Error>> {
        self.trash_and_folders("SELECT account, path FROM imap_folders WHERE synced = 0")
    }

    /// Every account's trash, and the folders `sql` selects as
    /// `(account, path)`.
    fn trash_and_folders(&self, sql: &str) -> Result<UnruledFolders, Box<dyn Error>> {
        let mut folders = UnruledFolders { trash: self.trash_folders()?, ..Default::default() };
        let mut stmt = self.conn.prepare_cached(sql)?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (account, path) = row?;
            folders.insert(account, path);
        }
        Ok(folders)
    }

    /// The account's folder holding one of these SPECIAL-USE roles, the
    /// first role listed winning. `None` where the server declared none of
    /// them, which is where the conventional names take over.
    fn folder_with_role(
        &self,
        account: &str,
        roles: &[SpecialUse],
    ) -> Result<Option<String>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT path FROM imap_folders WHERE account = ?1 AND special_use = ?2 ORDER BY path",
        )?;
        for role in roles {
            let path = stmt
                .query_row(params![account, role.as_str()], |row| row.get::<_, String>(0))
                .optional()?;
            if path.is_some() {
                return Ok(path);
            }
        }
        Ok(None)
    }

    /// The account's folder for a purpose: the one its server gave one of
    /// `roles`, or, where the server flagged nothing, the first one `by_name`
    /// recognizes.
    fn special_folder(
        &self,
        account: &str,
        roles: &[SpecialUse],
        by_name: fn(&str) -> bool,
    ) -> Result<Option<String>, Box<dyn Error>> {
        if let Some(path) = self.folder_with_role(account, roles)? {
            return Ok(Some(path));
        }
        Ok(self.server_folders(account)?.into_iter().find(|path| by_name(path)))
    }

    /// The account's trash folder: the one its server flagged `\\Trash`,
    /// or, where the server flagged nothing, one with a conventional
    /// trash name.
    pub fn trash_folder(&self, account: &str) -> Result<Option<String>, Box<dyn Error>> {
        self.special_folder(account, &[SpecialUse::Trash], folder_is_trash)
    }

    /// The account's drafts folder, flagged `\\Drafts` or named like the
    /// trash is.
    pub fn drafts_folder(&self, account: &str) -> Result<Option<String>, Box<dyn Error>> {
        self.special_folder(account, &[SpecialUse::Drafts], folder_is_drafts)
    }

    /// The account's sent folder, flagged `\Sent` or named like the
    /// trash is. Where a message goes once the outgoing server has taken
    /// it.
    pub fn sent_folder(&self, account: &str) -> Result<Option<String>, Box<dyn Error>> {
        self.special_folder(account, &[SpecialUse::Sent], folder_is_sent)
    }

    /// The account's archive folder. A server that flags an `\Archive`
    /// names it; Gmail flags `\\All` on "All Mail" instead, which
    /// is where archiving puts mail there. Failing both, the name decides.
    pub fn archive_folder(&self, account: &str) -> Result<Option<String>, Box<dyn Error>> {
        self.special_folder(account, &[SpecialUse::Archive, SpecialUse::All], folder_is_archive)
    }

    /// Every account's trash folder, read in one pass: see
    /// [`TrashFolders`].
    pub fn trash_folders(&self) -> Result<TrashFolders, Box<dyn Error>> {
        let mut trash = TrashFolders::default();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT account, path FROM imap_folders WHERE special_use = ?1")?;
        let rows = stmt.query_map(params![SpecialUse::Trash.as_str()], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (account, path) = row?;
            trash.insert(&account, path);
        }
        Ok(trash)
    }

    /// Whether this folder is the account's trash, by the role its server
    /// declared or by its name.
    pub fn folder_is_account_trash(
        &self,
        account: &str,
        folder: &str,
    ) -> Result<bool, Box<dyn Error>> {
        if folder_is_trash(folder) {
            return Ok(true);
        }
        Ok(self.folder_with_role(account, &[SpecialUse::Trash])?.as_deref() == Some(folder))
    }

    /// Replaces the discovered IMAP folder set for an account. This is
    /// committed before message fetching starts so empty and not-yet-synced
    /// folders can be displayed immediately. `ignored` folders exist on the
    /// server but are excluded from sync; they stay out of the sidebar but
    /// remain valid move/archive/trash targets. `hidden` folders are
    /// synchronized like `folders` and only kept off the sidebar.
    pub fn replace_imap_folders(
        &mut self,
        account: &str,
        folders: &[String],
        hidden: &[String],
        ignored: &[String],
    ) -> Result<(), Box<dyn Error>> {
        self.replace_imap_folders_with_roles(account, folders, hidden, ignored, &[])
    }

    /// The same, with the SPECIAL-USE role the server declared for a
    /// folder. `roles` names paths the way the three folder lists spell
    /// them; a path missing from it keeps no role, so a server that stops
    /// declaring one stops being believed about it.
    pub fn replace_imap_folders_with_roles(
        &mut self,
        account: &str,
        folders: &[String],
        hidden: &[String],
        ignored: &[String],
        roles: &[(String, SpecialUse)],
    ) -> Result<(), Box<dyn Error>> {
        let role_of = |path: &str| {
            roles
                .iter()
                .find(|(named, _)| named == path)
                .map(|(_, role)| role.as_str())
        };
        let tx = self.write_transaction()?;
        tx.execute(
            "DELETE FROM imap_folders WHERE account = ?1",
            params![account],
        )?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT INTO imap_folders (account, path, synced, hidden, special_use)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for folder in folders {
                insert.execute(params![account, folder, 1, 0, role_of(folder)])?;
            }
            for folder in hidden {
                insert.execute(params![account, folder, 1, 1, role_of(folder)])?;
            }
            for folder in ignored {
                insert.execute(params![account, folder, 0, 0, role_of(folder)])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

/// Records a folder the reader created. The pane draws it at once; the
/// server is told from the push thread, and a listing fetched before
/// then is resolved against the event. A folder already known keeps the
/// flags it has and owes no push.
pub fn add_imap_folder(&mut self, account: &str, path: &str) -> Result<(), Box<dyn Error>> {
    let tx = self.write_transaction()?;
    let added = tx.execute(
        "INSERT OR IGNORE INTO imap_folders (account, path, synced, hidden)
         VALUES (?1, ?2, 1, 0)",
        params![account, path],
    )?;
    if added > 0 {
        account_events::record_folder_event(&tx, account, AccountEventKind::FolderCreate, path, None)?;
    }
    tx.commit()?;
    Ok(())
}

/// Drops a folder the reader deleted, along with the mail stored under
/// it, the synchronization state that named it and the message events
/// addressed to it, and records the deletion for the push thread.
/// Returns how many stored messages went with it.
pub fn remove_imap_folder(
    &mut self,
    account: &str,
    path: &str,
) -> Result<u64, Box<dyn Error>> {
    let tx = self.write_transaction()?;
    let removed = tx.execute(
        "DELETE FROM messages WHERE account = ?1 AND imap_folder = ?2",
        params![account, path],
    )? as u64;
    // A delete owed under the folder, or a move into it, addresses a
    // mailbox the server is about to lose.
    tx.execute(
        "DELETE FROM message_events WHERE account = ?1 AND (folder = ?2 OR target = ?2)",
        params![account, path],
    )?;
    tx.execute(
        "DELETE FROM imap_sync_state WHERE account = ?1 AND path = ?2",
        params![account, path],
    )?;
    let known = tx.execute(
        "DELETE FROM imap_folders WHERE account = ?1 AND path = ?2",
        params![account, path],
    )?;
    if known > 0 {
        account_events::record_folder_event(&tx, account, AccountEventKind::FolderDelete, path, None)?;
    }
    tx.commit()?;
    Ok(removed)
}

/// Renames a folder: its row, the messages filed under it, its
/// synchronization state and the message events addressed to it all
/// take the new path, so the mail already downloaded is not fetched a
/// second time and a push after the rename names the mailbox the
/// server will have. The rename itself is recorded for the push thread.
pub fn rename_imap_folder(
    &mut self,
    account: &str,
    path: &str,
    target: &str,
) -> Result<(), Box<dyn Error>> {
    let tx = self.write_transaction()?;
    let known = tx.execute(
        "UPDATE OR REPLACE imap_folders SET path = ?3 WHERE account = ?1 AND path = ?2",
        params![account, path, target],
    )?;
    tx.execute(
        "UPDATE messages SET imap_folder = ?3 WHERE account = ?1 AND imap_folder = ?2",
        params![account, path, target],
    )?;
    tx.execute(
        "UPDATE OR REPLACE imap_sync_state SET path = ?3 WHERE account = ?1 AND path = ?2",
        params![account, path, target],
    )?;
    tx.execute(
        "UPDATE message_events SET folder = ?3 WHERE account = ?1 AND folder = ?2",
        params![account, path, target],
    )?;
    tx.execute(
        "UPDATE message_events SET target = ?3 WHERE account = ?1 AND target = ?2",
        params![account, path, target],
    )?;
    if known > 0 {
        account_events::record_folder_event(&tx, account, AccountEventKind::FolderRename, path, Some(target))?;
    }
    tx.commit()?;
    Ok(())
}

    /// Re-flags which of an account's already discovered folders are left
    /// out of synchronization, so a folder the reader ignored stops being
    /// fetched (and leaves the tree) without waiting for the next pass. The
    /// rows stay: an unsynchronized folder is still a move target.
    pub fn set_ignored_folders(
        &mut self,
        account: &str,
        ignored: &[String],
    ) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        tx.execute(
            "UPDATE imap_folders SET synced = 1 WHERE account = ?1",
            params![account],
        )?;
        {
            let mut skip = tx.prepare_cached(
                "UPDATE imap_folders SET synced = 0, hidden = 0
                 WHERE account = ?1 AND path = ?2",
            )?;
            for folder in ignored {
                skip.execute(params![account, folder])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// How many stored messages are filed under one server folder.
    pub fn imap_folder_message_count(
        &self,
        account: &str,
        path: &str,
    ) -> Result<u64, Box<dyn Error>> {
        let count: i64 = self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account = ?1 AND imap_folder = ?2",
            params![account, path],
            |row| row.get(0),
        )?;
        Ok(count as u64)
    }

    /// Re-flags which of an account's already discovered folders are hidden
    /// from the folder list, so an edited `hidden_folders` takes effect on
    /// save instead of on the next sync pass. Ignored folders are left alone:
    /// nothing syncs them, so they cannot be hidden ones.
    pub fn set_hidden_folders(
        &mut self,
        account: &str,
        hidden: &[String],
    ) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        tx.execute(
            "UPDATE imap_folders SET hidden = 0 WHERE account = ?1 AND synced = 1",
            params![account],
        )?;
        {
            let mut hide = tx.prepare_cached(
                "UPDATE imap_folders SET hidden = 1
                 WHERE account = ?1 AND path = ?2 AND synced = 1",
            )?;
            for folder in hidden {
                hide.execute(params![account, folder])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// All server and rule-derived folders with their message counts, sorted
    /// by path. When a server folder and a rule folder share a name, the
    /// larger count is shown rather than counting the same messages twice.
    /// A derived folder named like a hidden server folder is left out too:
    /// classification mirrors uncovered server folders into the derived
    /// table, and that mirror must not undo `hidden_folders`.
    pub fn folders_with_counts(&self) -> Result<Vec<(String, u64)>, Box<dyn Error>> {
        let mut counts = std::collections::BTreeMap::<String, u64>::new();
        let mut derived = self.conn.prepare(
            "SELECT f.path, COUNT(p.message_id)
             FROM folders f LEFT JOIN placements p ON p.folder_id = f.id
             WHERE f.listed = 1 AND NOT EXISTS (
                 SELECT 1 FROM imap_folders h
                 WHERE h.path = f.path AND h.hidden = 1)
             GROUP BY f.id",
        )?;
        for row in derived.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
        })? {
            let (path, count) = row?;
            counts.insert(path, count);
        }

        let mut server = self.conn.prepare(
            "SELECT f.path, COUNT(m.id)
             FROM imap_folders f
             LEFT JOIN messages m
               ON m.account = f.account AND m.imap_folder = f.path
             WHERE f.synced = 1 AND f.hidden = 0
             GROUP BY f.account, f.path",
        )?;
        for row in server.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
        })? {
            let (path, count) = row?;
            counts.entry(path).and_modify(|old| *old = (*old).max(count)).or_insert(count);
        }
        Ok(counts.into_iter().collect())
    }

    /// The folder paths a `file ... sort` rule ranks, at every level it
    /// reaches. The sidebar keeps these in the order the ranking put them
    /// and lets the reader's own order have the rest.
    pub fn ranked_folder_paths(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare("SELECT path FROM folder_ranks")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut paths = Vec::new();
        for path in rows {
            paths.push(path?);
        }
        Ok(paths)
    }

    /// The server folders the sidebar lists for one account, in path order.
    ///
    /// Folders a rule filed mail into are not here: a `file` path names no
    /// account, so it is one folder over the whole store rather than one per
    /// account, and [`Self::filed_folder_paths`] answers for those.
    ///
    /// Counts are no longer part of the answer: what a folder shows beside
    /// its name is whatever the `count` rules put there, so the sidebar asks
    /// for the folders here and for the numbers from those rules.
    pub fn account_folder_paths(&self, account: &str) -> Result<Vec<String>, Box<dyn Error>> {
        let mut listed = std::collections::BTreeSet::<String>::new();
        let mut server = self.conn.prepare(
            "SELECT f.path FROM imap_folders f
             WHERE f.account = ?1 AND f.synced = 1 AND f.hidden = 0",
        )?;
        for row in server.query_map(params![account], |row| row.get::<_, String>(0))? {
            listed.insert(row?);
        }
        self.in_rank_order(listed)
    }

    /// The folders rules file mail into, in path order. They sit beside the
    /// accounts rather than under one: `file Unread` names a single folder
    /// holding whatever matched, whichever account the mail arrived on.
    ///
    /// A path some account has on its server is not one of these. Classifying
    /// mirrors an uncovered message's server folder into the derived table,
    /// and those twins belong to the account they came from; a rule filing
    /// into a folder an account already has files into that folder, which the
    /// account already lists.
    pub fn filed_folder_paths(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut listed = std::collections::BTreeSet::<String>::new();
        let mut stmt = self.conn.prepare(
            "SELECT f.path FROM folders f
             WHERE f.listed = 1 AND NOT EXISTS (
                 SELECT 1 FROM imap_folders h WHERE h.path = f.path)",
        )?;
        for row in stmt.query_map([], |row| row.get::<_, String>(0))? {
            listed.insert(row?);
        }
        self.in_rank_order(listed)
    }

    /// Orders folder paths the way the pane draws them: segment by segment,
    /// so a folder's rank orders it among its own siblings and nowhere else.
    /// Everything a rule did not rank keeps name order, which is the whole
    /// list until a rule sorts one.
    fn in_rank_order(
        &self,
        listed: std::collections::BTreeSet<String>,
    ) -> Result<Vec<String>, Box<dyn Error>> {
        // Ranks cover the branches of a templated path as well as the
        // folders at the end of it, so they are read by path.
        let ranks = {
            let mut stmt = self.conn.prepare("SELECT path, rank FROM folder_ranks")?;
            let rows = stmt
                .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)))?;
            let mut ranks = std::collections::BTreeMap::<String, i64>::new();
            for row in rows {
                let (path, rank) = row?;
                ranks.insert(path, rank);
            }
            ranks
        };
        let mut paths: Vec<String> = listed.into_iter().collect();
        paths.sort_by_key(|left| folder_order_key(left, &ranks));
        Ok(paths)
    }
}
