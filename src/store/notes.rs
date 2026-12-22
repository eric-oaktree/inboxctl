//! The reader's notes on messages: one line each, kept in the store and
//! never sent to the server.

use super::*;

impl EmailStore {
    /// Leaves each message with `note`. Blank text takes the note off, so
    /// the line the editor opens on can be cleared to remove it.
    pub fn set_notes(&mut self, message_ids: &[i64], note: &str) -> Result<(), Box<dyn Error>> {
        let note = note.trim();
        let tx = self.write_transaction()?;
        {
            let mut write = if note.is_empty() {
                tx.prepare_cached("DELETE FROM notes WHERE message_id = ?1")?
            } else {
                tx.prepare_cached(
                    "INSERT INTO notes (message_id, note)
                     SELECT id, ?2 FROM messages WHERE id = ?1
                     ON CONFLICT(message_id) DO UPDATE SET note = excluded.note",
                )?
            };
            for id in message_ids {
                if note.is_empty() {
                    write.execute(params![id])?;
                } else {
                    write.execute(params![id, note])?;
                }
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// One message's note, or `None` when it has none.
    pub fn note_of(&self, message_id: i64) -> Result<Option<String>, rusqlite::Error> {
        self.conn
            .prepare_cached("SELECT note FROM notes WHERE message_id = ?1")?
            .query_row(params![message_id], |row| row.get(0))
            .optional()
    }

    /// Reads the notes of the returned rows in bounded batches.
    pub(crate) fn list_notes(&self, rows: &mut [ListedRow]) -> Result<(), rusqlite::Error> {
        for chunk in rows.chunks_mut(500) {
            let placeholders = placeholders(chunk.len());
            let mut statement = self.conn.prepare_cached(&format!(
                "SELECT message_id, note FROM notes WHERE message_id IN ({placeholders})"
            ))?;
            let notes = statement
                .query_map(rusqlite::params_from_iter(chunk.iter().map(|row| row.id)), |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })?
                .collect::<Result<std::collections::HashMap<_, _>, _>>()?;
            for row in chunk {
                row.note = notes.get(&row.id).cloned();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(uid: u32, subject: &str) -> NewMessage {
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
            subject: subject.into(),
            in_reply_to: None,
            flags: MessageFlags::default(),
            size_bytes: 0,
            headers: vec![],
            body: Vec::new(),
            body_text: String::new(),
            attachments: vec![],
        }
    }

    fn store_with(subjects: &[&str]) -> (EmailStore, Vec<i64>) {
        let mut store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        let messages: Vec<_> =
            subjects.iter().enumerate().map(|(index, subject)| message(index as u32 + 1, subject)).collect();
        store.upsert_messages(&messages).expect("upsert");
        let mut ids: Vec<i64> = store.list_recent(10).unwrap().iter().map(|row| row.id).collect();
        ids.sort();
        (store, ids)
    }

    #[test]
    fn a_note_is_listed_with_its_row_and_blank_text_takes_it_off() {
        let (mut store, ids) = store_with(&["first", "second"]);
        store.set_notes(&ids[..1], "  call back on Monday ").expect("note");
        let listed = |store: &EmailStore, id| {
            store.list_recent(10).unwrap().into_iter().find(|row| row.id == id).unwrap().note
        };
        assert_eq!(listed(&store, ids[0]).as_deref(), Some("call back on Monday"));
        assert_eq!(listed(&store, ids[1]), None);
        assert_eq!(store.note_of(ids[0]).unwrap().as_deref(), Some("call back on Monday"));

        store.set_notes(&ids[..1], "paid").expect("rewrite");
        assert_eq!(listed(&store, ids[0]).as_deref(), Some("paid"));

        store.set_notes(&ids[..1], "   ").expect("clear");
        assert_eq!(listed(&store, ids[0]), None);
        assert_eq!(store.note_of(ids[0]).unwrap(), None);
    }

    #[test]
    fn one_note_goes_on_every_message_asked_for() {
        let (mut store, ids) = store_with(&["first", "second", "third"]);
        store.set_notes(&ids[..2], "invoice").expect("note");
        assert_eq!(store.note_of(ids[0]).unwrap().as_deref(), Some("invoice"));
        assert_eq!(store.note_of(ids[1]).unwrap().as_deref(), Some("invoice"));
        assert_eq!(store.note_of(ids[2]).unwrap(), None);
    }

    #[test]
    fn a_note_on_an_unknown_message_is_not_kept() {
        let (mut store, _) = store_with(&["first"]);
        store.set_notes(&[9999], "orphan").expect("skipped");
        assert_eq!(store.note_of(9999).unwrap(), None);
    }
}
