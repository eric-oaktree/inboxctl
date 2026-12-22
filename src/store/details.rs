//! Everything the store holds or has worked out about one message, for the
//! developer's Message details view (`o d m`).

use super::*;

/// Who put a tag on a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TagOwner {
    Rules,
    Manual,
    /// The reader took off a tag the rules put on.
    Removed,
}

/// One event in the message event log that the server has not settled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEvent {
    pub kind: String,
    pub value: Option<i64>,
    pub target: Option<String>,
    /// The latest revision has not reached the server yet.
    pub owed: bool,
    pub disputes: i64,
}

/// Another stored copy of the same message: one sharing its Message-ID.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredCopy {
    pub id: i64,
    pub account: String,
    pub folder: Option<String>,
}

/// The sender's entry in the address book.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SenderEntry {
    pub name: Option<String>,
    pub color: Option<String>,
    pub seen_count: i64,
    pub picked_count: i64,
}

/// What [`EmailStore::message_details`] reads.
#[derive(Debug, Clone)]
pub struct MessageDetails {
    pub id: i64,
    pub account: String,
    pub imap_folder: Option<String>,
    /// The role the server gave the folder (`trash`, `sent`, …).
    pub folder_role: Option<String>,
    pub imap_uid: Option<i64>,
    pub uidvalidity: Option<i64>,
    /// The JMAP email id or POP3 UIDL the uid stands for.
    pub server_id: Option<String>,
    pub rfc_message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub date: i64,
    pub flags: MessageFlags,
    pub size_bytes: i64,
    /// `None` until the thread rebuild reaches the message.
    pub thread_id: Option<i64>,
    /// Messages sharing the thread, this one included.
    pub thread_size: i64,
    pub parent_id: Option<i64>,
    pub replies: Vec<i64>,
    pub thread_keys: Vec<String>,
    /// Folders the rules file the message in.
    pub filed: Vec<String>,
    pub tags: Vec<(String, TagOwner)>,
    pub copies: Vec<StoredCopy>,
    pub pending: Vec<PendingEvent>,
    pub attachments: usize,
    pub has_raw: bool,
    pub queued: bool,
    pub sender: Option<SenderEntry>,
}

impl EmailStore {
    /// Reads every stored and derived fact about message `id`. `None` when
    /// no such message is stored.
    pub fn message_details(&self, id: i64) -> Result<Option<MessageDetails>, Box<dyn Error>> {
        let row = self
            .conn
            .query_row(
                "SELECT account, imap_folder, imap_uid, uidvalidity, rfc_message_id, in_reply_to,
                        date, flags, size_bytes, thread_id, parent_id, from_addr
                 FROM messages WHERE id = ?1",
                params![id],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, Option<String>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                        row.get::<_, Option<i64>>(3)?,
                        row.get::<_, Option<String>>(4)?,
                        row.get::<_, Option<String>>(5)?,
                        row.get::<_, i64>(6)?,
                        row.get::<_, i64>(7)?,
                        row.get::<_, i64>(8)?,
                        row.get::<_, Option<i64>>(9)?,
                        row.get::<_, Option<i64>>(10)?,
                        row.get::<_, String>(11)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            account,
            imap_folder,
            imap_uid,
            uidvalidity,
            rfc_message_id,
            in_reply_to,
            date,
            bits,
            size_bytes,
            thread_id,
            parent_id,
            from_addr,
        )) = row
        else {
            return Ok(None);
        };

        let folder_role = match &imap_folder {
            Some(folder) => self
                .conn
                .query_row(
                    "SELECT special_use FROM imap_folders WHERE account = ?1 AND path = ?2",
                    params![account, folder],
                    |row| row.get::<_, Option<String>>(0),
                )
                .optional()?
                .flatten(),
            None => None,
        };

        let server_id = match imap_uid {
            Some(uid) => self
                .conn
                .query_row(
                    "SELECT email_id FROM jmap_ids WHERE account = ?1 AND uid = ?2
                     UNION ALL
                     SELECT uidl FROM pop3_ids WHERE account = ?1 AND uid = ?2",
                    params![account, uid],
                    |row| row.get::<_, String>(0),
                )
                .optional()?,
            None => None,
        };

        // Replies and copies share the message's thread, so each read walks
        // the thread index instead of the whole table. A message the
        // rebuild has not reached is alone in its thread as far as the
        // store knows.
        let (thread_size, replies) = match thread_id {
            Some(thread) => (
                self.conn.query_row(
                    "SELECT COUNT(*) FROM messages WHERE thread_id = ?1",
                    params![thread],
                    |row| row.get::<_, i64>(0),
                )?,
                self.ids_in_thread(
                    "SELECT id FROM messages WHERE thread_id = ?1 AND parent_id = ?2 ORDER BY date, id",
                    thread,
                    id,
                )?,
            ),
            None => (1, Vec::new()),
        };
        let thread_keys = self.texts_of("SELECT key FROM thread_keys WHERE message_id = ?1 ORDER BY key", id)?;
        let filed = self.texts_of(
            "SELECT f.path FROM placements p JOIN folders f ON f.id = p.folder_id
             WHERE p.message_id = ?1 ORDER BY f.path",
            id,
        )?;

        let mut stmt = self.conn.prepare("SELECT tag, manual FROM tags WHERE message_id = ?1 ORDER BY tag")?;
        let tags = stmt
            .query_map(params![id], |row| {
                let owner = match row.get::<_, i64>(1)? {
                    0 => TagOwner::Rules,
                    1 => TagOwner::Manual,
                    _ => TagOwner::Removed,
                };
                Ok((row.get::<_, String>(0)?, owner))
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let copies = match (&rfc_message_id, thread_id) {
            (Some(rfc), Some(thread)) => {
                let mut stmt = self.conn.prepare(
                    "SELECT id, account, imap_folder FROM messages
                     WHERE thread_id = ?1 AND rfc_message_id = ?2 AND id != ?3 ORDER BY id",
                )?;
                stmt
                    .query_map(params![thread, rfc, id], |row| {
                        Ok(StoredCopy { id: row.get(0)?, account: row.get(1)?, folder: row.get(2)? })
                    })?
                    .collect::<Result<Vec<_>, _>>()?
            }
            _ => Vec::new(),
        };

        let mut stmt = self.conn.prepare(
            "SELECT kind, value, target, rev != pushed_rev, disputes FROM message_events
             WHERE message_id = ?1 ORDER BY id",
        )?;
        let pending = stmt
            .query_map(params![id], |row| {
                Ok(PendingEvent {
                    kind: row.get(0)?,
                    value: row.get(1)?,
                    target: row.get(2)?,
                    owed: row.get(3)?,
                    disputes: row.get(4)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        drop(stmt);

        let attachments = self.conn.query_row(
            "SELECT COUNT(*) FROM attachments WHERE message_id = ?1",
            params![id],
            |row| row.get::<_, i64>(0),
        )? as usize;
        let has_raw = self
            .conn
            .query_row("SELECT 1 FROM bodies WHERE message_id = ?1", params![id], |_| Ok(()))
            .optional()?
            .is_some();
        let queued = self
            .conn
            .query_row("SELECT 1 FROM outbox WHERE message_id = ?1", params![id], |_| Ok(()))
            .optional()?
            .is_some();
        let sender = self
            .conn
            .query_row(
                "SELECT name, color, seen_count, picked_count FROM address_book
                 WHERE addr = ?1 COLLATE NOCASE",
                params![from_addr],
                |row| {
                    Ok(SenderEntry {
                        name: row.get(0)?,
                        color: row.get(1)?,
                        seen_count: row.get(2)?,
                        picked_count: row.get(3)?,
                    })
                },
            )
            .optional()?;

        Ok(Some(MessageDetails {
            id,
            account,
            imap_folder,
            folder_role,
            imap_uid,
            uidvalidity,
            server_id,
            rfc_message_id,
            in_reply_to,
            date,
            flags: bits_to_flags(bits),
            size_bytes,
            thread_id,
            thread_size,
            parent_id,
            replies,
            thread_keys,
            filed,
            tags,
            copies,
            pending,
            attachments,
            has_raw,
            queued,
            sender,
        }))
    }

    fn ids_in_thread(&self, sql: &str, thread: i64, id: i64) -> Result<Vec<i64>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![thread, id], |row| row.get(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    fn texts_of(&self, sql: &str, id: i64) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(sql)?;
        let rows = stmt.query_map(params![id], |row| row.get(0))?.collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// The reverse of [`flags_to_bits`].
fn bits_to_flags(bits: i64) -> MessageFlags {
    MessageFlags {
        seen: bits & 1 != 0,
        answered: bits & 2 != 0,
        flagged: bits & 4 != 0,
        draft: bits & 8 != 0,
        deleted: bits & 16 != 0,
        color: ((bits >> FLAG_COLOR_SHIFT) & FLAG_COLOR_MASK) as u8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(uid: u32, folder: &str, rfc: &str, in_reply_to: Option<&str>) -> NewMessage {
        let mut headers = vec![("message-id".to_string(), "Message-ID".to_string(), rfc.to_string())];
        if let Some(parent) = in_reply_to {
            headers.push(("in-reply-to".into(), "In-Reply-To".into(), parent.into()));
        }
        NewMessage {
            account: "work".to_string(),
            imap_folder: folder.into(),
            uidvalidity: 7,
            imap_uid: uid,
            rfc_message_id: Some(rfc.into()),
            date: 1_760_000_000 + uid as i64,
            from_name: Some("Ada".into()),
            from_addr: "ada@example.com".into(),
            to_addrs: "me@example.com".into(),
            cc_addrs: String::new(),
            subject: "hello".into(),
            in_reply_to: in_reply_to.map(Into::into),
            flags: MessageFlags::default(),
            size_bytes: 1000,
            headers,
            body: b"hello".to_vec(),
            body_text: "hello".into(),
            attachments: vec![],
        }
    }

    fn id_of(store: &EmailStore, folder: &str, uid: i64) -> i64 {
        store
            .conn
            .query_row(
                "SELECT id FROM messages WHERE imap_folder = ?1 AND imap_uid = ?2",
                params![folder, uid],
                |row| row.get(0),
            )
            .unwrap()
    }

    #[test]
    fn an_unknown_id_has_no_details() {
        let store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        assert!(store.message_details(42).unwrap().is_none());
    }

    #[test]
    fn details_gather_thread_copies_tags_and_filing() {
        let mut store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        store
            .upsert_messages(&[
                message(1, "INBOX", "<a@test>", None),
                message(2, "INBOX", "<b@test>", Some("<a@test>")),
                message(3, "Archive", "<a@test>", None),
            ])
            .expect("upsert");
        store.rebuild_threads().expect("threads");
        let root = id_of(&store, "INBOX", 1);
        let reply = id_of(&store, "INBOX", 2);
        let copy = id_of(&store, "Archive", 3);
        store.set_message_flags(&[root], Some(true), Some(true), Some(2)).expect("flag");
        store.set_manual_tags(root, &["todo".to_string()], &[]).expect("tag");
        store.conn.execute("INSERT INTO folders (path) VALUES ('Lists/rust')", []).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO placements (message_id, folder_id)
                 SELECT ?1, id FROM folders WHERE path = 'Lists/rust'",
                params![root],
            )
            .unwrap();

        let details = store.message_details(root).unwrap().expect("stored");
        assert_eq!(details.imap_folder.as_deref(), Some("INBOX"));
        assert!(details.flags.seen && details.flags.flagged);
        assert_eq!(details.flags.color, 2);
        assert_eq!(details.replies, [reply]);
        assert_eq!(details.thread_size, 3, "a reply and a copy share the thread");
        assert_eq!(details.filed, ["Lists/rust"]);
        assert_eq!(details.tags, [("todo".to_string(), TagOwner::Manual)]);
        assert_eq!(details.copies.iter().map(|copy| copy.id).collect::<Vec<_>>(), [copy]);
        assert!(details.pending.iter().any(|event| event.kind == "read" && event.owed));
        assert!(details.has_raw && !details.queued);

        let child = store.message_details(reply).unwrap().expect("stored");
        assert_eq!(child.parent_id, Some(root));
        assert_eq!(child.thread_id.unwrap_or(reply), details.thread_id.unwrap_or(root));
    }
}
