//! The message event log: what the reader did to a message that the server
//! has not yet been seen to carry, and how a server observation resolves
//! against it.
//!
//! A message's state is the resolution of two streams of events — the
//! reader's marks, moves and deletes here, and what synchronization
//! observes on the server. `messages` always holds the resolved state, so
//! every list, count and rule reads it and nothing else; this table holds
//! the local events still open, and is what an observation is resolved
//! against before it is written.
//!
//! One row per open event: the message, its server identity when the event
//! was made (a move captures the folder it left), the kind, the value, and
//! where the event stands with the server — `rev` counts the reader's
//! changes, `pushed_rev` the last one sent, `touched_at` when it was last
//! made. An observation of the same field resolves as:
//!
//! - inside [`EVENT_GRACE`] of the event: the reader is still acting on the
//!   message and every snapshot in flight predates them; the observation is
//!   not consulted at all;
//! - not yet pushed: the server has not heard the event; the observation
//!   predates it and is ignored;
//! - pushed and agreeing: the server carries the event; it is retired;
//! - pushed and disagreeing: a dispute. The first is expected — a snapshot
//!   fetched before the push landed — and is answered by pushing again. The
//!   second, after the server has been told twice, is another client, and
//!   the server's state is taken: a flag is left as reported, a move is made
//!   locally to the folder the server holds the message in.
//!
//! Pushes go out in event order within each kind, flags before moves before
//! deletes: a flag pushed after the move that took its message out of the
//! folder would address a UID that is gone.
//!
//! A pushed event nothing has observed for [`EVENT_HORIZON`] is swept: the
//! snapshot it was defending against was fetched long ago.

use super::*;

/// How long a message's state answers to the app alone after the reader
/// touched it. Fifteen seconds covers a run of marks and the pushes
/// trailing it.
pub const EVENT_GRACE: Duration = Duration::from_secs(15);

/// How long a pushed event is kept waiting for the server to be seen
/// carrying it. Past this, no snapshot in flight can predate the push.
pub const EVENT_HORIZON: Duration = Duration::from_secs(600);

/// How many times the server may contradict an event it has already been
/// sent before the message is handed over to it.
pub(super) const DISPUTE_LIMIT: i64 = 2;

/// What the reader did to a message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EventKind {
    Read,
    Flagged,
    FlagColor,
    Move,
    Delete,
}

impl EventKind {
    pub(super) fn as_str(self) -> &'static str {
        match self {
            EventKind::Read => "read",
            EventKind::Flagged => "flagged",
            EventKind::FlagColor => "flag_color",
            EventKind::Move => "move",
            EventKind::Delete => "delete",
        }
    }

    fn parse(kind: &str) -> Option<Self> {
        Some(match kind {
            "read" => EventKind::Read,
            "flagged" => EventKind::Flagged,
            "flag_color" => EventKind::FlagColor,
            "move" => EventKind::Move,
            "delete" => EventKind::Delete,
            _ => return None,
        })
    }

    /// Whether this event is about the message's flags.
    pub fn is_flag(self) -> bool {
        matches!(self, EventKind::Read | EventKind::Flagged | EventKind::FlagColor)
    }
}

/// An event the server has not been sent at its current revision.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OwedEvent {
    pub id: i64,
    /// The revision being sent. Handed back to
    /// [`EmailStore::confirm_events`] once sent, so a change made while the
    /// push was in flight is not confirmed along with it.
    pub rev: i64,
    /// The message, or `None` for a delete whose row is already gone.
    pub message_id: Option<i64>,
    /// Where the server holds the message, as far as the store knew when
    /// the event was made.
    pub folder: String,
    pub uidvalidity: u32,
    pub uid: u32,
    pub kind: EventKind,
    /// A flag's value: 0/1 for read and flagged, the number for a color.
    pub value: Option<i64>,
    /// A move's destination.
    pub target: Option<String>,
}

impl OwedEvent {
    pub fn read(&self) -> Option<bool> {
        (self.kind == EventKind::Read).then(|| self.value == Some(1))
    }

    pub fn flagged(&self) -> Option<bool> {
        (self.kind == EventKind::Flagged).then(|| self.value == Some(1))
    }

    pub fn color(&self) -> Option<u8> {
        (self.kind == EventKind::FlagColor).then(|| self.value.unwrap_or(0) as u8)
    }
}

/// The flag changes one message owes, folded from its flag events.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct OwedFlags {
    pub uid: u32,
    pub read: Option<bool>,
    pub flagged: Option<bool>,
    pub color: Option<u8>,
}

/// Folds a run of flag events into one change per UID, keeping their order.
pub fn fold_flags(events: &[OwedEvent]) -> Vec<OwedFlags> {
    let mut out: Vec<OwedFlags> = Vec::new();
    for event in events {
        let entry = match out.iter_mut().find(|entry| entry.uid == event.uid) {
            Some(entry) => entry,
            None => {
                out.push(OwedFlags { uid: event.uid, ..OwedFlags::default() });
                out.last_mut().expect("just pushed")
            }
        };
        match event.kind {
            EventKind::Read => entry.read = event.read(),
            EventKind::Flagged => entry.flagged = event.flagged(),
            EventKind::FlagColor => entry.color = event.color(),
            EventKind::Move | EventKind::Delete => {}
        }
    }
    out
}

/// What a server report of a message's presence in a folder resolves to,
/// against the events that speak for that identity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Seen {
    /// No open event claims the identity: the report stands.
    Unclaimed,
    /// A move or delete the server has not been seen to carry out speaks
    /// for the message; the report predates it and is not applied.
    Held,
    /// The server has kept the message there despite being told otherwise
    /// twice: the local move was undone and this row is back under the
    /// reported identity, ready for the report to update it.
    Conceded(i64),
}

impl EmailStore {
    /// Every event the account owes its server, in push order: flags, then
    /// moves, then deletes, each oldest first.
    ///
    /// A flag on the local copy of a pushed move is not owed yet: the copy
    /// has no server identity until the target folder's sync delivers it
    /// (see [`supersede_placeholder`]), and the identity the event captured
    /// names a UID the move took away.
    pub fn owed_events(&self, account: &str) -> Result<Vec<OwedEvent>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT e.id, e.rev, e.message_id, e.folder, e.uidvalidity, e.uid, e.kind, e.value, e.target
             FROM message_events e
             LEFT JOIN messages m ON m.id = e.message_id
             WHERE e.account = ?1 AND e.pushed_rev != e.rev
               AND NOT (e.kind IN ('read', 'flagged', 'flag_color')
                        AND m.imap_uid IS NULL
                        AND EXISTS (SELECT 1 FROM message_events mv
                                    WHERE mv.message_id = e.message_id AND mv.kind = 'move'
                                      AND mv.pushed_rev = mv.rev))
             ORDER BY CASE e.kind WHEN 'move' THEN 1 WHEN 'delete' THEN 2 ELSE 0 END, e.id",
        )?;
        let rows = stmt
            .query_map(params![account], |row| {
                Ok(OwedEvent {
                    id: row.get(0)?,
                    rev: row.get(1)?,
                    message_id: row.get(2)?,
                    folder: row.get(3)?,
                    uidvalidity: row.get(4)?,
                    uid: row.get(5)?,
                    kind: EventKind::parse(&row.get::<_, String>(6)?).unwrap_or(EventKind::Read),
                    value: row.get(7)?,
                    target: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }

    /// Whether the account owes its server any push.
    pub fn owes_push(&self, account: &str) -> Result<bool, Box<dyn Error>> {
        let owed: bool = self.conn.query_row(
            "SELECT EXISTS (SELECT 1 FROM message_events WHERE account = ?1 AND pushed_rev != rev)",
            params![account],
            |row| row.get(0),
        )?;
        Ok(owed)
    }

    /// Records that the server was sent these events. The revision is what
    /// makes this safe to call after a slow push: a change made while it was
    /// in flight carries a newer revision and stays owed.
    ///
    /// The events themselves stay: they remain the local truth for the
    /// message until a server observation is seen to carry them.
    pub fn confirm_events(&mut self, events: &[OwedEvent]) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        {
            let mut confirm = tx.prepare_cached(
                "UPDATE message_events SET pushed_rev = rev WHERE id = ?1 AND rev = ?2",
            )?;
            for event in events {
                confirm.execute(params![event.id, event.rev])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops events that name nothing the server has any more — a message
    /// destroyed upstream, a UIDVALIDITY that changed under them.
    pub fn retire_events(&mut self, events: &[OwedEvent]) -> Result<(), Box<dyn Error>> {
        let tx = self.write_transaction()?;
        {
            let mut retire = tx.prepare_cached("DELETE FROM message_events WHERE id = ?1")?;
            for event in events {
                retire.execute(params![event.id])?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Drops every open event of an account without sending it. For a
    /// server that keeps no per-message state (POP3): the marks themselves
    /// stay on the messages.
    pub fn retire_all_events(&mut self, account: &str) -> Result<(), Box<dyn Error>> {
        self.conn.execute("DELETE FROM message_events WHERE account = ?1", params![account])?;
        Ok(())
    }

    /// Drops pushed events, of messages and of the account, that nothing
    /// has observed for [`EVENT_HORIZON`]. Returns how many went.
    pub fn sweep_settled_events(&mut self) -> Result<usize, Box<dyn Error>> {
        let horizon = now_millis() - self.event_horizon.as_millis() as i64;
        let swept = self.conn.execute(
            "DELETE FROM message_events WHERE pushed_rev = rev AND touched_at <= ?1",
            params![horizon],
        )?;
        Ok(swept + account_events::sweep_account_events(&self.conn, horizon)?)
    }

    /// The open events of one message, oldest first. For tests and
    /// diagnostics; the program reads the resolved row.
    pub fn events_of(&self, message_id: i64) -> Result<Vec<OwedEvent>, Box<dyn Error>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id, rev, message_id, folder, uidvalidity, uid, kind, value, target
             FROM message_events WHERE message_id = ?1 ORDER BY id",
        )?;
        let rows = stmt
            .query_map(params![message_id], |row| {
                Ok(OwedEvent {
                    id: row.get(0)?,
                    rev: row.get(1)?,
                    message_id: row.get(2)?,
                    folder: row.get(3)?,
                    uidvalidity: row.get(4)?,
                    uid: row.get(5)?,
                    kind: EventKind::parse(&row.get::<_, String>(6)?).unwrap_or(EventKind::Read),
                    value: row.get(7)?,
                    target: row.get(8)?,
                })
            })?
            .collect::<Result<Vec<_>, _>>()?;
        Ok(rows)
    }
}

/// Where the server holds a message, as far as the store knows: the folder
/// a move took it out of, else the row's own identity. `None` for a row
/// with no server identity — the store's own draft, or the local copy of
/// a move whose server copy has not arrived.
///
/// A pushed move's identity names a UID the server has already retired.
/// `after_push` says whether to answer with it anyway: a flag made on the
/// local copy is recorded under it, to be re-keyed onto the server's copy
/// when that arrives, while a delete addressed to it would expunge nothing
/// and leave the message alive in its new folder.
pub(super) fn server_identity(
    conn: &Connection,
    message_id: i64,
    after_push: bool,
) -> Result<Option<(String, String, u32, u32)>, rusqlite::Error> {
    conn.query_row(
        "SELECT m.account,
                COALESCE(mv.folder, m.imap_folder),
                COALESCE(mv.uidvalidity, m.uidvalidity),
                COALESCE(mv.uid, m.imap_uid)
         FROM messages m
         LEFT JOIN message_events mv ON mv.message_id = m.id AND mv.kind = 'move'
                AND (?2 OR mv.pushed_rev != mv.rev)
         WHERE m.id = ?1",
        params![message_id, after_push],
        |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, Option<u32>>(2)?,
                row.get::<_, Option<u32>>(3)?,
            ))
        },
    )
    .optional()
    .map(|found| match found {
        Some((account, Some(folder), Some(uidvalidity), Some(uid))) => {
            Some((account, folder, uidvalidity, uid))
        }
        _ => None,
    })
}

/// Opens a flag event, or renews one: a new revision, owing a push and
/// disputing nothing. Whatever the server had been told before this
/// keystroke no longer stands, and an argument settled against the old
/// value does not carry over to the new one. A message with no server
/// identity keeps the mark locally and opens nothing.
pub(super) fn record_flag_event(
    conn: &Connection,
    message_id: i64,
    kind: EventKind,
    value: i64,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let Some((account, folder, uidvalidity, uid)) = server_identity(conn, message_id, true)? else {
        return Ok(());
    };
    conn.prepare_cached(
        "INSERT INTO message_events
             (message_id, account, folder, uidvalidity, uid, kind, value, touched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)
         ON CONFLICT(message_id, kind) DO UPDATE SET
             value = excluded.value,
             folder = excluded.folder,
             uidvalidity = excluded.uidvalidity,
             uid = excluded.uid,
             rev = message_events.rev + 1,
             pushed_rev = 0,
             disputes = 0,
             touched_at = excluded.touched_at",
    )?
    .execute(params![message_id, account, folder, uidvalidity, uid, kind.as_str(), value, now])?;
    Ok(())
}

/// Opens a move event for a message leaving `from` — its account, folder,
/// UIDVALIDITY and UID — or retargets the one already open: a re-move while
/// the first is still queued keeps the identity the server knows and only
/// changes where the message is going.
pub(super) fn record_move_event(
    conn: &Connection,
    message_id: i64,
    from: (&str, &str, u32, u32),
    target: &str,
    now: i64,
) -> Result<(), rusqlite::Error> {
    let (account, folder, uidvalidity, uid) = from;
    conn.prepare_cached(
        "INSERT INTO message_events
             (message_id, account, folder, uidvalidity, uid, kind, target, touched_at)
         VALUES (?1, ?2, ?3, ?4, ?5, 'move', ?6, ?7)
         ON CONFLICT(message_id, kind) DO UPDATE SET
             target = excluded.target,
             rev = message_events.rev + 1,
             pushed_rev = 0,
             disputes = 0,
             touched_at = excluded.touched_at",
    )?
    .execute(params![message_id, account, folder, uidvalidity, uid, target, now])?;
    Ok(())
}

/// Opens a delete event for a server identity whose local row is going.
/// The row's other events go with the row; this one outlives it.
pub(super) fn record_delete_event(
    conn: &Connection,
    account: &str,
    folder: &str,
    uidvalidity: u32,
    uid: u32,
    now: i64,
) -> Result<(), rusqlite::Error> {
    conn.prepare_cached(
        "INSERT INTO message_events (account, folder, uidvalidity, uid, kind, touched_at)
         SELECT ?1, ?2, ?3, ?4, 'delete', ?5
         WHERE NOT EXISTS (SELECT 1 FROM message_events
                           WHERE account = ?1 AND folder = ?2 AND uidvalidity = ?3
                             AND uid = ?4 AND kind = 'delete')",
    )?
    .execute(params![account, folder, uidvalidity, uid, now])?;
    Ok(())
}

/// Settles the flag events of messages the server just reported flags for.
///
/// Events inside their grace window are skipped whole. Past the window,
/// only events the server has already been sent are settled: one still
/// owing a push has not been heard yet. Agreement retires the event;
/// disagreement is a dispute, and [`DISPUTE_LIMIT`] decides when to stop.
pub(super) fn reconcile_flag_events(
    conn: &Connection,
    observed: &[(i64, MessageFlags)],
    settled_before: i64,
) -> Result<(), rusqlite::Error> {
    let mut retire = conn.prepare_cached(
        "DELETE FROM message_events
         WHERE message_id = ?1 AND pushed_rev = rev AND touched_at <= ?5
           AND ((kind = 'read' AND value = ?2)
                OR (kind = 'flagged' AND value = ?3)
                OR (kind = 'flag_color' AND value = ?4))",
    )?;
    let mut dispute = conn.prepare_cached(
        "UPDATE message_events SET disputes = disputes + 1, pushed_rev = 0
         WHERE message_id = ?1 AND pushed_rev = rev AND touched_at <= ?2
           AND kind IN ('read', 'flagged', 'flag_color')",
    )?;
    let mut concede = conn.prepare_cached(
        "DELETE FROM message_events
         WHERE message_id = ?1 AND disputes >= ?2 AND kind IN ('read', 'flagged', 'flag_color')",
    )?;
    for (id, flags) in observed {
        retire.execute(params![
            id,
            flags.seen as i64,
            flags.flagged as i64,
            flags.color as i64,
            settled_before
        ])?;
        // Whatever survived the retirement above and had been pushed is a
        // disagreement, so this needs no condition of its own.
        if dispute.execute(params![id, settled_before])? > 0 {
            concede.execute(params![id, DISPUTE_LIMIT])?;
        }
    }
    Ok(())
}

/// Writes the open flag events back onto their rows, after server flags
/// were stored: the resolved state is the reader's until the event settles.
pub(super) fn overlay_flag_events(conn: &Connection) -> Result<(), rusqlite::Error> {
    // Only rows whose bit disagrees are written. Every UPDATE of `messages`
    // fires the FTS rewrite trigger, and the log holds a row per message
    // marked lately: rewriting them all to the value they already carry
    // cost 170ms per rules pass on a 23k-message store, for one `m u`.
    conn.execute(
        "UPDATE messages
         SET flags = (flags & ~1) | e.value
         FROM (SELECT message_id, value FROM message_events WHERE kind = 'read') AS e
         WHERE messages.id = e.message_id AND (messages.flags & 1) != e.value",
        [],
    )?;
    conn.execute(
        "UPDATE messages
         SET flags = (flags & ~4) | (e.value << 2)
         FROM (SELECT message_id, value FROM message_events WHERE kind = 'flagged') AS e
         WHERE messages.id = e.message_id AND (messages.flags & 4) != (e.value << 2)",
        [],
    )?;
    conn.execute(
        "UPDATE messages
         SET flags = (flags & ~(15 << 8)) | e.bits
         FROM (SELECT message_id, (value & 15) << 8 AS bits
               FROM message_events WHERE kind = 'flag_color') AS e
         WHERE messages.id = e.message_id AND (messages.flags & (15 << 8)) != e.bits",
        [],
    )?;
    Ok(())
}

/// Resolves a server report that `(folder, uidvalidity, uid)` is still
/// present against the move or delete that took it away.
///
/// The same rule as flags: inside the grace window or before the push the
/// report is stale and the message is held; a pushed event past the window
/// is disputed once and re-pushed; a second contradiction hands the message
/// to the server. For a move that means moving it back locally under the
/// identity the server reports — the caller then applies the report to that
/// row as to any other. For a delete it means the message returns.
pub(super) fn seen_in_folder(
    conn: &Connection,
    account: &str,
    folder: &str,
    uidvalidity: u32,
    uid: u32,
    settled_before: i64,
) -> Result<Seen, rusqlite::Error> {
    let found = conn
        .prepare_cached(
            "SELECT id, message_id, kind, pushed_rev = rev, touched_at, disputes
             FROM message_events
             WHERE account = ?1 AND folder = ?2 AND uidvalidity = ?3 AND uid = ?4
               AND kind IN ('move', 'delete')
             ORDER BY id LIMIT 1",
        )?
        .query_row(params![account, folder, uidvalidity, uid], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, bool>(3)?,
                row.get::<_, i64>(4)?,
                row.get::<_, i64>(5)?,
            ))
        })
        .optional()?;
    let Some((event_id, message_id, kind, pushed, touched_at, disputes)) = found else {
        return Ok(Seen::Unclaimed);
    };
    if !pushed || touched_at > settled_before {
        return Ok(Seen::Held);
    }
    if disputes + 1 < DISPUTE_LIMIT {
        conn.execute(
            "UPDATE message_events SET disputes = disputes + 1, pushed_rev = 0 WHERE id = ?1",
            params![event_id],
        )?;
        return Ok(Seen::Held);
    }
    conn.execute("DELETE FROM message_events WHERE id = ?1", params![event_id])?;
    let Some(message_id) = message_id.filter(|_| kind == "move") else {
        return Ok(Seen::Unclaimed);
    };
    // The row goes back where the server has it. Another row already
    // carrying that identity is the server's copy fetched meanwhile; the
    // local copy yields to it.
    let taken: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM messages
                        WHERE account = ?1 AND imap_folder = ?2 AND uidvalidity = ?3
                          AND imap_uid = ?4 AND id != ?5)",
        params![account, folder, uidvalidity, uid, message_id],
        |row| row.get(0),
    )?;
    if taken {
        conn.execute("DELETE FROM messages WHERE id = ?1", params![message_id])?;
        return Ok(Seen::Unclaimed);
    }
    conn.execute(
        "UPDATE messages SET imap_folder = ?2, uidvalidity = ?3, imap_uid = ?4 WHERE id = ?1",
        params![message_id, folder, uidvalidity, uid],
    )?;
    // The flag events opened while the row was away named the identity it
    // is back under; nothing to re-key. Placements follow on reclassify.
    Ok(Seen::Conceded(message_id))
}

/// What a server report of the folder a known message sits in resolves to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum FolderReport {
    /// The report stands: nothing open contradicts it, or what did has
    /// settled — the move it agrees with is retired, or the move the server
    /// kept refusing has conceded and the row now moves locally to where
    /// the server holds it.
    Applies,
    /// A move the server has not been seen to carry out speaks for the
    /// row; the report is not applied to its folder.
    Held,
}

/// Resolves a report that a known message sits in `folder` against the
/// move the reader made, by the rule in the module docs.
pub(super) fn resolve_folder_report(
    conn: &Connection,
    message_id: i64,
    folder: &str,
    settled_before: i64,
) -> Result<FolderReport, rusqlite::Error> {
    let found = conn
        .prepare_cached(
            "SELECT id, target, pushed_rev = rev, touched_at, disputes
             FROM message_events WHERE message_id = ?1 AND kind = 'move'",
        )?
        .query_row(params![message_id], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, bool>(2)?,
                row.get::<_, i64>(3)?,
                row.get::<_, i64>(4)?,
            ))
        })
        .optional()?;
    let Some((event_id, target, pushed, touched_at, disputes)) = found else {
        return Ok(FolderReport::Applies);
    };
    let retire = |conn: &Connection| {
        conn.execute("DELETE FROM message_events WHERE id = ?1", params![event_id]).map(|_| ())
    };
    if target.as_deref() == Some(folder) {
        retire(conn)?;
        return Ok(FolderReport::Applies);
    }
    if !pushed || touched_at > settled_before {
        return Ok(FolderReport::Held);
    }
    if disputes + 1 < DISPUTE_LIMIT {
        conn.execute(
            "UPDATE message_events SET disputes = disputes + 1, pushed_rev = 0 WHERE id = ?1",
            params![event_id],
        )?;
        return Ok(FolderReport::Held);
    }
    retire(conn)?;
    Ok(FolderReport::Applies)
}

/// Settles the delete events of one folder against an inventory of it: an
/// identity the server no longer lists was expunged as asked (or by another
/// client — either way there is nothing left to do), and one recorded under
/// another UIDVALIDITY names nothing any more. `live_uids` is the temp
/// table the caller filled over `window`.
///
/// A move is not settled here. Its local copy still needs the identity the
/// event holds — for the flags the reader changes on it before the target
/// folder's sync delivers the server's copy — and it is settled when that
/// copy arrives ([`supersede_placeholder`]) or the copy is purged.
pub(super) fn absent_from_folder(
    conn: &Connection,
    account: &str,
    folder: &str,
    uidvalidity: u32,
    window: (u32, u32),
) -> Result<(), rusqlite::Error> {
    let (first, last) = window;
    conn.execute(
        "DELETE FROM message_events
         WHERE account = ?1 AND folder = ?2 AND kind = 'delete'
           AND (uidvalidity != ?3
                OR (uid BETWEEN ?4 AND ?5 AND uid NOT IN (SELECT uid FROM live_uids)))",
        params![account, folder, uidvalidity, first, last],
    )?;
    Ok(())
}

/// The server's copy of a locally moved message has arrived in the target
/// folder: the local copy (the row that shed its UID when it left) yields
/// to it. The move is done, and what the reader did to the message
/// meanwhile — flag events not yet pushed, tags put on by hand — carries
/// over to the row that now stands for it.
pub(super) fn supersede_placeholder(
    conn: &Connection,
    new_id: i64,
    account: &str,
    folder: &str,
    uidvalidity: u32,
    uid: u32,
    rfc_message_id: Option<&str>,
) -> Result<(), rusqlite::Error> {
    let Some(rfc_message_id) = rfc_message_id else { return Ok(()) };
    let placeholders: Vec<i64> = conn
        .prepare_cached(
            "SELECT id FROM messages
             WHERE account = ?1 AND imap_folder = ?2 AND rfc_message_id = ?3
               AND imap_uid IS NULL AND id != ?4",
        )?
        .query_map(params![account, folder, rfc_message_id, new_id], |row| row.get(0))?
        .collect::<Result<_, _>>()?;
    for old in placeholders {
        conn.execute(
            "DELETE FROM message_events WHERE message_id = ?1 AND kind = 'move'",
            params![old],
        )?;
        conn.execute(
            "UPDATE OR IGNORE message_events
             SET message_id = ?2, folder = ?3, uidvalidity = ?4, uid = ?5
             WHERE message_id = ?1",
            params![old, new_id, folder, uidvalidity, uid],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO tags (message_id, tag, manual)
             SELECT ?2, tag, manual FROM tags WHERE message_id = ?1 AND manual = 1",
            params![old, new_id],
        )?;
        conn.execute(
            "INSERT OR IGNORE INTO notes (message_id, note)
             SELECT ?2, note FROM notes WHERE message_id = ?1",
            params![old, new_id],
        )?;
        conn.execute("DELETE FROM messages WHERE id = ?1", params![old])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn owed(kind: EventKind, uid: u32, value: i64) -> OwedEvent {
        OwedEvent {
            id: 0,
            rev: 1,
            message_id: Some(1),
            folder: "INBOX".to_string(),
            uidvalidity: 1,
            uid,
            kind,
            value: Some(value),
            target: None,
        }
    }

    #[test]
    fn flag_events_fold_into_one_change_per_uid_in_order() {
        let events = vec![
            owed(EventKind::Read, 5, 1),
            owed(EventKind::Flagged, 7, 1),
            owed(EventKind::Read, 5, 0),
            owed(EventKind::FlagColor, 7, 3),
        ];
        let folded = fold_flags(&events);
        assert_eq!(
            folded,
            vec![
                OwedFlags { uid: 5, read: Some(false), flagged: None, color: None },
                OwedFlags { uid: 7, read: None, flagged: Some(true), color: Some(3) },
            ]
        );
    }
}
