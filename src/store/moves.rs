//! Moves, archiving and deletion. Each opens an event in the log
//! (`events.rs`) that carries it to the server.

use super::*;

impl EmailStore {
    /// Moves messages of one account to a server folder. Local rows are
    /// rewritten immediately and the server move is recorded durably as an
    /// event, the way flag changes are. Messages of other accounts and
    /// messages already in the target folder are skipped.
    ///
    /// A move into a trash folder also strips the derived state the rules
    /// gave the message, so it leaves the rule folders it was filed in at
    /// once rather than sitting in them until the reclassification that
    /// follows (which then keeps it out, see
    /// [`EmailStore::apply_outcomes_within`]).
    pub fn move_messages(
        &mut self,
        message_ids: &[i64],
        account: &str,
        target: &str,
    ) -> Result<(), Box<dyn Error>> {
        if message_ids.is_empty() {
            return Ok(());
        }
        // Read before the transaction opens: the target's role decides
        // whether this move is a deletion.
        let trashing = self.folder_is_account_trash(account, target)?;
        let tx = self.write_transaction()?;
        let now = now_millis();
        let mut moved = Vec::new();
        {
            let mut lookup = tx.prepare_cached(
                "SELECT imap_folder, uidvalidity, imap_uid FROM messages
                 WHERE id = ?1 AND account = ?2",
            )?;
            // A JMAP id is folder-independent and stays valid across the
            // move; an IMAP UID is only meaningful in its source folder, so
            // the moved row sheds it until the target folder's sync delivers
            // the server's copy (which supersedes it, see upsert_messages).
            let mut retarget = tx.prepare_cached(
                "UPDATE messages SET imap_folder = ?2 WHERE id = ?1",
            )?;
            let mut retarget_shed_uid = tx.prepare_cached(
                "UPDATE messages SET imap_folder = ?2, uidvalidity = NULL, imap_uid = NULL
                 WHERE id = ?1",
            )?;
            tx.execute("INSERT OR IGNORE INTO folders (path) VALUES (?1)", params![target])?;
            // Keep folder-scoped lists honest until the next classification
            // pass rebuilds placements.
            let mut replace_placement = tx.prepare_cached(
                "UPDATE OR IGNORE placements
                 SET folder_id = (SELECT id FROM folders WHERE path = ?2)
                 WHERE message_id = ?1
                   AND folder_id = (SELECT id FROM folders WHERE path = ?3)",
            )?;
            // Trashing drops the derived state instead of carrying it over:
            // the rule folders the message was filed in are exactly where
            // the reader no longer wants to see it.
            let to_trash = trashing;
            let mut clear_placements =
                tx.prepare_cached("DELETE FROM placements WHERE message_id = ?1")?;
            let mut clear_tags =
                tx.prepare_cached("DELETE FROM tags WHERE message_id = ?1 AND manual = 0")?;
            let mut file_in_target = tx.prepare_cached(
                "INSERT OR IGNORE INTO placements (message_id, folder_id)
                 SELECT ?1, id FROM folders WHERE path = ?2",
            )?;
            for &id in message_ids {
                let row = lookup
                    .query_row(params![id, account], |row| {
                        Ok((
                            row.get::<_, Option<String>>(0)?,
                            row.get::<_, Option<u32>>(1)?,
                            row.get::<_, Option<u32>>(2)?,
                        ))
                    })
                    .optional()?;
                let Some((folder, uidvalidity, uid)) = row else { continue };
                let Some(folder) = folder else { continue };
                if folder == target {
                    continue;
                }
                match (uidvalidity, uid) {
                    (Some(uidvalidity), Some(uid)) => {
                        record_move_event(&tx, id, (account, &folder, uidvalidity, uid), target, now)?;
                        if uidvalidity == crate::sync::jmap::JMAP_UIDVALIDITY {
                            retarget.execute(params![id, target])?;
                        } else {
                            retarget_shed_uid.execute(params![id, target])?;
                        }
                    }
                    // Mid-move placeholder (UID already shed): the open move
                    // keeps the identity the server knows, only the target
                    // changes. A placeholder with no open move has no server
                    // identity left to move from; the row alone is retargeted.
                    _ => {
                        tx.execute(
                            "UPDATE message_events
                             SET target = ?2, rev = rev + 1, pushed_rev = 0, disputes = 0,
                                 touched_at = ?3
                             WHERE message_id = ?1 AND kind = 'move'",
                            params![id, target, now],
                        )?;
                        retarget.execute(params![id, target])?;
                    }
                }
                if to_trash {
                    clear_placements.execute(params![id])?;
                    clear_tags.execute(params![id])?;
                    file_in_target.execute(params![id, target])?;
                } else {
                    replace_placement.execute(params![id, target, folder])?;
                }
                moved.push(id);
            }
        }
        // `in:` and the default placement both read the server folder.
        enqueue_reclassify(&tx, moved)?;
        tx.commit()?;
        Ok(())
    }

    /// The rules `archive` action: moves messages from any folder to their
    /// account's archive folder. Messages already archived and messages in
    /// trash are untouched, so repeated classification passes are
    /// idempotent and a rule never resurrects explicitly deleted mail.
    /// Accounts without a recognizable archive folder are reported.
    pub fn archive_except_trash(
        &mut self,
        message_ids: &[i64],
    ) -> Result<usize, Box<dyn Error>> {
        let trash = self.trash_folders()?;
        let mut per_account: std::collections::BTreeMap<String, Vec<(i64, String)>> =
            Default::default();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT account, imap_folder FROM messages
                 WHERE id = ?1 AND coalesce(imap_folder, '') != ''",
            )?;
            for &id in message_ids {
                let row = stmt
                    .query_row(params![id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()?;
                if let Some((owner, folder)) = row
                    && !trash.holds(&owner, &folder)
                {
                    per_account.entry(owner).or_default().push((id, folder));
                }
            }
        }
        let mut moved = 0;
        let mut missing = Vec::new();
        for (account, entries) in per_account {
            match self.archive_folder(&account)? {
                Some(archive) => {
                    let ids: Vec<i64> = entries
                        .into_iter()
                        .filter(|(_, folder)| *folder != archive)
                        .map(|(id, _)| id)
                        .collect();
                    if ids.is_empty() {
                        continue;
                    }
                    self.move_messages(&ids, &account, &archive)?;
                    moved += ids.len();
                }
                None => missing.push(account),
            }
        }
        if !missing.is_empty() {
            return Err(format!(
                "Can't find an archive folder for {}.",
                missing.join(", ")
            )
            .into());
        }
        Ok(moved)
    }

    /// The rules `move` action: moves each message to the named folder in
    /// its own account. Messages in trash stay where they are, so a rule never
    /// carries deleted mail back out, and a message already sitting in its
    /// target is skipped, so repeated classification passes are idempotent.
    ///
    /// A target the message's own account does not have moves nothing: the
    /// rules file is checked against the accounts' mailboxes when it is
    /// saved, but a templated target is only a path once a message expands
    /// it, and a mailbox can be renamed away underneath a rule that was
    /// right when it was written. Queueing that move would push a folder
    /// the server would refuse, which on IMAP fails the whole pass.
    /// Returns how many messages moved.
    pub fn move_by_rule(
        &mut self,
        moves: &[(i64, String)],
    ) -> Result<usize, Box<dyn Error>> {
        // Grouped by account and target: one `move_messages` call per
        // destination, the way the archive action batches per account.
        let trash = self.trash_folders()?;
        let mut per_target: std::collections::BTreeMap<(String, String), Vec<i64>> =
            Default::default();
        let mut mailboxes: std::collections::BTreeMap<String, Vec<String>> = Default::default();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT account, imap_folder FROM messages
                 WHERE id = ?1 AND coalesce(imap_folder, '') != ''",
            )?;
            for (id, target) in moves {
                if target.is_empty() {
                    continue;
                }
                let row = stmt
                    .query_row(params![id], |row| {
                        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
                    })
                    .optional()?;
                let Some((account, folder)) = row else { continue };
                if trash.holds(&account, &folder) || folder == *target {
                    continue;
                }
                if !mailboxes.contains_key(&account) {
                    mailboxes.insert(account.clone(), self.server_folders(&account)?);
                }
                if !mailboxes[&account].iter().any(|path| path == target) {
                    crate::debug_log!("{}", crate::labels::diagnostics::rules_account_no_folder_message_not(&account, target, id));
                    continue;
                }
                per_target.entry((account, target.clone())).or_default().push(*id);
            }
        }
        let mut moved = 0;
        for ((account, target), ids) in per_target {
            self.move_messages(&ids, &account, &target)?;
            moved += ids.len();
        }
        Ok(moved)
    }

    /// The rules `delete` action: removes each message from the store now
    /// and queues its expunge on the server. Nothing keeps a copy, so this
    /// cannot be undone.
    ///
    /// The server identity queued is where the server still holds the
    /// message: the source folder of a move not yet pushed, or the folder
    /// the row names. A row with neither — the store's own draft, or the
    /// local copy of a pushed move whose server copy has not arrived — is
    /// left alone; the server copy meets the rule again when it arrives.
    /// Returns how many messages were deleted.
    pub fn delete_by_rule(&mut self, message_ids: &[i64]) -> Result<usize, Box<dyn Error>> {
        let tx = self.write_transaction()?;
        let mut deleted = 0;
        {
            let mut remove = tx.prepare_cached("DELETE FROM messages WHERE id = ?1")?;
            let now = now_millis();
            for &id in message_ids {
                let Some((account, folder, uidvalidity, uid)) = server_identity(&tx, id, false)? else {
                    continue;
                };
                if folder.is_empty() {
                    continue;
                }
                record_delete_event(&tx, &account, &folder, uidvalidity, uid, now)?;
                remove.execute(params![id])?;
                deleted += 1;
            }
        }
        tx.commit()?;
        Ok(deleted)
    }

    /// Deleting is a move to the owning account's trash folder, reusing the
    /// durable move queue. Accounts whose trash cannot be recognized are
    /// reported instead of guessed at.
    pub fn delete_to_trash(
        &mut self,
        accounts: &[crate::content::email::Account],
        message_ids: &[i64],
    ) -> Result<(), Box<dyn Error>> {
        let owners = self.message_accounts(message_ids)?;
        let mut missing = Vec::new();
        for account in accounts.iter().filter(|account| owners.contains(&account.name)) {
            match self.trash_folder(&account.name)? {
                Some(trash) => self.move_messages(message_ids, &account.name, &trash)?,
                None => missing.push(account.name.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(crate::labels::gui::no_trash_folder(&missing.join(", ")).into());
        }
        Ok(())
    }

    /// `m a`: archiving moves to the owning account's archive folder, whatever
    /// folder the message is in now (unlike the rules `archive` action, which
    /// only takes messages out of INBOX).
    pub fn archive_messages(
        &mut self,
        accounts: &[crate::content::email::Account],
        message_ids: &[i64],
    ) -> Result<(), Box<dyn Error>> {
        let owners = self.message_accounts(message_ids)?;
        let mut missing = Vec::new();
        for account in accounts.iter().filter(|account| owners.contains(&account.name)) {
            match self.archive_folder(&account.name)? {
                Some(archive) => self.move_messages(message_ids, &account.name, &archive)?,
                None => missing.push(account.name.clone()),
            }
        }
        if !missing.is_empty() {
            return Err(crate::labels::gui::no_archive_folder(&missing.join(", ")).into());
        }
        Ok(())
    }
}
