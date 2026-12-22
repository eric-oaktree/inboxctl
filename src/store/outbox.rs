//! Local drafts and the queue of letters waiting for the outgoing server.

use super::*;

impl EmailStore {
    /// Writes a composed message into a folder of the store, as a draft.
    ///
    /// A draft is a message like any other, parsed from the bytes the
    /// composer would have sent, so it lists, reads and searches the way
    /// mail does. It has no server identity of its own: nothing has been
    /// appended over IMAP, so it carries no UID and the next sync of the
    /// folder leaves it where it is. `folder` is the account's server
    /// folder of that name where it has one; anything else becomes a
    /// folder of the store's own, declared so it stays in the list with
    /// the draft in it.
    ///
    /// `replaces` is the draft this one supersedes, the row a reopened
    /// draft was read from, which goes once the new one is in.
    pub fn save_draft(
        &mut self,
        account: &str,
        folder: &str,
        raw: &[u8],
        replaces: Option<i64>,
    ) -> Result<i64, Box<dyn Error>> {
        let local = self.local_draft(account, folder, raw)?;
        let tx = self.write_transaction()?;
        let id = insert_local_draft(&tx, &local)?;
        if let Some(replaced) = replaces {
            tx.execute(
                "INSERT INTO mcp_drafts (message_id)
                 SELECT ?1 FROM mcp_drafts WHERE message_id = ?2",
                params![id, replaced],
            )?;
            delete_draft_row(&tx, replaced)?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Puts a letter in the outbox: a draft row in `folder`, the way
    /// [`Self::save_draft`] writes one, and the outbox row the delivery
    /// worker reads, committed together. The first attempt is due at once.
    ///
    /// `replaces` is the row the letter was opened from. A queued letter
    /// opened, changed and sent again takes its old place in the queue.
    pub fn enqueue_outbox(
        &mut self,
        account: &str,
        folder: &str,
        envelope: &crate::content::mime::Envelope,
        raw: &[u8],
        replaces: Option<i64>,
    ) -> Result<i64, Box<dyn Error>> {
        if envelope.recipients.is_empty() {
            return Err("Add at least one recipient.".into());
        }
        let local = self.local_draft(account, folder, raw)?;
        let tx = self.write_transaction()?;
        let id = insert_local_draft(&tx, &local)?;
        tx.execute(
            "INSERT INTO outbox (message_id, sender, recipients, raw) VALUES (?1, ?2, ?3, ?4)",
            params![id, envelope.sender, envelope.recipients.join("\n"), raw],
        )?;
        if let Some(replaced) = replaces {
            delete_draft_row(&tx, replaced)?;
        }
        tx.commit()?;
        Ok(id)
    }

    /// Letters whose next attempt is due at `now` (Unix seconds), oldest
    /// first. Held letters are not among them.
    pub fn outbox_due(&self, now: i64) -> Result<Vec<QueuedLetter>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT o.message_id, m.account, o.sender, o.recipients, o.raw, o.attempts
             FROM outbox o JOIN messages m ON m.id = o.message_id
             WHERE o.held = 0 AND o.next_attempt <= ?1
             ORDER BY o.message_id",
        )?;
        let rows = stmt.query_map(params![now], |row| {
            let recipients: String = row.get(3)?;
            Ok(QueuedLetter {
                message_id: row.get(0)?,
                account: row.get(1)?,
                envelope: crate::content::mime::Envelope {
                    sender: row.get(2)?,
                    recipients: recipients.lines().map(str::to_string).collect(),
                },
                raw: row.get(4)?,
                attempts: row.get::<_, i64>(5)? as u32,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// When the earliest letter still retrying is due, in Unix seconds.
    pub fn outbox_next_attempt(&self) -> Result<Option<i64>, Box<dyn Error>> {
        Ok(self.conn.query_row(
            "SELECT MIN(next_attempt) FROM outbox WHERE held = 0",
            [],
            |row| row.get::<_, Option<i64>>(0),
        )?)
    }

    /// Every letter in the outbox with where its delivery stands.
    pub fn outbox_status(&self) -> Result<Vec<OutboxStatus>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT message_id, attempts, next_attempt, last_error, held
             FROM outbox ORDER BY message_id",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(OutboxStatus {
                message_id: row.get(0)?,
                attempts: row.get::<_, i64>(1)? as u32,
                next_attempt: row.get(2)?,
                last_error: row.get(3)?,
                held: row.get::<_, i64>(4)? != 0,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The server took the letter: it leaves the outbox and its folder.
    /// The last one to go takes the folder out of the list with it.
    pub fn outbox_delivered(&mut self, message_id: i64) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        let folder: Option<String> = tx
            .query_row("SELECT imap_folder FROM messages WHERE id = ?1", params![message_id], |row| row.get(0))
            .optional()?;
        delete_draft_row(&tx, message_id)?;
        let dropped = match folder {
            Some(path) => drop_emptied_folder(&tx, &path)?,
            None => false,
        };
        tx.commit()?;
        if dropped {
            self.folder_epoch += 1;
        }
        Ok(())
    }

    /// Takes a local folder out of the list when nothing is in it, such as
    /// an empty Outbox an older build left listed. A folder a rule
    /// declares comes back on the next rules run.
    pub fn drop_folder_if_empty(&mut self, path: &str) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        let dropped = drop_emptied_folder(&tx, path)?;
        tx.commit()?;
        if dropped {
            self.folder_epoch += 1;
        }
        Ok(())
    }

    /// An attempt failed. `retry_at` is when to try again, or `None` to
    /// hold the letter until the writer sends it anew.
    pub fn outbox_failed(
        &mut self,
        message_id: i64,
        error: &str,
        retry_at: Option<i64>,
    ) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        tx.execute(
            "UPDATE outbox SET attempts = attempts + 1, last_error = ?2,
                 next_attempt = COALESCE(?3, next_attempt), held = (?3 IS NULL)
             WHERE message_id = ?1",
            params![message_id, error, retry_at],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Parses a composed message for a draft row in `folder`, deciding
    /// whether the folder is the account's server folder of that name or
    /// one of the store's own.
    fn local_draft(
        &self,
        account: &str,
        folder: &str,
        raw: &[u8],
    ) -> Result<LocalDraft, Box<dyn Error>> {
        // The Send row writes the folder as a path from the root; the
        // store spells folders the way the server does, without one.
        let folder = folder.trim().trim_matches('/').trim();
        if folder.is_empty() {
            return Err("Choose a folder to save the draft to.".into());
        }
        let on_server = self
            .server_folders(account)?
            .into_iter()
            .find(|path| path.eq_ignore_ascii_case(folder));
        let path = on_server.clone().unwrap_or_else(|| folder.to_string());
        let flags = MessageFlags { seen: true, draft: true, ..MessageFlags::default() };
        let message = NewMessage::from_raw_email(
            account,
            &path,
            0,
            0,
            flags,
            raw.len() as u64,
            raw,
        )?;
        Ok(LocalDraft { message, path, on_server: on_server.is_some() })
    }
}

/// A letter in the outbox, with what submitting it needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedLetter {
    pub message_id: i64,
    pub account: String,
    pub envelope: crate::content::mime::Envelope,
    pub raw: Vec<u8>,
    /// Attempts made so far.
    pub attempts: u32,
}

/// Where one outbox letter's delivery stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxStatus {
    pub message_id: i64,
    pub attempts: u32,
    pub next_attempt: i64,
    pub last_error: Option<String>,
    pub held: bool,
}

/// A composed message parsed for a draft row, and the folder it goes in.
struct LocalDraft {
    message: NewMessage,
    path: String,
    on_server: bool,
}

/// Writes a draft row and everything hanging off it, in the caller's
/// transaction.
fn insert_local_draft(tx: &rusqlite::Transaction<'_>, local: &LocalDraft) -> rusqlite::Result<i64> {
    let m = &local.message;
    let path = &local.path;
    // No uidvalidity and no UID: those name the server's copy, and the
    // server has no copy of this. A sync of the folder brings its own
    // rows and never collides with this one.
    tx.execute(
        "INSERT INTO messages (
            account, imap_folder, rfc_message_id, date, from_name, from_addr,
            to_addrs, cc_addrs, subject, in_reply_to, flags, size_bytes
         ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
        params![
            m.account,
            m.imap_folder,
            m.rfc_message_id,
            m.date,
            m.from_name,
            m.from_addr,
            m.to_addrs,
            m.cc_addrs,
            m.subject,
            m.in_reply_to,
            flags_to_bits(m.flags),
            m.size_bytes as i64,
        ],
    )?;
    let id = tx.last_insert_rowid();
    tx.execute(
        "INSERT INTO bodies (message_id, raw) VALUES (?1, ?2)",
        params![id, m.body],
    )?;
    tx.execute(
        "INSERT INTO message_text (message_id, body_text) VALUES (?1, ?2)",
        params![id, m.body_text],
    )?;
    {
        let mut insert = tx.prepare_cached(
            "INSERT INTO headers (message_id, name, raw_name, value) VALUES (?1,?2,?3,?4)",
        )?;
        for (name, raw_name, value) in &m.headers {
            insert.execute(params![id, name, raw_name, value])?;
        }
    }
    {
        let mut insert = tx.prepare_cached(
            "INSERT INTO attachments (message_id, mime_type, file_name, content_id, size_bytes)
             VALUES (?1,?2,?3,?4,?5)",
        )?;
        for a in &m.attachments {
            insert.execute(params![
                id,
                a.mime_type,
                a.file_name,
                a.content_id,
                a.size_bytes as i64,
            ])?;
        }
    }
    // A folder the account does not have on the server is listed by
    // the placement instead, the same way a rule's `file` target is,
    // and declared for the same reason: it stays in the list.
    if !local.on_server {
        tx.execute(
            "INSERT INTO folders (path, declared) VALUES (?1, 1)
             ON CONFLICT(path) DO UPDATE SET declared = 1",
            params![path],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO placements (message_id, folder_id)
             SELECT ?1, id FROM folders WHERE path = ?2",
            params![id, path],
        )?;
    }
    Ok(id)
}

impl EmailStore {
    /// Drops a saved draft, which is what a draft opened for editing and
    /// then sent leaves behind. Only ever a draft of this store's own: a
    /// message the server knows about has a UID and is not one of these,
    /// whatever id the caller hands over.
    pub fn delete_draft(&mut self, id: i64) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        delete_draft_row(&tx, id)?;
        tx.commit()?;
        Ok(())
    }

    /// The store's own draft carrying this Message-ID, written with or
    /// without its angle brackets. The MCP server names the drafts it
    /// writes this way: the Message-ID survives every save, and the row
    /// does not. A letter in the outbox is on its way out and no draft.
    pub fn local_draft_by_message_id(&self, message_id: &str) -> Result<Option<i64>, Box<dyn Error>> {
        let bare = message_id.trim().trim_start_matches('<').trim_end_matches('>');
        if bare.is_empty() {
            return Ok(None);
        }
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM messages
                 WHERE rfc_message_id IN (?1, ?2) AND imap_uid IS NULL AND (flags & 8) != 0
                   AND id NOT IN (SELECT message_id FROM outbox)
                 ORDER BY id DESC LIMIT 1",
                params![bare, format!("<{bare}>")],
                |row| row.get(0),
            )
            .optional()?)
    }

    /// The store's own drafts in `folder`, oldest first. Received mail a
    /// rule files there is not among them.
    pub fn local_drafts_in(&self, folder: &str) -> Result<Vec<i64>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT id FROM messages
             WHERE imap_folder = ?1 AND imap_uid IS NULL AND (flags & 8) != 0
               AND id NOT IN (SELECT message_id FROM outbox)
             ORDER BY id",
        )?;
        let ids = stmt.query_map(params![folder], |row| row.get(0))?;
        Ok(ids.collect::<Result<_, _>>()?)
    }

    /// Marks a draft as one the MCP server wrote. Saves that replace the
    /// draft keep the mark.
    pub fn mark_mcp_draft(&mut self, id: i64) -> Result<(), Box<dyn Error>> {
        self.conn.execute("INSERT OR IGNORE INTO mcp_drafts (message_id) VALUES (?1)", params![id])?;
        Ok(())
    }

    /// The drafts the MCP server wrote.
    pub fn mcp_drafts(&self) -> Result<std::collections::BTreeSet<i64>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached("SELECT message_id FROM mcp_drafts")?;
        let rows = stmt.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// Every stored copy of the message with this Message-ID, written with
    /// or without its angle brackets.
    pub fn messages_by_message_id(&self, message_id: &str) -> Result<Vec<i64>, Box<dyn Error>> {
        let bare = message_id.trim().trim_start_matches('<').trim_end_matches('>');
        if bare.is_empty() {
            return Ok(Vec::new());
        }
        // Through the header rows: their index covers the read, and the
        // column on `messages` has none.
        let mut stmt = self.conn.prepare_cached(
            "SELECT DISTINCT message_id FROM headers
             WHERE name = 'message-id' AND value IN (?1, ?2) ORDER BY message_id",
        )?;
        let rows = stmt.query_map(params![bare, format!("<{bare}>")], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    /// The row id of the message with this sync identity, if it is stored.
    ///
    /// A writer that composed the identity itself — the demo-store generator
    /// does, message by message — needs the id back to tag the row or hang
    /// anything else off it, and the identity is the only handle it has.
    pub fn message_id_of(
        &self,
        account: &str,
        imap_folder: &str,
        uidvalidity: u32,
        imap_uid: u32,
    ) -> Result<Option<i64>, Box<dyn Error>> {
        Ok(self
            .conn
            .query_row(
                "SELECT id FROM messages
                 WHERE account = ?1 AND imap_folder = ?2
                   AND uidvalidity = ?3 AND imap_uid = ?4",
                params![account, imap_folder, uidvalidity, imap_uid],
                |row| row.get(0),
            )
            .optional()?)
    }
}

/// Records messages whose classification-visible state just changed, in the
/// caller's own transaction — enqueueing and the change it describes commit
/// together or not at all. Ids that name no message are dropped by the
/// foreign key, so callers may pass a superset.
/// Removes one of the store's own drafts, and everything hanging off it.
/// A row the server knows about carries a UID, is not one of these, and
/// is left where it is.
fn delete_draft_row(conn: &Connection, id: i64) -> Result<(), rusqlite::Error> {
    conn.execute(
        "DELETE FROM messages WHERE id = ?1 AND imap_uid IS NULL AND (flags & 8) != 0",
        params![id],
    )?;
    Ok(())
}

/// Deletes the store's folder row for `path` when no message sits in it
/// and nothing is filed there. Returns whether a row went.
fn drop_emptied_folder(conn: &Connection, path: &str) -> Result<bool, rusqlite::Error> {
    let gone = conn.execute(
        "DELETE FROM folders
         WHERE path = ?1
           AND id NOT IN (SELECT folder_id FROM placements)
           AND NOT EXISTS (SELECT 1 FROM messages WHERE imap_folder = ?1)",
        params![path],
    )?;
    Ok(gone > 0)
}
