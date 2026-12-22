//! The address book: harvested correspondents, composer picks and colours.

use super::*;

impl EmailStore {
    /// Rebuilds the address book from every address in the stored messages
    /// (From, To, Cc). Harvested fields (name, first/last seen, count) are
    /// recomputed; user customizations (color) are preserved. Entries whose
    /// address no longer appears anywhere keep their row. Idempotent; run
    /// after every sync. Returns the number of distinct addresses seen.
    pub fn reap_addresses(&mut self) -> Result<u64, Box<dyn Error>> {
        use std::collections::HashMap;

        struct Seen {
            name: Option<String>,
            name_date: i64,
            first: i64,
            last: i64,
            count: u64,
        }
        let mut seen: HashMap<String, Seen> = HashMap::new();
        let mut note = |addr: &str, name: Option<&str>, date: i64| {
            let addr = addr.trim().to_ascii_lowercase();
            if addr.is_empty() || !addr.contains('@') {
                return;
            }
            let name = name.map(str::trim).filter(|n| !n.is_empty());
            let entry = seen.entry(addr).or_insert(Seen {
                name: None,
                name_date: i64::MIN,
                first: date,
                last: date,
                count: 0,
            });
            entry.first = entry.first.min(date);
            entry.last = entry.last.max(date);
            entry.count += 1;
            // The most recently used display name wins.
            if let Some(name) = name
                && date >= entry.name_date {
                    entry.name = Some(name.to_string());
                    entry.name_date = date;
                }
        };

        {
            let mut stmt = self.conn.prepare(
                "SELECT from_name, from_addr, to_addrs, cc_addrs, date FROM messages",
            )?;
            let rows = stmt.query_map([], |row| {
                Ok((
                    row.get::<_, Option<String>>(0)?,
                    row.get::<_, String>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, i64>(4)?,
                ))
            })?;
            for row in rows {
                let (from_name, from_addr, to_addrs, cc_addrs, date) = row?;
                note(&from_addr, from_name.as_deref(), date);
                for raw in [&to_addrs, &cc_addrs] {
                    for (name, addr) in parse_address_list(raw) {
                        note(&addr, name.as_deref(), date);
                    }
                }
            }
        }

        let total = seen.len() as u64;
        let tx = self.write_transaction()?;
        {
            let mut upsert = tx.prepare_cached(
                "INSERT INTO address_book (addr, name, first_seen, last_seen, seen_count)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT(addr) DO UPDATE SET
                     name = excluded.name,
                     first_seen = excluded.first_seen,
                     last_seen = excluded.last_seen,
                     seen_count = excluded.seen_count",
            )?;
            for (addr, s) in &seen {
                upsert.execute(params![addr, s.name, s.first, s.last, s.count as i64])?;
            }
        }
        tx.commit()?;
        Ok(total)
    }

    /// All address-book entries, most seen first.
    pub fn address_book(&self) -> Result<Vec<AddressEntry>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT addr, name, color, first_seen, last_seen, seen_count, picked_count
             FROM address_book ORDER BY seen_count DESC, addr",
        )?;
        let rows = stmt
            .query_map([], |row| {
                Ok(AddressEntry {
                    addr: row.get(0)?,
                    name: row.get(1)?,
                    color: row.get(2)?,
                    first_seen: row.get(3)?,
                    last_seen: row.get(4)?,
                    seen_count: row.get::<_, i64>(5)? as u64,
                    picked_count: row.get::<_, i64>(6)? as u64,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// The address book as completion candidates: the string a composer
    /// puts in a recipient field, the bare address behind it, and the two
    /// use records that rank the offers — the messages it appeared in,
    /// and the times it was chosen from this list. Most-picked first,
    /// then most-seen, so candidates the records cannot separate still
    /// come in a settled order.
    pub fn address_suggestions(&self) -> Result<Vec<AddressSuggestion>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT addr, name, seen_count, last_seen, picked_count, last_picked
             FROM address_book ORDER BY picked_count DESC, seen_count DESC, addr",
        )?;
        let rows = stmt
            .query_map([], |row| {
                let addr: String = row.get(0)?;
                let name: Option<String> = row.get(1)?;
                Ok(AddressSuggestion {
                    label: match name.filter(|name| !name.is_empty()) {
                        Some(name) => format!("{name} <{addr}>"),
                        None => addr.clone(),
                    },
                    addr,
                    seen_count: row.get::<_, i64>(2)? as u64,
                    last_seen: row.get(3)?,
                    picked_count: row.get::<_, i64>(4)? as u64,
                    last_picked: row.get(5)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Records that the user chose this address in a composer, at Unix
    /// time `at` — taken from the completion list, or written out by hand
    /// and sent to. This is the one part of the address book the user
    /// writes rather than the mail: reaping recomputes what was harvested
    /// and leaves these two columns alone, so a choice keeps counting
    /// however often the book is rebuilt. Creates the entry when the
    /// address was never reaped — an address typed in full is in the book
    /// from the moment it is used, without waiting for the sent message to
    /// come back from the server and be harvested.
    ///
    /// `name` is the display name it was written under, kept for a row the
    /// reaping has no name for; a name harvested from mail is the better
    /// one and is left alone.
    pub fn note_address_pick(
        &mut self,
        addr: &str,
        name: Option<&str>,
        at: i64,
    ) -> Result<(), Box<dyn Error>> {
        let name = name.map(str::trim).filter(|name| !name.is_empty());
        self.conn.execute(
            "INSERT INTO address_book (addr, name, picked_count, last_picked)
             VALUES (?1, ?2, 1, ?3)
             ON CONFLICT(addr) DO UPDATE SET
                 name = COALESCE(name, excluded.name),
                 picked_count = picked_count + 1,
                 last_picked = excluded.last_picked",
            params![addr.trim().to_ascii_lowercase(), name, at],
        )?;
        Ok(())
    }

    /// Sets (or with `None` clears) an entry's display color. Creates the
    /// entry if the address was never reaped, so customization is never
    /// lost to ordering. Stub for richer per-entry appearance settings.
    pub fn set_address_color(
        &mut self,
        addr: &str,
        color: Option<&str>,
    ) -> Result<(), Box<dyn Error>> {
        self.conn.execute(
            "INSERT INTO address_book (addr, color) VALUES (?1, ?2)
             ON CONFLICT(addr) DO UPDATE SET color = excluded.color",
            params![addr.trim().to_ascii_lowercase(), color],
        )?;
        Ok(())
    }

    /// Address -> user color, for painting senders in list and header views.
    pub fn address_colors(
        &self,
    ) -> Result<std::collections::HashMap<String, String>, Box<dyn Error>> {
        let mut stmt = self
            .conn
            .prepare("SELECT addr, color FROM address_book WHERE color IS NOT NULL")?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<_, _>>()?;
        Ok(rows)
    }
}
