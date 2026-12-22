//! Plain listings: recent, per account, per folder, per tag, full-text
//! search, and one message.

use super::*;

impl EmailStore {
    /// Most recent messages, newest first. Trashed messages are hidden;
    /// the trash folder's own view lists them.
    pub fn list_recent(&self, limit: u32) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        let (filter, mut args) = self.trash_filter("")?;
        args.push(rusqlite::types::Value::from(limit as i64));
        let cols = listed_cols("");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {cols}
             FROM messages WHERE 1=1{filter} ORDER BY date DESC, id DESC LIMIT ?",
        ))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), listed_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Most recent messages for one account, newest first. Trashed
    /// messages are hidden; the trash folder's own view lists them.
    pub fn list_account(
        &self,
        account: &str,
        limit: u32,
    ) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        let (filter, trash_args) = self.trash_filter("")?;
        let mut args = vec![rusqlite::types::Value::from(account.to_string())];
        args.extend(trash_args);
        args.push(rusqlite::types::Value::from(limit as i64));
        let cols = listed_cols("");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT {cols}
             FROM messages
             WHERE account = ?{filter}
             ORDER BY date DESC, id DESC LIMIT ?",
        ))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), listed_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Full-text search over sender, subject, and body text.
    ///
    /// Matches word segments (FTS5 tokens; a segment is a run of
    /// alphanumeric/`_`/`-` chars), so `zus` finds "ZUS" but not
    /// "Zuschlag". Multiple terms must all be present (implicit AND), and a
    /// double-quoted section is one phrase: `"meta ads" receipt` requires the
    /// segments "meta ads" adjacent plus "receipt" anywhere.
    ///
    /// This is the thin structural-only entry point; the full query language
    /// (fields, tags, folders, globs, regexes) is executed by
    /// [`crate::rules::query`], which plans a parsed predicate into one of these
    /// SQL shapes plus an optional exact residual.
    pub fn search(&self, query: &str, limit: u32) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        let match_query = build_match_query(query);
        if match_query.is_empty() {
            return Ok(Vec::new());
        }
        let plan = SqlQuery { fts: Some(match_query), ..Default::default() };
        self.query_rows(&plan, limit, chrono::Utc::now().timestamp())
    }

    /// The highest message id in the store, or 0 when it holds none.
    ///
    /// Ids rise as mail is stored, so this marks "everything known now"
    /// for a caller that wants only what lands after it asked.
    pub fn newest_message_id(&self) -> Result<i64, Box<dyn Error>> {
        let newest: i64 =
            self.conn.query_row("SELECT COALESCE(MAX(id), 0) FROM messages", [], |row| row.get(0))?;
        Ok(newest)
    }

    /// The ids of messages stored after `after`, oldest first, at most
    /// `limit` of them.
    pub fn message_ids_after(&self, after: i64, limit: usize) -> Result<Vec<i64>, Box<dyn Error>> {
        let mut stmt =
            self.conn.prepare("SELECT id FROM messages WHERE id > ?1 ORDER BY id LIMIT ?2")?;
        let ids = stmt
            .query_map(rusqlite::params![after, limit as i64], |row| row.get::<_, i64>(0))?
            .collect::<Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    /// A single stored message with its text content, by id.
    pub fn get_message(&self, id: i64) -> Result<Option<ShownMessage>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT m.id, m.date, m.from_name, m.from_addr, m.to_addrs, m.cc_addrs,
                    m.subject, t.body_text, m.account, m.imap_folder,
                    m.in_reply_to, (m.flags & 8) != 0
             FROM messages m LEFT JOIN message_text t ON t.message_id = m.id
             WHERE m.id = ?1",
        )?;
        let mut rows = stmt.query_map(params![id], |row| {
            Ok(ShownMessage {
                id: row.get(0)?,
                date: row.get(1)?,
                from_name: row.get(2)?,
                from_addr: row.get(3)?,
                to_addrs: row.get(4)?,
                cc_addrs: row.get(5)?,
                subject: row.get(6)?,
                tags: Vec::new(),
                body_text: row.get(7)?,
                account: row.get(8)?,
                imap_folder: row.get(9)?,
                body_html: None,
                reply_to: None,
                message_id: None,
                in_reply_to: row.get(10)?,
                references: None,
                draft: row.get(11)?,
                attachments: Vec::new(),
            })
        })?;
        let mut message = rows.next().transpose()?;
        drop(rows);
        drop(stmt);
        if let Some(message) = &mut message {
            message.tags = self.tags_of(id)?;
            for (name, value) in self.load_row_headers(id)? {
                let field = match name.as_str() {
                    "reply-to" => &mut message.reply_to,
                    "message-id" => &mut message.message_id,
                    "references" => &mut message.references,
                    _ => continue,
                };
                // A repeated header is the first one; later copies of a
                // single-instance field are not the message's own.
                field.get_or_insert(value);
            }
            message.attachments = self.attachments_of(id)?;
        }
        if let (Some(message), Some(raw)) = (&mut message, self.raw_body(id)?) {
            let (plain, html) = crate::content::email::extract_bodies(&raw);
            if plain.is_some() || html.is_some() {
                message.body_text = plain;
                message.body_html = html;
            }
        }
        Ok(message)
    }

    /// The stored message as text, newlines normalized: what the sender
    /// actually wrote, headers and MIME parts included, before anything
    /// here parsed it. `None` when no raw copy was kept.
    pub fn message_source(&self, id: i64) -> Result<Option<String>, Box<dyn Error>> {
        Ok(self
            .raw_body(id)?
            .map(|raw| String::from_utf8_lossy(&raw).replace("\r\n", "\n")))
    }

    /// The stored message byte for byte as it arrived, for a copy written
    /// to disk. `None` when no raw copy was kept.
    pub fn raw_message(&self, id: i64) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
        self.raw_body(id)
    }

    /// Raw RFC 5322 bytes of a message, if kept.
    pub(super) fn raw_body(&self, id: i64) -> Result<Option<Vec<u8>>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare("SELECT raw FROM bodies WHERE message_id = ?1")?;
        let mut rows = stmt.query_map(params![id], |row| row.get(0))?;
        Ok(rows.next().transpose()?)
    }

    /// SQL fragment (`AND NOT (...)` clauses using anonymous `?`s) plus its
    /// parameters, hiding messages sitting in a trash folder from the
    /// regular views. `prefix` qualifies the messages table columns (`""`
    /// or `"m."`). Folder views scan by path and bypass this, so the trash
    /// folder itself still lists its messages.
    fn trash_filter(
        &self,
        prefix: &str,
    ) -> Result<(String, Vec<rusqlite::types::Value>), Box<dyn Error>> {
        let mut clause = String::new();
        let mut args = Vec::new();
        let mut stmt = self
            .conn
            .prepare_cached("SELECT account, path, COALESCE(special_use, '') FROM imap_folders")?;
        let folders = stmt.query_map([], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for folder in folders {
            let (account, path, role) = folder?;
            if !folder_is_trash(&path) && role != SpecialUse::Trash.as_str() {
                continue;
            }
            clause.push_str(&format!(
                " AND NOT ({prefix}account = ? AND {prefix}imap_folder = ?)"
            ));
            args.push(rusqlite::types::Value::from(account));
            args.push(rusqlite::types::Value::from(path));
        }
        Ok((clause, args))
    }

    /// Messages in a server or rule-derived folder (including descendants),
    /// newest first.
    ///
    /// Each descendant folder is an index range scan over
    /// `idx_messages_folder_date` (plus a placements-driven scan per derived
    /// folder); the arms are merged by date, so the cost is proportional to
    /// the rows returned, not to the size of the store.
    pub fn list_folder(&self, path: &str, limit: u32) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        self.list_folder_scoped(None, path, limit)
    }

    /// Messages in a server or rule-derived folder for one account (including
    /// descendants), newest first.
    pub fn list_account_folder(
        &self,
        account: &str,
        path: &str,
        limit: u32,
    ) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        self.list_folder_scoped(Some(account), path, limit)
    }

    /// Shared body of [`Self::list_folder`] and [`Self::list_account_folder`].
    /// Descendant folders are scanned per path (index-driven) and merged.
    fn list_folder_scoped(
        &self,
        account: Option<&str>,
        path: &str,
        limit: u32,
    ) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        let query = SqlQuery {
            account: account.map(str::to_string),
            folder_tree: Some((account.map(str::to_string), path.to_string())),
            ..Default::default()
        };
        // No residual here — only the rendered columns are read back, so the
        // arms can stay inside `idx_messages_list_folder`.
        let needs = ResidualNeeds { list_columns: true, ..Default::default() };
        let mut rows = Vec::with_capacity((limit as usize).min(1024));
        self.stream_candidates(&query, &needs, limit as i64, &mut |_| Ok(true), &mut |row| {
            if rows.len() < limit as usize {
                rows.push(row.into_listed_row());
            }
            Ok(rows.len() < limit as usize)
        })?;
        self.list_attachments(&mut rows)?;
        self.list_notes(&mut rows)?;
        Ok(rows)
    }

    /// Messages carrying a tag or any of its descendant tags, newest
    /// first. Trashed messages are hidden; the trash folder's own view
    /// lists them.
    pub fn list_tag(&self, tag: &str, limit: u32) -> Result<Vec<ListedRow>, Box<dyn Error>> {
        let (filter, trash_args) = self.trash_filter("m.")?;
        let mut args = vec![rusqlite::types::Value::from(tag.to_string())];
        args.extend(trash_args);
        args.push(rusqlite::types::Value::from(limit as i64));
        let cols = listed_cols("m.");
        let mut stmt = self.conn.prepare(&format!(
            "SELECT DISTINCT {cols}
             FROM tags t
             JOIN messages m ON m.id = t.message_id
             WHERE (t.tag = ?1
                OR substr(t.tag, 1, length(?1) + 1) = ?1 || '/'){filter}
             ORDER BY m.date DESC, m.id DESC LIMIT ?",
        ))?;
        let rows = stmt
            .query_map(rusqlite::params_from_iter(args), listed_row)?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// The thirteen columns of a [`ListedRow`], in the order [`listed_row`] reads
/// them. `prefix` qualifies each one — empty when `messages` is the only
/// table in the statement, `m.` when it is joined under that alias.
fn listed_cols(prefix: &str) -> String {
    let p = prefix;
    let owner = if p.is_empty() { "messages." } else { p };
    format!(
        "{p}id, {p}date, {p}from_name, {p}from_addr, {p}subject,
                    ({p}flags & 1) = 0, ({p}flags & 4) != 0, COALESCE({p}thread_id, {p}id),
                    COALESCE({p}parent_id, 0),
                    ({p}flags >> {FLAG_COLOR_SHIFT}) & {FLAG_COLOR_MASK}, {p}imap_folder,
                    EXISTS (SELECT 1 FROM attachments a WHERE a.message_id = {owner}id),
                    (SELECT n.note FROM notes n WHERE n.message_id = {owner}id)"
    )
}

/// Reads one [`ListedRow`] out of a row selected through [`listed_cols`].
fn listed_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ListedRow> {
    Ok(ListedRow {
        id: row.get(0)?,
        date: row.get(1)?,
        from_name: row.get(2)?,
        from_addr: row.get(3)?,
        subject: row.get(4)?,
        unread: row.get(5)?,
        flagged: row.get(6)?,
        thread_id: row.get(7)?,
        parent_id: row.get(8)?,
        flag_color: row.get::<_, i64>(9)? as u8,
        folder: row.get(10)?,
        has_attachment: row.get(11)?,
        note: row.get(12)?,
    })
}

/// Turns user input into an FTS5 MATCH expression.
///
/// Double-quoted sections become phrases; everything else word terms. All
/// terms are emitted as FTS5 quoted strings (implicit AND between them),
/// which neutralizes MATCH operator syntax in user input. An unclosed quote
/// treats the rest of the input as a phrase.
fn build_match_query(query: &str) -> String {
    let mut terms: Vec<String> = Vec::new();
    for (i, section) in query.split('"').enumerate() {
        let in_phrase = i % 2 == 1;
        let words: Vec<&str> = section.split_whitespace().collect();
        if words.is_empty() {
            continue;
        }
        if in_phrase {
            terms.push(format!("\"{}\"", words.join(" ")));
        } else {
            terms.extend(words.iter().map(|w| format!("\"{w}\"")));
        }
    }
    terms.join(" ")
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
            from_name: Some("Ada".into()),
            from_addr: "ada@example.com".into(),
            to_addrs: "me@example.com".into(),
            cc_addrs: String::new(),
            subject: subject.into(),
            in_reply_to: None,
            flags: MessageFlags::default(),
            size_bytes: 1000,
            headers: vec![],
            body: subject.as_bytes().to_vec(),
            body_text: subject.into(),
            attachments: vec![],
        }
    }

    fn shown(row: &ListedRow) -> (i64, String, bool, bool, u8, i64, i64, String, bool, Option<String>) {
        (
            row.id,
            row.subject.clone(),
            row.unread,
            row.flagged,
            row.flag_color,
            row.thread_id,
            row.parent_id,
            row.folder.clone(),
            row.has_attachment,
            row.note.clone(),
        )
    }

    /// The three listings select through one column list, qualified or not;
    /// a message reachable through all of them has to read the same in each.
    #[test]
    fn every_listing_reads_the_same_row() {
        let mut store = EmailStore::open_rekeying(":memory:", &[]).expect("open");
        store.upsert_messages(&[message(1, "plain"), message(2, "marked")]).expect("upsert");
        let marked = store.list_recent(10).unwrap()[0].id;
        store.set_message_flags(&[marked], Some(true), Some(true), Some(3)).expect("flag");
        store.set_manual_tags(marked, &["todo".to_string()], &[]).expect("tag");
        store.set_notes(&[marked], "call back").expect("note");

        let recent = store.list_recent(10).unwrap();
        let account = store.list_account("work", 10).unwrap();
        let tagged = store.list_tag("todo", 10).unwrap();
        assert_eq!(recent.len(), 2);
        let shown_all = |rows: &[ListedRow]| rows.iter().map(shown).collect::<Vec<_>>();
        assert_eq!(shown_all(&recent), shown_all(&account));
        assert_eq!(tagged.len(), 1);
        assert_eq!(shown(&tagged[0]), shown(&recent[0]));
        assert_eq!(tagged[0].flag_color, 3);
        assert_eq!(tagged[0].note.as_deref(), Some("call back"));
        assert!(tagged[0].flagged && !tagged[0].unread);
        assert!(recent[1].unread && !recent[1].flagged);
    }

    #[test]
    fn listed_columns_carry_their_prefix_everywhere() {
        let cols = listed_cols("m.");
        assert!(!cols.contains(" flags") && !cols.contains("(flags"));
        assert!(!cols.contains("messages."));
        assert!(listed_cols("").contains("a.message_id = messages.id"));
    }
}
