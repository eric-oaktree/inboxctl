//! Sidebar counts and the sites a change moves them at.

use super::*;

impl EmailStore {
    /// Which sidebar counts each of `ids` sits in: its account and every
    /// folder — server and rule-derived — counting it.
    ///
    /// Two callers read this. The sidebar totals the sites of everything the
    /// `count` rules match; the window applies the sites of a marked row to
    /// the counts already on screen, so the folder tree moves with the mark
    /// rather than after the write lands and the sidebar is recounted.
    /// Whether a given message moves a count is the caller's to decide, from
    /// the rows it has painted: a mark still queued for the store has already
    /// changed the screen, so the stored flags cannot answer that question
    /// during a run of marks.
    ///
    /// A message in a folder the rules stay out of sits in no count (see
    /// [`UnruledFolders`]): the rules leave that mail alone and the marks
    /// they ask for skip it, so reading one in the trash moves no number.
    pub fn count_sites(&self, ids: &[i64]) -> Result<Vec<CountSite>, Box<dyn Error>> {
        let mut sites = Vec::new();
        let unruled = self.unruled_folders()?;
        // Chunked so a whole-view mark stays inside SQLite's parameter limit.
        for_chunks(ids, 400, |chunk, placeholders| {
            let params = rusqlite::params_from_iter(chunk.iter().copied());
            let mut changed = self.conn.prepare(&format!(
                "SELECT id, account, imap_folder FROM messages
                 WHERE id IN ({placeholders})",
            ))?;
            let mut by_id = std::collections::HashMap::<i64, CountSite>::new();
            let rows = changed.query_map(
                rusqlite::params_from_iter(chunk.iter().copied()),
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                    ))
                },
            )?;
            for row in rows {
                let (id, account, folder) = row?;
                if unruled.holds(&account, &folder) {
                    continue;
                }
                by_id.insert(id, CountSite { account, paths: vec![folder] });
            }
            if by_id.is_empty() {
                return Ok(());
            }
            let mut placed = self.conn.prepare(&format!(
                "SELECT p.message_id, f.path
                 FROM placements p JOIN folders f ON f.id = p.folder_id
                 WHERE p.message_id IN ({placeholders})",
            ))?;
            let rows = placed.query_map(params, |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })?;
            for row in rows {
                let (id, path) = row?;
                if let Some(site) = by_id.get_mut(&id)
                    && !site.paths.contains(&path)
                {
                    site.paths.push(path);
                }
            }
            sites.extend(by_id.into_values());
            Ok::<(), rusqlite::Error>(())
        })?;
        Ok(sites)
    }

    /// Number of unread messages stored for one account.
    pub fn account_unread_count(&self, account: &str) -> Result<u64, Box<dyn Error>> {
        Ok(self.conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account = ?1 AND (flags & 1) = 0",
            params![account],
            |row| row.get::<_, i64>(0),
        )? as u64)
    }

    /// The accounts holding at least one stored message.
    ///
    /// An account absent from this list has never brought anything down,
    /// which is what the window reads as a first synchronization still
    /// running.
    pub fn accounts_with_messages(&self) -> Result<Vec<String>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare("SELECT DISTINCT account FROM messages")?;
        let mut accounts = Vec::new();
        for row in stmt.query_map([], |row| row.get::<_, String>(0))? {
            accounts.push(row?);
        }
        Ok(accounts)
    }

    /// All tags with the number of messages carrying each.
    pub fn tags_with_counts(&self) -> Result<Vec<(String, u64)>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT tag, COUNT(message_id) FROM tags \
             WHERE manual != 2 GROUP BY tag ORDER BY tag",
        )?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get::<_, i64>(1)? as u64)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}
