//! Turning raw messages into rows: parsing, attachment parts, addresses, and
//! the upsert.

use super::*;

impl NewMessage {
    /// Parses a raw RFC 5322 message into an ingestible form.
    ///
    /// A message no parse makes sense of is still stored: raw, with no
    /// headers and no text. Refusing it would fail the batch it came in, and
    /// every pass after would fetch the same batch and fail again.
    pub fn from_raw_email(
        account: &str,
        imap_folder: &str,
        uidvalidity: u32,
        imap_uid: u32,
        flags: MessageFlags,
        size_bytes: u64,
        raw: &[u8],
    ) -> Result<Self, Box<dyn Error>> {
        let mut message = NewMessage {
            account: account.to_string(),
            imap_folder: imap_folder.to_string(),
            uidvalidity,
            imap_uid,
            rfc_message_id: None,
            date: 0,
            from_name: None,
            from_addr: String::new(),
            to_addrs: String::new(),
            cc_addrs: String::new(),
            subject: String::new(),
            in_reply_to: None,
            flags,
            size_bytes,
            headers: Vec::new(),
            body: raw.to_vec(),
            body_text: String::new(),
            attachments: Vec::new(),
        };
        let mut repaired = Vec::new();
        let Ok(mail) = crate::content::email::parse_mail(raw, &mut repaired) else {
            return Ok(message);
        };
        let parsed = &mail.headers;

        let get = |name: &str| -> Option<String> {
            parsed
                .iter()
                .find(|h| h.get_key_ref().eq_ignore_ascii_case(name))
                .map(|h| h.get_value())
        };

        message.date = get("date")
            .and_then(|d| mailparse::dateparse(&d).ok())
            .unwrap_or(0);

        if let Some(raw) = get("from") {
            (message.from_name, message.from_addr) = parse_single_address(&raw);
        }

        message.headers = parsed
            .iter()
            .map(|h| {
                let raw_name = h.get_key();
                (raw_name.to_ascii_lowercase(), raw_name, h.get_value())
            })
            .collect();

        collect_parts(&mail, &mut message.body_text, &mut message.attachments);

        message.rfc_message_id = get("message-id");
        message.to_addrs = get("to").unwrap_or_default();
        message.cc_addrs = get("cc").unwrap_or_default();
        message.subject = get("subject").unwrap_or_default();
        message.in_reply_to = get("in-reply-to");
        Ok(message)
    }
}

/// Walks the MIME tree, splitting content into searchable text and attachments.
fn collect_parts(part: &mailparse::ParsedMail, text: &mut String, out: &mut Vec<NewAttachment>) {
    let disposition = part.get_content_disposition();
    if crate::content::email::is_attached_file(part, &disposition) {
        out.push(NewAttachment {
            mime_type: part.ctype.mimetype.clone(),
            file_name: crate::content::email::attachment_file_name(part, &disposition),
            content_id: part
                .headers
                .iter()
                .find(|h| h.get_key_ref().eq_ignore_ascii_case("content-id"))
                .map(|h| h.get_value()),
            size_bytes: part.get_body_raw().map(|body| body.len() as u64).unwrap_or(0),
        });
        return;
    }

    if part.subparts.is_empty() {
        if part.ctype.mimetype.starts_with("text/")
            && let Ok(body) = part.get_body() {
                if !text.is_empty() {
                    text.push('\n');
                }
                text.push_str(&body);
            }
        return;
    }
    for sub in &part.subparts {
        collect_parts(sub, text, out);
    }
}

/// Fills in the names of attachment rows that have none, by re-walking the
/// raw messages they belong to. A message whose row count no longer matches
/// its MIME tree is left alone: without that agreement there is no saying
/// which row a part names.
pub(super) fn name_attachments_from_content_type(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let ids: Vec<i64> = conn
        .prepare("SELECT DISTINCT message_id FROM attachments WHERE file_name IS NULL")?
        .query_map([], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for id in ids {
        let raw: Option<Vec<u8>> = conn
            .query_row("SELECT raw FROM bodies WHERE message_id = ?1", params![id], |row| row.get(0))
            .optional()?;
        let Some(raw) = raw else { continue };
        let mut repaired = Vec::new();
        let Ok(mail) = crate::content::email::parse_mail(&raw, &mut repaired) else { continue };
        let mut text = String::new();
        let mut parts = Vec::new();
        collect_parts(&mail, &mut text, &mut parts);
        let rows: Vec<i64> = conn
            .prepare("SELECT id FROM attachments WHERE message_id = ?1 ORDER BY id")?
            .query_map(params![id], |row| row.get(0))?
            .collect::<Result<_, _>>()?;
        if rows.len() != parts.len() {
            continue;
        }
        for (row, part) in rows.iter().zip(&parts) {
            let Some(file_name) = &part.file_name else { continue };
            conn.execute(
                "UPDATE attachments SET file_name = ?2 WHERE id = ?1 AND file_name IS NULL",
                params![row, file_name],
            )?;
        }
    }
    Ok(())
}

/// Records the inline files of messages stored before those counted as
/// attachments. Only a raw message carrying a `name` parameter is parsed —
/// a part without one is never a file — and only one whose walk now finds
/// more files than it has rows is rewritten; its rows are replaced whole, so
/// their order stays the MIME order the payloads are indexed by.
pub(super) fn record_inline_attachments(conn: &Connection) -> Result<(), Box<dyn Error>> {
    let tx = conn.unchecked_transaction()?;
    {
        let mut stmt = tx.prepare(
            "SELECT b.message_id, b.raw,
                    (SELECT COUNT(*) FROM attachments a WHERE a.message_id = b.message_id)
             FROM bodies b
             WHERE instr(b.raw, CAST('name=' AS BLOB)) > 0
                OR instr(b.raw, CAST('name*' AS BLOB)) > 0",
        )?;
        let mut rows = stmt.query([])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let raw: Vec<u8> = row.get(1)?;
            let count: i64 = row.get(2)?;
            let mut repaired = Vec::new();
            let Ok(mail) = crate::content::email::parse_mail(&raw, &mut repaired) else { continue };
            let mut text = String::new();
            let mut parts = Vec::new();
            collect_parts(&mail, &mut text, &mut parts);
            if parts.len() as i64 > count {
                found.push((id, parts));
            }
        }
        drop(rows);
        for (id, parts) in found {
            tx.execute("DELETE FROM attachments WHERE message_id = ?1", params![id])?;
            for a in parts {
                tx.execute(
                    "INSERT INTO attachments (message_id, mime_type, file_name, content_id, size_bytes)
                     VALUES (?1,?2,?3,?4,?5)",
                    params![id, a.mime_type, a.file_name, a.content_id, a.size_bytes as i64],
                )?;
            }
        }
    }
    tx.commit()?;
    Ok(())
}

/// `From:` display parts: (name, address) of the first mailbox.
fn parse_single_address(raw: &str) -> (Option<String>, String) {
    match mailparse::addrparse(raw) {
        Ok(list) => match list.extract_single_info() {
            Some(info) => (info.display_name, info.addr),
            None => (None, raw.to_string()),
        },
        Err(_) => (None, raw.to_string()),
    }
}

/// All (name, address) mailboxes in a raw address-list header value,
/// with group members flattened. Unparsable input yields nothing.
pub(crate) fn parse_address_list(raw: &str) -> Vec<(Option<String>, String)> {
    let Ok(list) = mailparse::addrparse(raw) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for addr in list.iter() {
        match addr {
            mailparse::MailAddr::Single(info) => {
                out.push((info.display_name.clone(), info.addr.clone()));
            }
            mailparse::MailAddr::Group(group) => {
                for info in &group.addrs {
                    out.push((info.display_name.clone(), info.addr.clone()));
                }
            }
        }
    }
    out
}

impl EmailStore {
    /// Inserts or refreshes messages by their IMAP sync identity.
    /// Header and attachment rows are rewritten. Every touched row is queued
    /// for reclassification: the rules have never seen a new message, and a
    /// refreshed one may carry server flags they read.
    ///
    /// A message whose move out of the folder it is offered under is still
    /// queued is passed over; see [`EmailStore::move_messages`].
    pub fn upsert_messages(&mut self, messages: &[NewMessage]) -> Result<(), Box<dyn Error>> {
        let settled_before = self.settled_before();
        let tx = self.write_transaction()?;
        let mut touched = Vec::with_capacity(messages.len());
        let mut observed = Vec::with_capacity(messages.len());
        for m in messages {
            // The server lists the message here. A move or delete the
            // reader made speaks for it until the server is seen to carry
            // it out: a pass that read the folder before the push would
            // otherwise file the row back where the reader watched it leave.
            match seen_in_folder(&tx, &m.account, &m.imap_folder, m.uidvalidity, m.imap_uid, settled_before)? {
                Seen::Held => continue,
                Seen::Unclaimed | Seen::Conceded(_) => {}
            }
            tx.execute(
                "INSERT INTO messages (
                    account, imap_folder, uidvalidity, imap_uid,
                    rfc_message_id, date, from_name, from_addr,
                    to_addrs, cc_addrs, subject, in_reply_to, flags, size_bytes
                 ) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14)
                 ON CONFLICT(account, imap_folder, uidvalidity, imap_uid)
                 DO UPDATE SET flags = excluded.flags",
                params![
                    m.account,
                    m.imap_folder,
                    m.uidvalidity,
                    m.imap_uid,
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
            let id: i64 = tx.query_row(
                "SELECT id FROM messages
                 WHERE account = ?1 AND imap_folder = ?2
                   AND uidvalidity = ?3 AND imap_uid = ?4",
                params![m.account, m.imap_folder, m.uidvalidity, m.imap_uid],
                |row| row.get(0),
            )?;
            touched.push(id);
            observed.push((id, m.flags));
            // The local copy of a move into this folder yields to the
            // server's copy, and hands it what the reader did meanwhile.
            supersede_placeholder(
                &tx,
                id,
                &m.account,
                &m.imap_folder,
                m.uidvalidity,
                m.imap_uid,
                m.rfc_message_id.as_deref(),
            )?;
            tx.execute(
                "INSERT INTO bodies (message_id, raw) VALUES (?1, ?2)
                 ON CONFLICT(message_id) DO UPDATE SET raw = excluded.raw",
                params![id, m.body],
            )?;
            // Written after the message row exists (the foreign key needs
            // it); the FTS triggers on this table complete the index entry
            // the message insert opened with an empty body.
            tx.execute(
                "INSERT INTO message_text (message_id, body_text) VALUES (?1, ?2)
                 ON CONFLICT(message_id) DO UPDATE SET body_text = excluded.body_text",
                params![id, m.body_text],
            )?;
            tx.execute("DELETE FROM headers WHERE message_id = ?1", params![id])?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT INTO headers (message_id, name, raw_name, value) VALUES (?1,?2,?3,?4)",
                )?;
                for (name, raw_name, value) in &m.headers {
                    insert.execute(params![id, name, raw_name, value])?;
                }
            }
            tx.execute("DELETE FROM attachments WHERE message_id = ?1", params![id])?;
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
        // A server refresh must not visually undo a user action which has not
        // reached IMAP yet; where it reports what the user asked for, the
        // action is done and stops being held.
        reconcile_flag_events(&tx, &observed, settled_before)?;
        overlay_flag_events(&tx)?;
        enqueue_reclassify(&tx, touched)?;
        tx.commit()?;
        Ok(())
    }
}
