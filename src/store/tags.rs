//! Manual tags: parsing their specs, writing them, reading them back.

use super::*;

/// Reads a written tag list: each spec is a tag to put on the message, or,
/// with a leading `-`, one to take off it. A `+` may lead the ones put on.
/// The sign on its own names no tag, so it is refused.
pub fn parse_tag_specs<'a>(
    specs: impl IntoIterator<Item = &'a str>,
) -> Result<(Vec<String>, Vec<String>), String> {
    let mut add = Vec::new();
    let mut remove = Vec::new();
    for spec in specs {
        let (target, name) = match spec.strip_prefix('-') {
            Some(name) => (&mut remove, name),
            None => (&mut add, spec.strip_prefix('+').unwrap_or(spec)),
        };
        if name.is_empty() {
            return Err(format!("invalid tag spec `{spec}`"));
        }
        target.push(name.to_string());
    }
    Ok((add, remove))
}

/// The written form of one message's tag edits, as [`parse_tag_specs`]
/// reads it back: the tags the user added, then the ones taken off.
pub fn tag_specs_line(added: &[String], removed: &[String]) -> String {
    added
        .iter()
        .cloned()
        .chain(removed.iter().map(|tag| format!("-{tag}")))
        .collect::<Vec<_>>()
        .join(" ")
}

impl EmailStore {
    /// Where each of these messages is stored right now: its account and
    /// the folder holding it. This is what an undo of a move, a delete or
    /// an archive needs, read before the move so the folder named is the
    /// one the message came from. Unknown ids are skipped.
    pub fn message_locations(
        &self,
        message_ids: &[i64],
    ) -> Result<MessageLocations, Box<dyn Error>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT account, imap_folder FROM messages WHERE id = ?1")?;
        let mut locations = Vec::new();
        for &id in message_ids {
            let found = stmt
                .query_row(params![id], |row| {
                    Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?))
                })
                .optional()?;
            if let Some((account, Some(folder))) = found {
                locations.push((id, account, folder));
            }
        }
        Ok(locations)
    }

    /// The manual tag edits each of these messages carries, in the shape
    /// [`replace_manual_tags`] takes them back in.
    pub fn manual_tag_edits(
        &self,
        message_ids: &[i64],
    ) -> Result<ManualTagEdits, rusqlite::Error> {
        message_ids
            .iter()
            .map(|id| {
                let (added, removed) = self.load_row_manual_tag_edits(*id)?;
                Ok((*id, added, removed))
            })
            .collect()
    }

    /// The distinct accounts owning these messages; unknown ids are skipped.
    pub fn message_accounts(&self, message_ids: &[i64]) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = self
            .conn
            .prepare_cached("SELECT account FROM messages WHERE id = ?1")?;
        let mut accounts = Vec::new();
        for &id in message_ids {
            let owner = stmt
                .query_row(params![id], |row| row.get::<_, String>(0))
                .optional()?;
            if let Some(owner) = owner
                && !accounts.contains(&owner)
            {
                accounts.push(owner);
            }
        }
        Ok(accounts)
    }

    /// Applies manual tag changes to one message. Adding upgrades an
    /// existing derived row to manual; removing writes the row the reads
    /// pass over, so the tag is off the message whether the user put it
    /// there or a rule derives it, and it stays off the next time the
    /// rules run.
    pub fn set_manual_tags(
        &mut self,
        message_id: i64,
        add: &[String],
        remove: &[String],
    ) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        write_manual_tags(&tx, message_id, add, remove)?;
        // The rules read manual tags, and a tag no longer held off is one
        // they may derive again, so the message goes back to them.
        enqueue_reclassify(&tx, std::iter::once(message_id))?;
        tx.commit()?;
        Ok(())
    }

    /// Replaces the manual tag edits of each message with this exact set:
    /// every name in `add` is the user's tag, every name in `remove` is a
    /// tag the user takes off, and an edit named by neither is dropped, so
    /// a tag the rules derive comes back.
    pub fn replace_manual_tags(
        &mut self,
        message_ids: &[i64],
        add: &[String],
        remove: &[String],
    ) -> Result<(), Box<dyn Error>> {
        if message_ids.is_empty() {
            return Ok(());
        }
        let tx = self.write_transaction()?;
        {
            let mut clear =
                tx.prepare_cached("DELETE FROM tags WHERE message_id = ?1 AND manual != 0")?;
            for id in message_ids {
                clear.execute(params![id])?;
            }
        }
        for id in message_ids {
            write_manual_tags(&tx, *id, add, remove)?;
        }
        enqueue_reclassify(&tx, message_ids.iter().copied())?;
        tx.commit()?;
        Ok(())
    }

    /// Tags of one message, sorted.
    pub fn tags_of(&self, id: i64) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt =
            self.conn.prepare(
                "SELECT tag FROM tags WHERE message_id = ?1 AND manual != 2 ORDER BY tag",
            )?;
        let rows = stmt
            .query_map(params![id], |row| row.get(0))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// Writes one message's manual tag edits inside an open transaction: an
/// added name takes the row over from the rules, a removed one takes the
/// tag off. Both are upserts, so a name that changes sides keeps one row.
fn write_manual_tags(
    tx: &rusqlite::Transaction<'_>,
    message_id: i64,
    add: &[String],
    remove: &[String],
) -> Result<(), rusqlite::Error> {
    let mut upsert = tx.prepare_cached(
        "INSERT INTO tags (message_id, tag, manual) VALUES (?1, ?2, ?3)
         ON CONFLICT(message_id, tag) DO UPDATE SET manual = ?3",
    )?;
    for tag in add {
        upsert.execute(params![message_id, tag, 1])?;
    }
    for tag in remove {
        upsert.execute(params![message_id, tag, 2])?;
    }
    Ok(())
}
