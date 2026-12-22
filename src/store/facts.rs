//! Message facts, loaded for the rules engine at the width it asks for.

use super::*;

impl EmailStore {
    /// Loads every message's rule-relevant facts for classification.
    /// Derived state (tags/folders) is left empty — classification rebuilds it.
    /// Reads everything; for a ruleset that cannot touch bodies or most
    /// headers, [`EmailStore::load_facts_for`] loads a fraction of the data
    /// at a fraction of the cost.
    pub fn load_facts(&self) -> Result<Vec<(i64, MessageFacts)>, Box<dyn Error>> {
        self.load_facts_for(&FactNeeds::everything())
    }

    /// [`EmailStore::load_facts`], but only the facts `needs` says any rule
    /// can read: bodies load when (and only where) body-reading rules can
    /// reach them, headers load for referenced field names only. Facts the
    /// ruleset cannot see load as empty — evaluation over them is unchanged
    /// because those reads can never produce a match.
    pub fn load_facts_for(
        &self,
        needs: &FactNeeds,
    ) -> Result<Vec<(i64, MessageFacts)>, Box<dyn Error>> {
        self.load_facts_impl(needs, false)
    }

    /// [`EmailStore::load_facts_for`] restricted to `ids`: nothing outside
    /// the set is materialized. The SQL-narrowed classification path uses
    /// this so an inbox-sized corpus never loads for a handful of
    /// candidates.
    pub fn load_facts_for_ids(
        &self,
        needs: &FactNeeds,
        ids: &[i64],
    ) -> Result<Vec<(i64, MessageFacts)>, Box<dyn Error>> {
        fill_temp(
            &self.conn,
            "CREATE TEMP TABLE IF NOT EXISTS narrow_ids (id INTEGER PRIMARY KEY);
             DELETE FROM narrow_ids;",
            "INSERT OR IGNORE INTO narrow_ids (id) VALUES (?1)",
            ids,
        )?;
        self.load_facts_impl(needs, true)
    }

    /// `restricted` limits every read to the ids in the `narrow_ids` temp
    /// table (populated by [`EmailStore::load_facts_for_ids`]).
    fn load_facts_impl(
        &self,
        needs: &FactNeeds,
        restricted: bool,
    ) -> Result<Vec<(i64, MessageFacts)>, Box<dyn Error>> {
        let only = |clause: &'static str| if restricted { clause } else { "" };
        let mut stmt = self.conn.prepare(&format!(
            "SELECT id, account, imap_folder, from_name, from_addr, to_addrs,
                    cc_addrs, subject, size_bytes, date, flags,
                    EXISTS(SELECT 1 FROM attachments a WHERE a.message_id = messages.id),
                    COALESCE(thread_id, id)
             FROM messages{}",
            only(" WHERE id IN (SELECT id FROM narrow_ids)")
        ))?;
        let mut out = Vec::new();
        let rows = stmt.query_map([], |row| {
            let flags: i64 = row.get(10)?;
            Ok((
                row.get::<_, i64>(0)?,
                MessageFacts {
                    id: row.get(0)?,
                    account: row.get(1)?,
                    server_folder: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                    from_name: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                    from_addr: row.get(4)?,
                    to_addrs: row.get(5)?,
                    cc_addrs: row.get(6)?,
                    subject: row.get(7)?,
                    body_text: String::new(),
                    size_bytes: row.get::<_, i64>(8)? as u64,
                    date: row.get(9)?,
                    seen: flags & 1 != 0,
                    answered: flags & 2 != 0,
                    flagged: flags & 4 != 0,
                    draft: flags & 8 != 0,
                    flag_color: ((flags >> FLAG_COLOR_SHIFT) & FLAG_COLOR_MASK) as u8,
                    has_attachment: row.get(11)?,
                    thread_id: row.get(12)?,
                    ..MessageFacts::default()
                },
            ))
        })?;
        for row in rows {
            out.push(row?);
        }
        let index: std::collections::HashMap<i64, usize> =
            out.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();

        // Bodies: everything, nothing, or the union of the FTS gates.
        match &needs.bodies {
            BodyNeeds::None => {}
            BodyNeeds::All => {
                let mut bodies = self.conn.prepare(&format!(
                    "SELECT message_id, body_text FROM message_text{}",
                    only(" WHERE message_id IN (SELECT id FROM narrow_ids)")
                ))?;
                for row in bodies.query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })? {
                    let (id, body) = row?;
                    if let Some(&i) = index.get(&id) {
                        out[i].1.body_text = body;
                    }
                }
            }
            BodyNeeds::Gated(gates) => {
                let match_expr = gates.join(" OR ");
                let mut bodies = self.conn.prepare(&format!(
                    "SELECT message_id, body_text FROM message_text
                     WHERE message_id IN (SELECT rowid FROM messages_fts
                                          WHERE messages_fts MATCH ?1){}",
                    only(" AND message_id IN (SELECT id FROM narrow_ids)")
                ))?;
                for row in bodies.query_map(params![match_expr], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
                })? {
                    let (id, body) = row?;
                    if let Some(&i) = index.get(&id) {
                        out[i].1.body_text = body;
                    }
                }
            }
        }

        // Headers: all of them, or one index range per referenced name.
        match &needs.headers {
            HeaderNeeds::All => {
                self.load_header_rows(
                    &format!(
                        "SELECT message_id, name, value FROM headers{}",
                        only(" WHERE message_id IN (SELECT id FROM narrow_ids)")
                    ),
                    &[],
                    &index,
                    &mut out,
                )?;
            }
            HeaderNeeds::Only(names) if names.is_empty() => {}
            HeaderNeeds::Only(names) => {
                // Chunks stay under SQLite's variable limit; each name is an
                // index range over idx_headers_name.
                let names: Vec<&String> = names.iter().collect();
                for_chunks(&names, 400, |chunk, placeholders| {
                    let sql = format!(
                        "SELECT message_id, name, value FROM headers WHERE name IN ({placeholders}){}",
                        only(" AND message_id IN (SELECT id FROM narrow_ids)")
                    );
                    let params: Vec<&dyn rusqlite::ToSql> =
                        chunk.iter().map(|n| n as &dyn rusqlite::ToSql).collect();
                    self.load_header_rows(&sql, &params, &index, &mut out)
                })?;
            }
        }
        // Manual tags are sacred facts: classification must see them (they
        // seed the evaluation overlay) even though derived tags start fresh.
        let mut manual = self.conn.prepare(&format!(
            "SELECT message_id, tag FROM tags WHERE manual = 1{}",
            only(" AND message_id IN (SELECT id FROM narrow_ids)")
        ))?;
        for row in manual.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, tag) = row?;
            if let Some(&i) = index.get(&id) {
                out[i].1.tags.insert(tag);
            }
        }
        Ok(out)
    }

    /// Appends `(message_id, name, value)` rows from `sql` into the matching
    /// facts, via the row-id → index map from the messages scan.
    fn load_header_rows(
        &self,
        sql: &str,
        params: &[&dyn rusqlite::ToSql],
        index: &std::collections::HashMap<i64, usize>,
        out: &mut [(i64, MessageFacts)],
    ) -> Result<(), Box<dyn Error>> {
        let mut headers = self.conn.prepare(sql)?;
        let rows = headers.query_map(params, |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (id, name, value) = row?;
            if let Some(&i) = index.get(&id) {
                out[i].1.headers.push((name, value));
            }
        }
        Ok(())
    }

    /// Like `load_facts`, but with the stored derived state (tags, placements)
    /// filled in, so query predicates like `tag:` and `in:` see it. Not for
    /// classification — classify derives that state fresh and must not start
    /// from the previous run's output.
    pub fn load_facts_with_state(&self) -> Result<Vec<(i64, MessageFacts)>, Box<dyn Error>> {
        let mut out = self.load_facts()?;
        let index: std::collections::HashMap<i64, usize> =
            out.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
        let mut tags =
            self.conn.prepare("SELECT message_id, tag FROM tags WHERE manual != 2")?;
        for row in tags.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, tag) = row?;
            if let Some(&i) = index.get(&id) {
                out[i].1.tags.insert(tag);
            }
        }
        let mut folders = self.conn.prepare(
            "SELECT p.message_id, f.path
             FROM placements p JOIN folders f ON f.id = p.folder_id",
        )?;
        for row in folders.query_map([], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })? {
            let (id, path) = row?;
            if let Some(&i) = index.get(&id) {
                out[i].1.folders.insert(path);
            }
        }
        Ok(out)
    }
}

/// Reads one streamed row into facts. Column order matches [`BASE_COLS`]
/// (plus `body_text` last when selected).
pub(super) fn row_to_facts(
    row: &rusqlite::Row<'_>,
    inline_body: bool,
) -> Result<crate::rules::rules_engine::eval::MessageFacts, rusqlite::Error> {
    let flags: i64 = row.get(9)?;
    Ok(crate::rules::rules_engine::eval::MessageFacts {
        id: row.get(0)?,
        from_name: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
        from_addr: row.get(5)?,
        to_addrs: row.get(6)?,
        cc_addrs: row.get(7)?,
        subject: row.get(8)?,
        body_text: if inline_body {
            row.get::<_, Option<String>>(13)?.unwrap_or_default()
        } else {
            String::new()
        },
        size_bytes: row.get::<_, i64>(10)? as u64,
        date: row.get(1)?,
        seen: flags & 1 != 0,
        answered: flags & 2 != 0,
        flagged: flags & 4 != 0,
        draft: flags & 8 != 0,
        flag_color: ((flags >> FLAG_COLOR_SHIFT) & FLAG_COLOR_MASK) as u8,
        has_attachment: false,
        account: row.get(2)?,
        server_folder: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        thread_id: row.get(11)?,
        ..Default::default()
    })
}
