//! What a message carries: attachment rows, and payloads read out of the raw
//! copy.

use super::*;

impl EmailStore {
    /// The named attachments of one message, in the order the MIME tree
    /// gave them. A part with no file name is not something a forward can
    /// list, so it is left out.
    pub fn attachments_of(&self, id: i64) -> Result<Vec<AttachedFile>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT file_name, mime_type, size_bytes FROM attachments
             WHERE message_id = ?1 AND file_name IS NOT NULL ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![id], |row| {
                Ok(AttachedFile {
                    file_name: row.get(0)?,
                    mime_type: row.get(1)?,
                    size_bytes: row.get(2)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The attached files of one message with their bytes, decoded from the
    /// raw copy the store kept. Empty when that copy is gone — the metadata
    /// rows outlive it, so a message can list files it can no longer hand
    /// over.
    pub fn attachment_payloads(
        &self,
        id: i64,
    ) -> Result<Vec<crate::content::email::AttachmentPayload>, Box<dyn Error>> {
        Ok(self
            .raw_body(id)?
            .map(|raw| crate::content::email::extract_attachments(&raw))
            .unwrap_or_default())
    }

    /// One part of a message, the one its body links to by Content-ID,
    /// with its bytes. `None` when the message carries no such part, or
    /// when the raw copy it would be read from is gone.
    pub fn linked_part(
        &self,
        id: i64,
        cid: &str,
    ) -> Result<Option<crate::content::email::AttachmentPayload>, Box<dyn Error>> {
        Ok(self.raw_body(id)?.and_then(|raw| crate::content::email::extract_part(&raw, cid)))
    }

    /// Read attachment presence for the returned rows in bounded batches.
    pub(crate) fn list_attachments(&self, rows: &mut [ListedRow]) -> Result<(), rusqlite::Error> {
        for chunk in rows.chunks_mut(500) {
            let placeholders = placeholders(chunk.len());
            let mut statement = self.conn.prepare(&format!(
                "SELECT DISTINCT message_id FROM attachments WHERE message_id IN ({placeholders})"
            ))?;
            let ids = statement.query_map(rusqlite::params_from_iter(chunk.iter().map(|row| row.id)), |row| row.get::<_, i64>(0))?
                .collect::<Result<HashSet<_>, _>>()?;
            for row in chunk { row.has_attachment = ids.contains(&row.id); }
        }
        Ok(())
    }

    pub fn row_has_attachment(&self, id: i64) -> Result<bool, rusqlite::Error> {
        let exists: bool = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM attachments WHERE message_id = ?1)",
            params![id],
            |row| row.get(0),
        )?;
        Ok(exists)
    }
}
