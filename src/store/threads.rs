//! Threading: rebuilding conversations, thread closure, and whole-thread
//! classification chunks.

use super::*;

/// Bumped whenever thread grouping or reply links change, so every store
/// rebuilds them on the next open rather than keeping ids computed by the
/// previous rule. v2: ids only from angle brackets, plus `parent_id`.
/// v3: a `thread` key skips mail the headers already thread.
const THREADING_VERSION: &str = "v3";

/// The message ids in one `Message-ID` / `In-Reply-To` / `References`
/// header value, in the order they appear.
///
/// Only angle-bracketed ids count, because `In-Reply-To` is routinely
/// followed by prose — Rmail writes `<id@host> (message from Eli Zaretskii
/// on Sun, 10 Aug 2026 ...)`. Treating those words as ids made every
/// mailing-list message that shared one ("from", "on", a weekday) collapse
/// into a single thread. A value with no brackets at all falls back to
/// whitespace tokens that look like ids, for the clients that omit them.
pub fn message_id_tokens(value: &str) -> Vec<String> {
    let mut ids = Vec::new();
    let mut rest = value;
    while let Some(open) = rest.find('<') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('>') else { break };
        let id = after[..close].trim();
        if !id.is_empty() {
            ids.push(id.to_string());
        }
        rest = &after[close + 1..];
    }
    if ids.is_empty() {
        ids.extend(
            value
                .split_whitespace()
                .map(|token| token.trim_matches(',').trim())
                .filter(|token| token.contains('@'))
                .map(str::to_string),
        );
    }
    ids
}

impl EmailStore {
    /// Recomputes thread ids for all messages: union-find over the
    /// Message-ID / In-Reply-To / References graph. A thread id is the
    /// smallest message row id in its component. Idempotent and cheap;
    /// run after every sync. Returns the number of threads.
    /// [`EmailStore::rebuild_threads`], skipped when the message set is
    /// unchanged since the last rebuild (headers are immutable after
    /// ingest, so threads cannot have changed either). Classification
    /// paths use this: reclassifying an unchanged store must not pay for
    /// a corpus-wide header scan. Does not repair externally drifted
    /// thread ids — call `rebuild_threads` directly for that.
    pub fn ensure_threads(&mut self) -> Result<u64, Box<dyn Error>> {
        let marker = self.thread_marker()?;
        let last: Option<(String, String)> = self
            .conn
            .query_row(
                "SELECT value,
                        (SELECT value FROM meta WHERE key = 'thread_count')
                 FROM meta WHERE key = 'threads_rebuilt_for'",
                [],
                |row| Ok((row.get(0)?, row.get::<_, Option<String>>(1)?.unwrap_or_default())),
            )
            .optional()?;
        if let Some((rebuilt_for, count)) = &last
            && *rebuilt_for == marker
                && let Ok(count) = count.parse() {
                    return Ok(count);
                }
        self.rebuild_threads()
    }

    /// Identity of the current message set for [`EmailStore::ensure_threads`],
    /// stamped with [`THREADING_VERSION`] so a store threaded by an older
    /// rule regroups itself once instead of keeping its stale ids until the
    /// next message arrives.
    fn thread_marker(&self) -> Result<String, rusqlite::Error> {
        let of_messages: String = self.conn.query_row(
            "SELECT COUNT(*) || ':' || COALESCE(MAX(id), 0) || ':' ||
                    COALESCE((SELECT value FROM meta WHERE key = 'thread_keys_generation'), 0)
             FROM messages",
            [],
            |row| row.get(0),
        )?;
        Ok(format!("{THREADING_VERSION}:{of_messages}"))
    }

    /// The messages the `thread` rules identified by `fingerprint` (see
    /// `thread_key_fingerprint`) have not looked at yet. Keys another
    /// version of the rules chose are dropped first, so a changed rule
    /// looks at every message again. An empty fingerprint, no rule choosing
    /// a key, leaves nothing to look at.
    pub fn thread_keys_pending(&mut self, fingerprint: &str) -> Result<Vec<i64>, Box<dyn Error>> {
        let current: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'thread_keys_for'", [], |row| row.get(0))
            .optional()?;
        if current.as_deref().unwrap_or_default() != fingerprint {
            let tx = self.write_transaction()?;
            let dropped = tx.execute("DELETE FROM thread_keys", [])?;
            tx.execute("DELETE FROM thread_key_scan", [])?;
            tx.execute(
                "INSERT INTO meta (key, value) VALUES ('thread_keys_for', ?1)
                 ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                params![fingerprint],
            )?;
            if dropped > 0 {
                bump_thread_keys_generation(&tx)?;
            }
            tx.commit()?;
        }
        if fingerprint.is_empty() {
            return Ok(Vec::new());
        }
        let mut stmt = self.conn.prepare(
            "SELECT m.id FROM messages m
             LEFT JOIN thread_key_scan s ON s.message_id = m.id
             WHERE s.message_id IS NULL",
        )?;
        let ids = stmt.query_map([], |row| row.get(0))?.collect::<Result<Vec<i64>, _>>()?;
        Ok(ids)
    }

    /// The messages waiting on the reclassification queue: the ones whose
    /// tags or folder may have changed since the `thread` rules looked at
    /// them, each with when the rules first looked at it (`None` for one
    /// they never have). Read without draining; the rules pass drains it.
    pub fn thread_keys_queued(&self) -> Result<Vec<QueuedForKeys>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare(
            "SELECT q.message_id, s.scanned_at FROM reclassify_queue q
             LEFT JOIN thread_key_scan s ON s.message_id = q.message_id",
        )?;
        let ids = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(ids)
    }

    /// Records that the `thread` rules looked at `scanned` and chose `keys`
    /// among them at `now`, replacing what they chose for those messages
    /// before. A message keeps the time it was first looked at. A
    /// message removed since it was read is skipped. A key added or dropped
    /// makes the next [`EmailStore::ensure_threads`] regroup.
    pub fn record_thread_keys(
        &mut self,
        scanned: &[i64],
        keys: &[(i64, String)],
        now: i64,
    ) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        {
            let mut scan = tx.prepare(
                "INSERT OR IGNORE INTO thread_key_scan (message_id, scanned_at)
                 SELECT id, ?2 FROM messages WHERE id = ?1",
            )?;
            for id in scanned {
                scan.execute(params![id, now])?;
            }
            let chosen: std::collections::HashSet<(i64, &str)> =
                keys.iter().map(|(id, key)| (*id, key.as_str())).collect();
            let mut stored = tx.prepare("SELECT key FROM thread_keys WHERE message_id = ?1")?;
            let mut drop = tx.prepare("DELETE FROM thread_keys WHERE message_id = ?1 AND key = ?2")?;
            let mut changed = 0;
            for id in scanned {
                let before = stored
                    .query_map(params![id], |row| row.get(0))?
                    .collect::<Result<Vec<String>, _>>()?;
                for key in before.iter().filter(|key| !chosen.contains(&(*id, key.as_str()))) {
                    changed += drop.execute(params![id, key])?;
                }
            }
            let mut insert = tx.prepare(
                "INSERT OR IGNORE INTO thread_keys (message_id, key)
                 SELECT id, ?2 FROM messages WHERE id = ?1",
            )?;
            for (id, key) in keys {
                changed += insert.execute(params![id, key])?;
            }
            if changed > 0 {
                bump_thread_keys_generation(&tx)?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    pub fn rebuild_threads(&mut self) -> Result<u64, Box<dyn Error>> {
        use std::collections::HashMap;

        let marker = self.thread_marker()?;

        // message row id -> (header name, value): its own Message-ID and
        // everything it references.
        let rows: Vec<(i64, String, String)> = {
            let mut stmt = self.conn.prepare(
                "SELECT message_id, name, value FROM headers
                 WHERE name IN ('message-id', 'in-reply-to', 'references')",
            )?;
            
            stmt
                .query_map([], |row| {
                    Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?))
                })?
                .collect::<Result<Vec<_>, _>>()?
        };

        // A key a `thread` rule chose joins messages the way a shared
        // Message-ID does. The NUL prefix keeps it apart from every real id,
        // which is header text and never holds one. No message owns a key,
        // so it links no reply to a parent.
        let keyed: Vec<(i64, String)> = {
            let mut stmt = self.conn.prepare("SELECT message_id, key FROM thread_keys")?;
            stmt.query_map([], |row| Ok((row.get(0)?, format!("        // Union-find keyed by row id.
{}", row.get::<_, String>(1)?))))?
                .collect::<Result<Vec<_>, _>>()?
        };

        // Union-find keyed by row id.
        let mut parent: HashMap<i64, i64> = HashMap::new();
        fn find(parent: &mut HashMap<i64, i64>, x: i64) -> i64 {
            let p = *parent.entry(x).or_insert(x);
            if p == x {
                return x;
            }
            let root = find(parent, p);
            parent.insert(x, root);
            root
        }
        fn union(parent: &mut HashMap<i64, i64>, a: i64, b: i64) {
            let (ra, rb) = (find(parent, a), find(parent, b));
            if ra != rb {
                // Smaller root wins, so thread ids are stable minimums.
                let (lo, hi) = (ra.min(rb), ra.max(rb));
                parent.insert(hi, lo);
            }
        }

        // First message seen for each message-id token claims it; later
        // messages sharing a token are unioned with the claimant. Two
        // replies to a parent that never reached this store still thread
        // together, because they claim the absent parent's id between them.
        let mut claimant: HashMap<String, i64> = HashMap::new();
        // Who actually *is* each message-id, from `Message-ID` headers only —
        // a reply naming an id in `In-Reply-To` does not own it. This is what
        // turns a reference into a parent link.
        let mut owner: HashMap<String, i64> = HashMap::new();
        // The id each message replies to: `In-Reply-To`, else the last entry
        // of `References` (the nearest ancestor).
        let mut replies_to: HashMap<i64, String> = HashMap::new();
        for (msg, name, value) in rows {
            let tokens = message_id_tokens(&value);
            if name == "message-id" {
                if let Some(token) = tokens.first() {
                    owner.entry(token.clone()).or_insert(msg);
                }
            } else if let Some(token) = tokens.last() {
                // In-Reply-To wins over References; the map keeps the first
                // writer, so seed References only where it is still empty.
                match name.as_str() {
                    "in-reply-to" => {
                        replies_to.insert(msg, token.clone());
                    }
                    _ => {
                        replies_to.entry(msg).or_insert_with(|| token.clone());
                    }
                }
            }
            for token in tokens {
                match claimant.get(&token) {
                    Some(&other) => union(&mut parent, msg, other),
                    None => {
                        claimant.insert(token, msg);
                    }
                }
            }
        }
        // A key joins only mail the headers leave alone: a message that
        // replies to another, or one another message in the store replies
        // to. A number that turns up in two unrelated conversations (an
        // image link, a tracking id) would otherwise merge both threads.
        let mut header_thread_size: HashMap<i64, usize> = HashMap::new();
        let nodes: Vec<i64> = parent.keys().copied().collect();
        for node in nodes {
            *header_thread_size.entry(find(&mut parent, node)).or_default() += 1;
        }
        let header_threaded: std::collections::HashSet<i64> = keyed
            .iter()
            .map(|(msg, _)| *msg)
            .filter(|&msg| {
                replies_to.contains_key(&msg)
                    || header_thread_size.get(&find(&mut parent, msg)).is_some_and(|&size| size > 1)
            })
            .collect();
        for (msg, token) in keyed {
            if header_threaded.contains(&msg) {
                continue;
            }
            match claimant.get(&token) {
                Some(&other) => union(&mut parent, msg, other),
                None => {
                    claimant.insert(token, msg);
                }
            }
        }
        // A reply's parent is the message that owns the id it answers.
        let parents: HashMap<i64, i64> = replies_to
            .iter()
            .filter_map(|(&msg, token)| {
                let parent = *owner.get(token)?;
                (parent != msg).then_some((msg, parent))
            })
            .collect();

        let ids: Vec<i64> = {
            let mut stmt = self.conn.prepare("SELECT id FROM messages")?;
            
            stmt
                .query_map([], |row| row.get(0))?
                .collect::<Result<Vec<i64>, _>>()?
        };
        // Root per message id, in memory — no row writes yet.
        let roots: HashMap<i64, i64> =
            ids.iter().map(|&id| (id, find(&mut parent, id))).collect();
        let thread_count = roots.values().collect::<std::collections::HashSet<_>>().len();

        // Diff the computed roots against the stored thread ids in one
        // sequential pass, then write only the rows that actually change.
        // Updating every row (the previous approach) walks the primary key
        // once per message — random seeks across a multi-GB store — and
        // each changed row fires the FTS rewrite trigger, so a no-op rebuild
        // must touch nothing.
        let tx = self.write_transaction()?;
        let mut changed: Vec<(i64, i64, Option<i64>)> = Vec::new();
        {
            {
                let mut stmt = tx.prepare("SELECT id, thread_id, parent_id FROM messages")?;
                let rows = stmt.query_map([], |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Option<i64>>(1)?,
                        row.get::<_, Option<i64>>(2)?,
                    ))
                })?;
                for row in rows {
                    let (id, current, current_parent) = row?;
                    // A message the header pass did not see (inserted since)
                    // keeps its own id as root; the next rebuild threads it.
                    let root = roots.get(&id).copied().unwrap_or(id);
                    let parent = parents.get(&id).copied();
                    if current != Some(root) || current_parent != parent {
                        changed.push((id, root, parent));
                    }
                }
            }
            if !changed.is_empty() {
                let mut update = tx.prepare(
                    "UPDATE messages SET thread_id = ?2, parent_id = ?3 WHERE id = ?1",
                )?;
                for (id, root, parent) in &changed {
                    update.execute(params![id, root, parent])?;
                }
            }
        }
        let mut save = tx.prepare(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        )?;
        save.execute(params!["threads_rebuilt_for", marker])?;
        save.execute(params!["thread_count", thread_count.to_string()])?;
        drop(save);
        // A moved thread id changes what a `thread:` term sees of the
        // message, so a regrouped row is a changed row.
        enqueue_reclassify(&tx, changed.iter().map(|(id, _, _)| *id))?;
        tx.commit()?;
        Ok(thread_count as u64)
    }

    /// Every message sharing a thread with any of `ids`, the ids themselves
    /// included. A `thread:` predicate is the only way one message's state
    /// reaches another's outcome, so a delta run widens to this set before
    /// classifying — and chunk boundaries never fall inside one of these
    /// groups.
    pub fn thread_closure(&self, ids: &[i64]) -> Result<Vec<i64>, Box<dyn Error>> {
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let mut threads = std::collections::BTreeSet::new();
        for_chunks(ids, 400, |chunk, placeholders| {
            let mut stmt = self.conn.prepare(&format!(
                "SELECT DISTINCT COALESCE(thread_id, id) FROM messages
                 WHERE id IN ({placeholders})"
            ))?;
            for row in stmt
                .query_map(rusqlite::params_from_iter(chunk), |row| row.get::<_, i64>(0))?
            {
                threads.insert(row?);
            }
            Ok::<(), rusqlite::Error>(())
        })?;
        let threads: Vec<i64> = threads.into_iter().collect();
        let mut out = std::collections::BTreeSet::new();
        for_chunks(&threads, 400, |chunk, placeholders| {
            // A thread id is its own smallest member's row id, so rows with a
            // NULL thread_id are reached by the `id IN` arm.
            let mut stmt = self.conn.prepare(&format!(
                "SELECT id FROM messages
                 WHERE thread_id IN ({placeholders}) OR id IN ({placeholders})"
            ))?;
            let params = rusqlite::params_from_iter(chunk.iter().chain(chunk.iter()));
            for row in stmt.query_map(params, |row| row.get::<_, i64>(0))? {
                out.insert(row?);
            }
            Ok::<(), rusqlite::Error>(())
        })?;
        Ok(out.into_iter().collect())
    }

    /// The whole store split into classification chunks of roughly
    /// `chunk_size` messages: the threads holding `priority` first, in the
    /// order those ids arrive, then every other thread newest first.
    ///
    /// A chunk is always a whole number of threads. `thread:` scope is the
    /// only cross-message coupling in the rule language, so a chunk that
    /// never splits a thread can be classified on its own and reach the same
    /// answer a whole-store pass would.
    pub fn classification_chunks(
        &self,
        priority: &[i64],
        chunk_size: usize,
    ) -> Result<Vec<Vec<i64>>, Box<dyn Error>> {
        let chunk_size = chunk_size.max(1);
        // thread id -> its members, and the newest date in the thread.
        let mut members: std::collections::HashMap<i64, Vec<i64>> = Default::default();
        let mut newest: std::collections::HashMap<i64, i64> = Default::default();
        {
            let mut stmt = self
                .conn
                .prepare("SELECT COALESCE(thread_id, id), id, date FROM messages")?;
            for row in stmt.query_map([], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            })? {
                let (thread, id, date) = row?;
                members.entry(thread).or_default().push(id);
                let slot = newest.entry(thread).or_insert(i64::MIN);
                *slot = (*slot).max(date);
            }
        }

        // Priority threads in the order their messages were handed to us,
        // then the rest newest first — the pass works outward from what the
        // window is showing.
        let mut order: Vec<i64> = Vec::with_capacity(members.len());
        let mut seen: std::collections::HashSet<i64> = Default::default();
        let thread_of: std::collections::HashMap<i64, i64> = members
            .iter()
            .flat_map(|(thread, ids)| ids.iter().map(move |id| (*id, *thread)))
            .collect();
        for id in priority {
            if let Some(&thread) = thread_of.get(id)
                && seen.insert(thread) {
                    order.push(thread);
                }
        }
        let mut rest: Vec<i64> =
            members.keys().copied().filter(|t| !seen.contains(t)).collect();
        rest.sort_by_key(|t| (std::cmp::Reverse(newest[t]), *t));
        order.extend(rest);

        let mut chunks: Vec<Vec<i64>> = Vec::new();
        let mut current: Vec<i64> = Vec::new();
        for thread in order {
            let ids = &members[&thread];
            if !current.is_empty() && current.len() + ids.len() > chunk_size {
                chunks.push(std::mem::take(&mut current));
            }
            current.extend_from_slice(ids);
        }
        if !current.is_empty() {
            chunks.push(current);
        }
        Ok(chunks)
    }
}

/// Counts a change to the stored `thread` keys, which the thread marker
/// reads so the next [`EmailStore::ensure_threads`] regroups.
fn bump_thread_keys_generation(conn: &Connection) -> Result<(), rusqlite::Error> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES ('thread_keys_generation', '1')
         ON CONFLICT(key) DO UPDATE SET value = CAST(value AS INTEGER) + 1",
        [],
    )?;
    Ok(())
}

/// A queued message and when the `thread` rules first looked at it.
pub type QueuedForKeys = (i64, Option<i64>);
