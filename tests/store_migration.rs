//! Opening a store written by an older version must carry it forward: the
//! inline body text moves to `message_text`, superseded indexes are replaced
//! rather than merely dropped, and the full-text index comes back rebuilt
//! against the new layout.

use rusqlite::Connection;

use inboxctl::store::EmailStore;

/// The schema as it stood before the text was split out: body text inline on
/// `messages`, narrow date indexes, a header index without `message_id`, and
/// a full-text index reading `messages` directly.
const OLD_SCHEMA: &str = "
CREATE TABLE messages (
    id              INTEGER PRIMARY KEY,
    account         TEXT NOT NULL COLLATE NOCASE,
    imap_uid        INTEGER,
    imap_folder     TEXT,
    uidvalidity     INTEGER,
    rfc_message_id  TEXT,
    date            INTEGER NOT NULL,
    from_name       TEXT,
    from_addr       TEXT NOT NULL,
    to_addrs        TEXT NOT NULL DEFAULT '',
    cc_addrs        TEXT NOT NULL DEFAULT '',
    subject         TEXT NOT NULL DEFAULT '',
    in_reply_to     TEXT,
    flags           INTEGER NOT NULL DEFAULT 0,
    size_bytes      INTEGER NOT NULL DEFAULT 0,
    body_text       TEXT,
    thread_id       INTEGER
);
CREATE TABLE bodies (
    message_id  INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
    raw         BLOB NOT NULL
);
CREATE TABLE headers (
    message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    name        TEXT NOT NULL,
    raw_name    TEXT NOT NULL,
    value       TEXT NOT NULL
);
CREATE UNIQUE INDEX idx_messages_sync
    ON messages(account, imap_folder, uidvalidity, imap_uid);
CREATE INDEX idx_messages_date ON messages(date);
CREATE INDEX idx_messages_account_date ON messages(account, date DESC);
CREATE INDEX idx_messages_folder_date ON messages(account, imap_folder, date DESC);
CREATE TABLE attachments (
    id          INTEGER PRIMARY KEY,
    message_id  INTEGER NOT NULL REFERENCES messages(id) ON DELETE CASCADE,
    mime_type   TEXT NOT NULL,
    file_name   TEXT,
    content_id  TEXT,
    size_bytes  INTEGER NOT NULL,
    content     BLOB NOT NULL
);
CREATE INDEX idx_attachments_msg ON attachments(message_id);
CREATE INDEX idx_headers_msg  ON headers(message_id);
CREATE INDEX idx_headers_name ON headers(name, value);
CREATE VIRTUAL TABLE messages_fts USING fts5(
    from_name, from_addr, subject, body_text,
    content='messages', content_rowid='id',
    tokenize=\"unicode61 remove_diacritics 0 tokenchars '_-'\"
);
INSERT INTO messages
    (id, account, imap_folder, uidvalidity, imap_uid, rfc_message_id, date,
     from_name, from_addr, to_addrs, cc_addrs, subject, flags, size_bytes, body_text)
VALUES
    (1, 'Personal', 'INBOX', 7, 1, '<1@test>', 1760000001, NULL, 'sender@example.com',
     'me@example.com', '', 'First', 0, 1000, 'kangaroo grazing quietly'),
    (2, 'Personal', 'INBOX', 7, 2, '<2@test>', 1760000002, NULL, 'sender@example.com',
     'me@example.com', '', 'Second', 0, 1000, 'walrus basking loudly');
INSERT INTO headers (message_id, name, raw_name, value)
    VALUES (1, 'subject', 'Subject', 'First'), (2, 'subject', 'Subject', 'Second');
INSERT INTO attachments (message_id, mime_type, file_name, content_id, size_bytes, content)
    VALUES (1, 'application/pdf', 'invoice.pdf', NULL, 3, x'010203');
INSERT INTO messages_fts(messages_fts) VALUES('rebuild');
";

fn old_store(name: &str) -> std::path::PathBuf {
    let path =
        std::env::temp_dir().join(format!("inboxctl-mig-{}-{}.db", std::process::id(), name));
    let _ = std::fs::remove_file(&path);
    let conn = Connection::open(&path).expect("create old store");
    conn.execute_batch(OLD_SCHEMA).expect("write old schema");
    drop(conn);
    path
}

fn index_names(path: &std::path::Path) -> Vec<String> {
    let conn = Connection::open(path).expect("reopen");
    let mut stmt = conn
        .prepare("SELECT name FROM sqlite_master WHERE type = 'index' ORDER BY name")
        .unwrap();
    
    stmt
        .query_map([], |row| row.get::<_, String>(0))
        .unwrap()
        .collect::<Result<Vec<_>, _>>()
        .unwrap()
}

#[test]
fn migrating_moves_the_text_and_keeps_it_searchable() {
    let path = old_store("text");
    let store = EmailStore::open(&path).expect("migrate");

    let hits: Vec<i64> = store
        .search("kangaroo", 10)
        .expect("search")
        .into_iter()
        .map(|row| row.id)
        .collect();
    assert_eq!(hits, vec![1], "text carried over stays findable");
    assert_eq!(
        store.get_message(2).expect("read").expect("present").body_text.as_deref(),
        Some("walrus basking loudly"),
        "the reader gets the text from its new home"
    );
    store.integrity_check().expect("index matches the migrated content");
}

#[test]
fn migrating_leaves_the_text_column_behind() {
    let path = old_store("column");
    drop(EmailStore::open(&path).expect("migrate"));

    let conn = Connection::open(&path).unwrap();
    let inline: bool = conn
        .query_row(
            "SELECT COUNT(*) > 0 FROM pragma_table_info('messages') WHERE name = 'body_text'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert!(!inline, "the hot table no longer carries the text");
    let moved: i64 =
        conn.query_row("SELECT COUNT(*) FROM message_text", [], |row| row.get(0)).unwrap();
    assert_eq!(moved, 2, "every message's text moved, none dropped");
}

/// A superseded index must be *replaced*, not merely dropped. `CREATE INDEX
/// IF NOT EXISTS` runs before the migration's `DROP`, so a replacement that
/// reuses the old name is skipped on the way in and then deleted on the way
/// out, leaving the access path unindexed.
#[test]
fn migrating_replaces_every_superseded_index() {
    let path = old_store("indexes");
    drop(EmailStore::open(&path).expect("migrate"));

    let names = index_names(&path);
    for gone in ["idx_messages_date", "idx_messages_account_date", "idx_messages_folder_date"] {
        assert!(!names.contains(&gone.to_string()), "{gone} should have been superseded");
    }
    assert!(
        !names.contains(&"idx_headers_name".to_string()),
        "the valueless header index should have been superseded"
    );
    for wanted in [
        "idx_messages_list_date",
        "idx_messages_list_account",
        "idx_messages_list_folder",
        "idx_headers_by_name",
        "idx_headers_msg",
        "idx_messages_sync",
        "idx_messages_thread",
    ] {
        assert!(names.contains(&wanted.to_string()), "{wanted} is missing after migration: {names:?}");
    }
}

#[test]
fn migrating_twice_changes_nothing_further() {
    let path = old_store("idempotent");
    drop(EmailStore::open(&path).expect("first open"));
    let first = index_names(&path);

    let store = EmailStore::open(&path).expect("second open");
    assert_eq!(index_names(&path), first, "a settled store is left alone");
    assert_eq!(
        store.search("walrus", 10).expect("search").len(),
        1,
        "and stays searchable"
    );
    store.integrity_check().expect("index still matches");
}

/// Running an older build against a migrated store puts `messages.body_text`
/// back (its own migration adds the column on open). Upgrading again then
/// re-runs the split against a store that already carries the *current*
/// triggers — so the split has to retire those too, or they outlive the
/// index they write to and the next write fails on them.
#[test]
fn migrating_after_a_downgrade_leaves_no_orphaned_triggers() {
    let path = old_store("downgrade");
    drop(EmailStore::open(&path).expect("migrate forward"));

    // What the older build does to it.
    let conn = Connection::open(&path).expect("reopen");
    conn.execute("ALTER TABLE messages ADD COLUMN body_text TEXT", []).expect("re-add column");
    drop(conn);

    let store = EmailStore::open(&path).expect("migrate forward again");
    assert_eq!(
        store.search("kangaroo", 10).expect("search").len(),
        1,
        "the text survives the round trip"
    );
    store.integrity_check().expect("index matches");

    let conn = Connection::open(&path).expect("reopen");
    let orphans: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master
             WHERE type = 'trigger' AND sql LIKE '%messages_fts%'
               AND NOT EXISTS (SELECT 1 FROM sqlite_master
                               WHERE type = 'table' AND name = 'messages_fts')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(orphans, 0, "no trigger outlives the index it writes to");
}

/// The attachment payloads were a second copy of bytes `bodies.raw` already
/// holds. Migrating drops the column but must keep the metadata beside it —
/// that is what lists attachments and answers `has:attachment`.
#[test]
fn migrating_drops_attachment_payloads_and_keeps_their_metadata() {
    let path = old_store("attachments");
    drop(EmailStore::open(&path).expect("migrate"));

    let conn = Connection::open(&path).expect("reopen");
    let columns: Vec<String> = {
        let mut stmt =
            conn.prepare("SELECT name FROM pragma_table_info('attachments')").unwrap();
        stmt.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    };
    assert!(!columns.contains(&"content".to_string()), "payload column dropped: {columns:?}");

    let (mime, name, size): (String, Option<String>, i64) = conn
        .query_row("SELECT mime_type, file_name, size_bytes FROM attachments", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .expect("the attachment row survives");
    assert_eq!(mime, "application/pdf");
    assert_eq!(name.as_deref(), Some("invoice.pdf"));
    assert_eq!(size, 3, "the recorded size outlives the bytes");
}

/// A store keyed by numbers is rekeyed by the names the config file gave
/// those numbers, and its mail stays put — the numbers are only a name the
/// config can still translate, not a reason to refetch a mailbox.
#[test]
fn a_store_keyed_by_account_number_is_rekeyed_by_name() {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-mig-{}-account-ids.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let conn = Connection::open(&path).expect("create numbered store");
        conn.execute_batch(
            "CREATE TABLE messages (
                 id              INTEGER PRIMARY KEY,
                 account_id      INTEGER NOT NULL,
                 imap_uid        INTEGER,
                 imap_folder     TEXT,
                 uidvalidity     INTEGER,
                 rfc_message_id  TEXT,
                 date            INTEGER NOT NULL,
                 from_name       TEXT,
                 from_addr       TEXT NOT NULL,
                 to_addrs        TEXT NOT NULL DEFAULT '',
                 cc_addrs        TEXT NOT NULL DEFAULT '',
                 subject         TEXT NOT NULL DEFAULT '',
                 in_reply_to     TEXT,
                 flags           INTEGER NOT NULL DEFAULT 0,
                 size_bytes      INTEGER NOT NULL DEFAULT 0
             );
             INSERT INTO messages (id, account_id, imap_folder, date, from_addr, subject)
                 VALUES (1, 1, 'INBOX', 1760000001, 'sender@example.com', 'Kept'),
                        (2, 9, 'INBOX', 1760000002, 'sender@example.com', 'Orphan');
             CREATE TABLE imap_folders (
                 account_id  INTEGER NOT NULL,
                 path        TEXT NOT NULL,
                 PRIMARY KEY(account_id, path)
             );
             INSERT INTO imap_folders (account_id, path) VALUES (1, 'INBOX');",
        )
        .expect("write numbered schema");
    }

    drop(
        EmailStore::open_rekeying(&path, &[(1, "Personal".to_string())])
            .expect("open and migrate"),
    );

    let conn = Connection::open(&path).expect("reopen");
    assert_eq!(
        conn.query_row("SELECT account FROM messages WHERE id = 1", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "Personal",
        "the number the config named is now that name"
    );
    // Account 9 is in no config, so nothing can say what it was called.
    assert_eq!(
        conn.query_row("SELECT account FROM messages WHERE id = 2", [], |row| row
            .get::<_, String>(0))
            .unwrap(),
        "9"
    );
    assert_eq!(
        conn.query_row("SELECT account FROM imap_folders", [], |row| row.get::<_, String>(0))
            .unwrap(),
        "Personal",
        "every account-keyed table is rekeyed, not just the messages"
    );
    // The rebuilt column carries the shape the current schema declares, so a
    // migrated store compares account names the way a fresh one does.
    assert_eq!(
        conn.query_row(
            "SELECT COUNT(*) FROM messages WHERE account = 'personal'",
            [],
            |row| row.get::<_, i64>(0)
        )
        .unwrap(),
        1,
        "the rebuilt column compares case-insensitively"
    );
}

/// A store written before folder roles existed carries an `imap_folders`
/// table with no room for one. Opening it must make room, so the next sync
/// can record what the server declares.
#[test]
fn a_folder_table_without_roles_gains_one() {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-mig-{}-roles.db", std::process::id()));
    let _ = std::fs::remove_file(&path);
    {
        let conn = Connection::open(&path).expect("create old store");
        conn.execute_batch(
            "CREATE TABLE imap_folders (
                 account  TEXT NOT NULL COLLATE NOCASE,
                 path     TEXT NOT NULL,
                 synced   INTEGER NOT NULL DEFAULT 1,
                 hidden   INTEGER NOT NULL DEFAULT 0,
                 PRIMARY KEY(account, path)
             );
             INSERT INTO imap_folders (account, path) VALUES ('1', 'Kosz');",
        )
        .expect("write roleless schema");
    }

    let mut store = EmailStore::open(&path).expect("open and migrate");
    assert_eq!(store.trash_folder("1").unwrap(), None, "no name and no role says trash");

    store
        .replace_imap_folders_with_roles(
            "1",
            &["Kosz".into()],
            &[],
            &[],
            &[("Kosz".into(), inboxctl::content::email::SpecialUse::Trash)],
        )
        .expect("record what the server declared");
    assert_eq!(store.trash_folder("1").unwrap().as_deref(), Some("Kosz"));
}

/// A store that queued flags, moves and deletes in three tables of their
/// own: the open rows fold into the event log with their standing kept —
/// what was pushed stays pushed, a flag on the local copy of a move takes
/// the move's identity — and the tables go.
#[test]
fn migrating_folds_the_old_queues_into_the_event_log() {
    use inboxctl::store::EventKind;

    let path = old_store("queues");
    {
        let conn = Connection::open(&path).expect("reopen old store");
        conn.execute_batch(
            "UPDATE messages SET imap_uid = NULL, uidvalidity = NULL, imap_folder = 'Archive' WHERE id = 2;
             CREATE TABLE pending_flags (
                 message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
                 read INTEGER, flagged INTEGER, flag_color INTEGER,
                 rev INTEGER NOT NULL DEFAULT 1, pushed_rev INTEGER NOT NULL DEFAULT 0,
                 disputes INTEGER NOT NULL DEFAULT 0, touched_at INTEGER NOT NULL DEFAULT 0);
             INSERT INTO pending_flags (message_id, read, flagged, rev, pushed_rev, touched_at)
             VALUES (1, 1, NULL, 3, 3, 1700000000000), (2, NULL, 1, 1, 0, 1700000001000);
             CREATE TABLE pending_moves (
                 message_id INTEGER PRIMARY KEY REFERENCES messages(id) ON DELETE CASCADE,
                 old_folder TEXT NOT NULL, uidvalidity INTEGER NOT NULL, uid INTEGER NOT NULL,
                 target_folder TEXT NOT NULL);
             INSERT INTO pending_moves VALUES (2, 'INBOX', 7, 43, 'Archive');
             CREATE TABLE pending_deletes (
                 account TEXT NOT NULL COLLATE NOCASE, folder TEXT NOT NULL,
                 uidvalidity INTEGER NOT NULL, uid INTEGER NOT NULL,
                 PRIMARY KEY(account, folder, uidvalidity, uid));
             INSERT INTO pending_deletes VALUES ('Personal', 'INBOX', 7, 44);",
        )
        .expect("queue the old way");
    }

    let store = EmailStore::open(&path).expect("migrate");
    let owed = store.owed_events("Personal").expect("read the log");
    type Row<'a> = (EventKind, Option<i64>, &'a str, u32, Option<i64>, Option<&'a str>);
    let summary: Vec<Row> = owed
        .iter()
        .map(|event| (event.kind, event.message_id, event.folder.as_str(), event.uid, event.value, event.target.as_deref()))
        .collect();
    assert_eq!(
        summary,
        [
            // The pushed read on message 1 owes nothing and is not listed.
            (EventKind::Flagged, Some(2), "INBOX", 43, Some(1), None),
            (EventKind::Move, Some(2), "INBOX", 43, None, Some("Archive")),
            (EventKind::Delete, None, "INBOX", 44, None, None),
        ]
    );
    let pushed_read = store.events_of(1).expect("read the log");
    assert_eq!(pushed_read.len(), 1);
    assert_eq!((pushed_read[0].kind, pushed_read[0].rev), (EventKind::Read, 3));

    let conn = Connection::open(&path).expect("reopen");
    let leftovers: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name LIKE 'pending_%'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(leftovers, 0, "the old queues are gone");
}
