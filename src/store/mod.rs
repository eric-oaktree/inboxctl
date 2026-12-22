//! EmailStore — durable message storage on SQLite.
//!
//! `messages` is the hot table and holds only what a scan reads: promoted
//! headers and flags, nothing megabyte-sized. The bulk lives beside it, one
//! table per shape and all keyed by message id — `bodies` for the raw RFC
//! bytes, `message_text` for the text extracted from them, `headers` for the
//! raw header set, `attachments` for what parts a message carries.
//!
//! `bodies.raw` is the only copy of a message; everything else is derived
//! from it and can be rebuilt. Nothing derived is stored twice: attachment
//! payloads, in particular, stay base64 inside the raw message rather than
//! being unpacked into a column of their own.
//!
//! No dynamic SQL: every statement in this module is static.

use std::collections::HashSet;
use std::error::Error;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};

use crate::content::email::{MessageFlags, SpecialUse};
use crate::rules::rules_engine::eval::{MessageFacts, Outcome};
use crate::rules::rules_engine::{BodyNeeds, FactNeeds, FolderRanking, FolderSort, HeaderNeeds, SortKey};

mod account_events;
mod addresses;
mod attachments;
mod classify;
mod counts;
mod details;
mod events;
mod facts;
mod flags;
mod folders;
mod ingest;
mod listing;
mod moves;
mod notes;
mod outbox;
mod schema;
mod slow_queries;
mod sql;
mod stream;
mod sync_state;
mod tags;
mod threads;

pub use account_events::{AccountEventKind, OwedAccountEvent};
pub use classify::AppliedOutcomes;
pub use details::{MessageDetails, PendingEvent, SenderEntry, StoredCopy, TagOwner};
pub use events::{fold_flags, EventKind, OwedEvent, OwedFlags, EVENT_GRACE, EVENT_HORIZON};
pub use folders::{
    folder_is_archive, folder_is_drafts, folder_is_sent, folder_is_trash, TrashFolders,
    UnruledFolders,
};
pub(crate) use ingest::parse_address_list;
pub use outbox::{OutboxStatus, QueuedLetter};
pub use slow_queries::{SlowQuery, SLOW_QUERY};
pub use stream::{Bounds, ResidualNeeds, RowState, SqlQuery, StreamRow};
pub use tags::{parse_tag_specs, tag_specs_line};
pub use threads::message_id_tokens;

// What the sibling modules share; each reaches these through `use super::*`.
use classify::{enqueue_reclassify, folder_order_key};
use facts::row_to_facts;
use events::{
    absent_from_folder, overlay_flag_events, reconcile_flag_events, record_delete_event,
    record_flag_event, record_move_event, resolve_folder_report, seen_in_folder, server_identity,
    supersede_placeholder, FolderReport, Seen,
};
use flags::{flags_to_bits, now_millis, FLAG_COLOR_MASK, FLAG_COLOR_SHIFT};
use ingest::{name_attachments_from_content_type, record_inline_attachments};
use schema::migrate;
use sql::{fill_temp, for_chunks, placeholders};

/// Each message id with the account and folder holding it.
pub type MessageLocations = Vec<(i64, String, String)>;

/// Each message id with the tags added to it and the tags removed from it.
pub type ManualTagEdits = Vec<(i64, Vec<String>, Vec<String>)>;

/// A message ready for ingestion, parsed from raw header bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StoredSyncState {
    pub uidvalidity: u32,
    pub min_uid: u32,
    pub max_uid: u32,
}

#[derive(Debug)]
pub struct NewMessage {
    pub account: String,
    pub imap_folder: String,
    pub uidvalidity: u32,
    pub imap_uid: u32,
    pub rfc_message_id: Option<String>,
    pub date: i64,
    pub from_name: Option<String>,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub subject: String,
    pub in_reply_to: Option<String>,
    pub flags: MessageFlags,
    pub size_bytes: u64,
    /// All headers as (downcased name, raw name, unfolded decoded value).
    pub headers: Vec<(String, String, String)>,
    /// Full raw RFC 5322 message.
    pub body: Vec<u8>,
    /// Decoded text content of all `text/*` parts, for search and display.
    pub body_text: String,
    pub attachments: Vec<NewAttachment>,
}

#[derive(Debug)]
pub struct NewAttachment {
    pub mime_type: String,
    pub file_name: Option<String>,
    pub content_id: Option<String>,
    /// Decoded length. The bytes themselves are dropped as soon as they are
    /// measured — a sync batch would otherwise hold every attachment of
    /// every message in it at once, for a column nothing reads back.
    pub size_bytes: u64,
}

/// A stored message row as needed by list views.
#[derive(Debug)]
pub struct ListedRow {
    pub folder: String,
    pub has_attachment: bool,
    /// The reader's note on the message, drawn dimmed after its subject.
    pub note: Option<String>,
    pub id: i64,
    pub date: i64,
    pub from_name: Option<String>,
    pub from_addr: String,
    pub subject: String,
    pub unread: bool,
    pub flagged: bool,
    /// Which numbered flag the message carries (0 = a plain flag, or none).
    pub flag_color: u8,
    /// The conversation this message belongs to (`COALESCE(thread_id, id)`),
    /// so a threaded view groups rows without a second read. A message the
    /// thread rebuild has not reached yet is its own thread.
    pub thread_id: i64,
    /// The message this one replies to, when that message is in the store
    /// (0 when it is not) — the reply tree a threaded view indents by.
    pub parent_id: i64,
}

/// One message's contribution to the sidebar counts: the account it belongs
/// to and every folder path counting it.
#[derive(Clone, Debug)]
pub struct CountSite {
    pub account: String,
    pub paths: Vec<String>,
}

/// A full stored message as needed to display it — and to reply to it,
/// which needs a few things display does not: where the answer goes
/// ([`ShownMessage::reply_to`]), what thread it joins
/// ([`ShownMessage::message_id`], [`ShownMessage::references`]) and what a
/// forward carries along ([`ShownMessage::attachments`]).
#[derive(Debug)]
pub struct ShownMessage {
    pub id: i64,
    /// The account the message was synchronized from, and the server folder
    /// it is stored in — where the reader would find it on the server.
    /// `imap_folder` is `None` for a message that never came from one.
    pub account: String,
    pub imap_folder: Option<String>,
    pub date: i64,
    pub from_name: Option<String>,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub subject: String,
    pub tags: Vec<String>,
    pub body_text: Option<String>,
    /// Extracted from the raw MIME on load; `None` when the message has no
    /// `text/html` part.
    pub body_html: Option<String>,
    /// The `Reply-To` header, which a reply prefers over `From`.
    pub reply_to: Option<String>,
    /// This message's own `Message-ID`, and the chain it already carries —
    /// a reply's `In-Reply-To` and `References`.
    pub message_id: Option<String>,
    pub in_reply_to: Option<String>,
    pub references: Option<String>,
    /// Written but not sent: the message carries `\Draft`. It is what the
    /// reader may open in a composer again.
    pub draft: bool,
    /// What a forward takes with it. Metadata only: the bytes stay base64
    /// inside `bodies.raw`, where the send path decodes them from.
    pub attachments: Vec<AttachedFile>,
}

/// One attachment of a stored message, by name and size — enough to list
/// it on a forward without decoding the part it names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachedFile {
    pub file_name: String,
    pub mime_type: String,
    pub size_bytes: i64,
}

/// One address-book entry: harvested facts (name, seen range/count are
/// rebuilt by `reap_addresses`) plus user customization (`color` survives
/// reaping). More user-settable appearance fields will hang off this entry.
#[derive(Debug)]
pub struct AddressEntry {
    pub addr: String,
    pub name: Option<String>,
    /// User-chosen display color, `#rrggbb`.
    pub color: Option<String>,
    pub first_seen: i64,
    pub last_seen: i64,
    pub seen_count: u64,
    /// How often the user has chosen this address in a composer.
    pub picked_count: u64,
}

/// An address offered for completion: the string a field takes, the bare
/// address to credit when it is taken, and the two use records a frecency
/// ranking is made of — the messages the address appeared in, and the
/// times the user chose it from the list.
#[derive(Debug)]
pub struct AddressSuggestion {
    pub label: String,
    pub addr: String,
    pub seen_count: u64,
    pub last_seen: i64,
    pub picked_count: u64,
    pub last_picked: i64,
}

pub struct EmailStore {
    conn: Connection,
    /// Bumped whenever a write moves a placement or a folder row. Ranking
    /// reads the whole corpus, so it consults this and does nothing when
    /// the folders have not moved since it last ranked them.
    folder_epoch: u64,
    /// The epoch and the rankings the last [`EmailStore::rank_folders`]
    /// answered for.
    ranked_for: Option<(u64, u64)>,
    /// How long a message's state answers to the app alone after a mark.
    /// [`EVENT_GRACE`] everywhere except tests, which close the window to
    /// reach the behaviour on the far side of it.
    event_grace: Duration,
    /// How long a pushed event waits to be seen on the server before it is
    /// swept. [`EVENT_HORIZON`] everywhere except tests.
    event_horizon: Duration,
}

/// The store `--db` named, if it named one. Set once at startup, before any
/// worker thread exists, and read from all of them: every part of the
/// program that opens "the" store goes through [`EmailStore::default_path`],
/// so pointing that one function elsewhere moves the whole program to
/// another database.
static PATH_OVERRIDE: OnceLock<PathBuf> = OnceLock::new();

impl EmailStore {
    /// Directs every later `default_path` — and so every `open_default` and
    /// every read-only worker connection — at `path` instead of the XDG
    /// location. Answers `Err` with the winning path if a path was already
    /// chosen; call it once, from `main`, before starting any thread.
    pub fn set_default_path(path: impl Into<PathBuf>) -> Result<(), PathBuf> {
        match PATH_OVERRIDE.set(path.into()) {
            Ok(()) => Ok(()),
            // The rejected path is what `set` hands back; the caller wants
            // the one that won, which is what its message names.
            Err(_) => Err(PATH_OVERRIDE
                .get()
                .expect("a path is already stored, which is why the set failed")
                .clone()),
        }
    }

    /// The store this process uses: the path `set_default_path` chose, or
    /// `$XDG_DATA_HOME/inboxctl/mail.db`, falling back to `~/.local/share`.
    pub fn default_path() -> PathBuf {
        if let Some(path) = PATH_OVERRIDE.get() {
            return path.clone();
        }
        let base = match std::env::var_os("XDG_DATA_HOME") {
            Some(xdg) if !xdg.is_empty() => PathBuf::from(xdg),
            _ => dirs::home_dir()
                .unwrap_or_else(|| PathBuf::from("."))
                .join(".local/share"),
        };
        base.join("inboxctl").join("mail.db")
    }

    /// Opens (creating if needed) the store at [`Self::default_path`].
    pub fn open_default() -> Result<Self, Box<dyn Error>> {
        let dir = Self::default_path()
            .parent()
            .ok_or("store path has no parent directory")?
            .to_path_buf();
        std::fs::create_dir_all(&dir)?;
        Self::open(Self::default_path())
    }

    pub fn open(path: impl AsRef<Path>) -> Result<Self, Box<dyn Error>> {
        Self::open_rekeying(path, &crate::settings::config::legacy_account_names())
    }

    /// [`Self::open`] with the account numbering handed in rather than read
    /// from the config file, so the rename can be exercised on a store built
    /// for the purpose.
    pub fn open_rekeying(
        path: impl AsRef<Path>,
        account_ids: &[(i64, String)],
    ) -> Result<Self, Box<dyn Error>> {
        let conn = Connection::open(path)?;
        // Synchronization and UI actions use separate connections. Wait out a
        // concurrent writer rather than surfacing a transient SQLITE_BUSY.
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        let journal_mode: String =
            conn.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        if !journal_mode.eq_ignore_ascii_case("wal") {
            conn.pragma_update(None, "journal_mode", "WAL")?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")?;
        migrate(&conn, account_ids)?;
        slow_queries::watch(&conn);
        Ok(EmailStore { conn, folder_epoch: 0, ranked_for: None, event_grace: EVENT_GRACE, event_horizon: EVENT_HORIZON })
    }

    /// Opens an existing store for reading only. Read workers (search,
    /// collection, message bodies) never write, and a read-only connection
    /// can never be blocked behind or block a writer's schema migration.
    /// The store must already exist and be initialized by a writable open.
    pub fn open_read_only(path: impl AsRef<Path>) -> Result<Self, Box<dyn Error>> {
        let conn = Connection::open_with_flags(
            path,
            rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_secs(30))?;
        slow_queries::watch(&conn);
        Ok(EmailStore { conn, folder_epoch: 0, ranked_for: None, event_grace: EVENT_GRACE, event_horizon: EVENT_HORIZON })
    }

    /// Every write starts here. `BEGIN IMMEDIATE` takes the writer lock
    /// before the first statement, so a transaction that finds another
    /// connection writing waits in SQLite's busy handler for it to commit.
    /// A deferred transaction that had already read would be refused the
    /// upgrade at once instead: SQLite never waits on a lock upgrade, and
    /// the caller saw "database is locked" while the other writer was busy
    /// for milliseconds. The synchronization pass reported that and slept
    /// out its retry delay; the reader saw a mailbox that stopped filling.
    ///
    /// It is also where the slow query log is written: what the profile
    /// hook queued goes to `slow_queries` first, outside the transaction.
    fn write_transaction(&mut self) -> Result<rusqlite::Transaction<'_>, rusqlite::Error> {
        if let Err(error) = slow_queries::record(&self.conn) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_record_slow_queries(&error));
        }
        self.conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
    }

    /// Abandons the running statement whenever `abort` answers true.
    ///
    /// Read workers install this so a scan whose result is already destined
    /// for the bin — the user clicked another folder — stops immediately
    /// instead of finishing. The aborted statement fails with
    /// [`rusqlite::ErrorCode::OperationInterrupted`]; the caller recognizes
    /// that as "superseded", not as a failure worth reporting.
    pub fn abort_when<F>(&self, abort: F) -> Result<(), rusqlite::Error>
    where
        F: FnMut() -> bool + Send + 'static,
    {
        // Checked every few thousand VM steps: often enough to stop within
        // a frame, rarely enough to not show up in a scan's cost.
        self.conn.progress_handler(4_000, Some(abort))
    }

    /// Re-derives the full-text index from its content view and compares.
    /// The body text and the columns beside it live in different tables now,
    /// so a trigger that retired an entry against the wrong text would leave
    /// a corruption that ordinary searching hides; this is what catches it.
    pub fn integrity_check(&self) -> Result<(), Box<dyn Error>> {
        // `rank = 1` is what makes this compare the index against the content
        // view; without it FTS5 only checks the index against itself, which
        // an entry retired against the wrong text passes happily.
        self.conn.execute(
            "INSERT INTO messages_fts(messages_fts, rank) VALUES('integrity-check', 1)",
            [],
        )?;
        Ok(())
    }

    /// Throws the full-text index away and builds it again from its content
    /// view. Entries an older trigger set retired against the wrong text
    /// match words their messages do not hold; this is what drops them.
    /// Holds the write lock for the whole pass over the store.
    pub fn rebuild_search_index(&self) -> Result<(), Box<dyn Error>> {
        self.conn.execute("INSERT INTO messages_fts(messages_fts) VALUES('rebuild')", [])?;
        Ok(())
    }

    /// Narrows the grace window to `grace` for this connection. The window is
    /// [`EVENT_GRACE`] and nothing in the program changes it; tests close it
    /// to reach the behaviour on the far side without waiting.
    pub fn set_event_grace(&mut self, grace: Duration) {
        self.event_grace = grace;
    }

    /// Narrows the sweep horizon the same way, for tests.
    pub fn set_event_horizon(&mut self, horizon: Duration) {
        self.event_horizon = horizon;
    }

    /// The moment a mark has to predate for a server snapshot to be allowed
    /// an opinion about its message. Anything marked after it is still the
    /// reader's, whatever the server reports.
    fn settled_before(&self) -> i64 {
        now_millis() - self.event_grace.as_millis() as i64
    }

    pub fn message_count(&self) -> Result<u64, Box<dyn Error>> {
        let count: i64 =
            self.conn
                .query_row("SELECT COUNT(*) FROM messages", [], |row| row.get(0))?;
        Ok(count as u64)
    }

    /// The underlying connection (benchmarks and maintenance).
    pub fn raw_connection(&self) -> &Connection {
        &self.conn
    }
}
