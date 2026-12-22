//! Read, flagged and numbered-flag state: local marks, which open events
//! in the log (`events.rs`), and server snapshots, which are resolved
//! against it.

use super::*;

impl EmailStore {
    /// Changes read and/or flagged state for a group of messages without
    /// disturbing their other IMAP flags.
    ///
    /// `color` is the numbered flag to leave the message carrying — 0 for a
    /// plain flag. Setting one implies flagging, and clearing the flag
    /// clears the number, so the two travel together.
    pub fn set_message_flags(
        &mut self,
        message_ids: &[i64],
        read: Option<bool>,
        flagged: Option<bool>,
        color: Option<u8>,
    ) -> Result<(), Box<dyn Error>> {
        if message_ids.is_empty() || (read.is_none() && flagged.is_none()) {
            return Ok(());
        }
        let color = if flagged == Some(false) { Some(0) } else { color };
        let tx = self.write_transaction()?;
        {
            let mut set_seen = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~1) | (CASE WHEN ?2 THEN 1 ELSE 0 END)
                 WHERE id = ?1",
            )?;
            let mut set_flagged = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~4) | (CASE WHEN ?2 THEN 4 ELSE 0 END)
                 WHERE id = ?1",
            )?;
            let mut set_color = tx.prepare_cached(
                "UPDATE messages SET flags = (flags & ~(15 << 8)) | ((?2 & 15) << 8)
                 WHERE id = ?1",
            )?;
            let now = now_millis();
            for id in message_ids {
                if let Some(read) = read {
                    set_seen.execute(params![id, read])?;
                }
                if let Some(flagged) = flagged {
                    set_flagged.execute(params![id, flagged])?;
                }
                if let Some(color) = color {
                    set_color.execute(params![id, color])?;
                }
                if let Some(read) = read {
                    record_flag_event(&tx, *id, EventKind::Read, read as i64, now)?;
                }
                if let Some(flagged) = flagged {
                    record_flag_event(&tx, *id, EventKind::Flagged, flagged as i64, now)?;
                }
                if let Some(color) = color {
                    record_flag_event(&tx, *id, EventKind::FlagColor, color as i64, now)?;
                }
            }
        }
        // `is:unread` and `is:flagged` read these bits.
        enqueue_reclassify(&tx, message_ids.iter().copied())?;
        tx.commit()?;
        Ok(())
    }

    /// Toggles the flagged bit independently for every requested message.
    pub fn toggle_message_flagged(&mut self, message_ids: &[i64]) -> Result<(), Box<dyn Error>> {
        if message_ids.is_empty() {
            return Ok(());
        }
        let tx = self.write_transaction()?;
        {
            // Toggling always lands on the plain flag: flagging a message
            // afresh gives it no number, and unflagging takes any number it
            // had with it.
            let mut toggle = tx.prepare_cached(
                "UPDATE messages
                 SET flags = CASE
                     WHEN (flags & 4) = 0 THEN (flags & ~(15 << 8)) | 4
                     ELSE flags & ~4 & ~(15 << 8)
                 END
                 WHERE id = ?1",
            )?;
            let mut current = tx.prepare_cached("SELECT (flags & 4) != 0 FROM messages WHERE id = ?1")?;
            let now = now_millis();
            for id in message_ids {
                toggle.execute(params![id])?;
                let flagged: bool = current.query_row(params![id], |row| row.get(0))?;
                record_flag_event(&tx, *id, EventKind::Flagged, flagged as i64, now)?;
                record_flag_event(&tx, *id, EventKind::FlagColor, 0, now)?;
            }
        }
        // `is:flagged` reads this bit.
        enqueue_reclassify(&tx, message_ids.iter().copied())?;
        tx.commit()?;
        Ok(())
    }

    /// Overwrites stored flags for already-known messages of one folder.
    pub fn update_flags(
        &mut self,
        account: &str,
        folder: &str,
        uidvalidity: u32,
        updates: &[(u32, MessageFlags)],
    ) -> Result<(), Box<dyn Error>> {
        let settled_before = self.settled_before();
        let tx = self.write_transaction()?;
        let mut changed = Vec::new();
        let mut observed = Vec::with_capacity(updates.len());
        {
            // The `flags !=` guard keeps a refresh that confirms what is
            // already stored from touching the row at all: the write would
            // fire the FTS rewrite trigger and queue a reclassification of a
            // message nothing about has changed.
            let mut stmt = tx.prepare_cached(
                "UPDATE messages SET flags = ?5
                 WHERE account = ?1 AND imap_folder = ?2
                   AND uidvalidity = ?3 AND imap_uid = ?4
                   AND flags != ?5
                 RETURNING id",
            )?;
            // A row the guard skipped still carries a report about its flags,
            // which is what settles an assertion the server now agrees with.
            let mut identify = tx.prepare_cached(
                "SELECT id FROM messages
                 WHERE account = ?1 AND imap_folder = ?2
                   AND uidvalidity = ?3 AND imap_uid = ?4",
            )?;
            for (uid, flags) in updates {
                let rows = stmt.query_map(
                    params![
                        account,
                        folder,
                        uidvalidity,
                        uid,
                        flags_to_bits(*flags),
                    ],
                    |row| row.get::<_, i64>(0),
                )?;
                for row in rows {
                    changed.push(row?);
                }
                let id = identify
                    .query_row(params![account, folder, uidvalidity, uid], |row| {
                        row.get::<_, i64>(0)
                    })
                    .optional()?;
                if let Some(id) = id {
                    observed.push((id, *flags));
                }
            }
        }
        reconcile_flag_events(&tx, &observed, settled_before)?;
        overlay_flag_events(&tx)?;
        // Server-side flag changes reach `is:` terms like any other.
        enqueue_reclassify(&tx, changed)?;
        tx.commit()?;
        Ok(())
    }
}

/// Milliseconds since the epoch. A clock stepped behind the epoch would make
/// every assertion look ancient, which is the safe way to be wrong here: the
/// grace window closes rather than never opening.
pub(super) fn now_millis() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|since| since.as_millis() as i64)
        .unwrap_or(0)
}

impl EmailStore {
    /// Each of these messages as `(id, read, flagged, numbered flag)`.
    /// Unknown ids are skipped.
    pub fn message_flag_states(
        &self,
        message_ids: &[i64],
    ) -> Result<Vec<(i64, bool, bool, u8)>, rusqlite::Error> {
        let mut stmt = self.conn.prepare_cached("SELECT flags FROM messages WHERE id = ?1")?;
        let mut states = Vec::new();
        for &id in message_ids {
            let bits = stmt.query_row(params![id], |row| row.get::<_, i64>(0)).optional()?;
            if let Some(bits) = bits {
                let color = ((bits >> FLAG_COLOR_SHIFT) & FLAG_COLOR_MASK) as u8;
                states.push((id, bits & 1 != 0, bits & 4 != 0, color));
            }
        }
        Ok(states)
    }
}

pub(super) fn flags_to_bits(flags: MessageFlags) -> i64 {
    (flags.seen as i64)
        | (flags.answered as i64) << 1
        | (flags.flagged as i64) << 2
        | (flags.draft as i64) << 3
        | (flags.deleted as i64) << 4
        | (flags.color as i64) << FLAG_COLOR_SHIFT
}

/// The numbered flag lives in its own nibble of `messages.flags`, above the
/// system bits. Keeping it in that column rather than a new one means every
/// list index already carries it, so `flag:N` costs what `is:flagged` costs.
pub(super) const FLAG_COLOR_SHIFT: i64 = 8;

pub(super) const FLAG_COLOR_MASK: i64 = 0xf;

#[cfg(test)]
mod flag_state_tests {
    use super::*;

    fn message(uid: u32) -> NewMessage {
        NewMessage {
            account: "work".to_string(),
            imap_folder: "INBOX".into(),
            uidvalidity: 7,
            imap_uid: uid,
            rfc_message_id: Some(format!("<{uid}@test>")),
            date: 1_760_000_000 + uid as i64,
            from_name: None,
            from_addr: "ada@example.com".into(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            subject: "hello".into(),
            in_reply_to: None,
            flags: MessageFlags::default(),
            size_bytes: 0,
            headers: vec![],
            body: Vec::new(),
            body_text: String::new(),
            attachments: vec![],
        }
    }

    #[test]
    fn clearing_the_flag_clears_its_number() {
        let mut store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        store.upsert_messages(&[message(1)]).expect("upsert");
        let id = store.list_recent(10).unwrap()[0].id;
        store.set_message_flags(&[id], None, Some(true), Some(3)).expect("flag");
        store.set_message_flags(&[id], None, Some(false), None).expect("unflag");
        assert_eq!(store.message_flag_states(&[id]).expect("read"), vec![(id, false, false, 0)]);
    }

    #[test]
    fn flag_states_read_back_what_a_mark_wrote() {
        let mut store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        store.upsert_messages(&[message(1), message(2)]).expect("upsert");
        let mut ids: Vec<i64> = store.list_recent(10).unwrap().iter().map(|row| row.id).collect();
        ids.sort();
        store.set_message_flags(&ids[..1], Some(true), Some(true), Some(3)).expect("mark");
        let states = store.message_flag_states(&[ids[0], ids[1], 9999]).expect("read");
        assert_eq!(states, vec![(ids[0], true, true, 3), (ids[1], false, false, 0)]);
    }
}
