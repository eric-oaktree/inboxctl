//! The slow query log (`o d S`): every statement that ran for
//! [`SLOW_QUERY`] or longer, in canonical form, with how often and how long.
//!
//! SQLite's profile hook reports each finished statement with its run time.
//! The hook gets no connection to write with, and fires on read-only worker
//! connections too, so it only queues what it saw; a writable connection
//! moves the queue into `slow_queries` at its next write transaction, and
//! the view does so before it reads.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::Duration;

use rusqlite::trace::{TraceEvent, TraceEventCodes};
use rusqlite::{params, Connection};

use super::*;

/// The run time from which a statement is logged.
pub const SLOW_QUERY: Duration = Duration::from_millis(200);

/// What the hook queues when nothing writes for a long while (the CLI, a
/// store opened read-only) stops growing at this many.
const QUEUE_LIMIT: usize = 1_000;

/// One slow run: the canonical statement, its run time and when it ended.
struct Run {
    sql: String,
    millis: i64,
    at: i64,
}

static QUEUE: Mutex<Vec<Run>> = Mutex::new(Vec::new());
/// Set while the queue holds anything, so a write transaction checks one
/// flag rather than taking the lock.
static QUEUED: AtomicBool = AtomicBool::new(false);

/// One canonical statement in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SlowQuery {
    pub sql: String,
    pub count: u64,
    pub total_millis: i64,
    pub max_millis: i64,
    /// Unix milliseconds.
    pub first_seen: i64,
    pub last_seen: i64,
}

/// Installs the profile hook on `conn`.
pub(super) fn watch(conn: &Connection) {
    conn.trace_v2(TraceEventCodes::SQLITE_TRACE_PROFILE, Some(profiled));
}

fn profiled(event: TraceEvent<'_>) {
    if let TraceEvent::Profile(stmt, elapsed) = event
        && elapsed >= SLOW_QUERY
    {
        queue(canonical(&stmt.sql()), elapsed);
    }
}

fn queue(sql: String, elapsed: Duration) {
    #[cfg(test)]
    tests::SEEN.with(|seen| seen.borrow_mut().push(sql.clone()));
    let Ok(mut queue) = QUEUE.lock() else { return };
    if queue.len() >= QUEUE_LIMIT {
        return;
    }
    queue.push(Run { sql, millis: elapsed.as_millis() as i64, at: now_millis() });
    QUEUED.store(true, Ordering::Release);
}

/// Moves what the hook queued into `slow_queries`. Runs outside any
/// transaction of the caller's: the hook may fire inside one that rolls back.
pub(super) fn record(conn: &Connection) -> rusqlite::Result<()> {
    if !QUEUED.load(Ordering::Acquire) {
        return Ok(());
    }
    let runs = match QUEUE.lock() {
        Ok(mut queue) => {
            QUEUED.store(false, Ordering::Release);
            std::mem::take(&mut *queue)
        }
        Err(_) => return Ok(()),
    };
    record_runs(conn, runs)
}

fn record_runs(conn: &Connection, runs: Vec<Run>) -> rusqlite::Result<()> {
    let mut upsert = conn.prepare_cached(
        "INSERT INTO slow_queries (sql, count, total_ms, max_ms, first_seen, last_seen)
         VALUES (?1, 1, ?2, ?2, ?3, ?3)
         ON CONFLICT(sql) DO UPDATE SET
             count = count + 1,
             total_ms = total_ms + excluded.total_ms,
             max_ms = MAX(max_ms, excluded.max_ms),
             last_seen = MAX(last_seen, excluded.last_seen)",
    )?;
    for run in runs {
        upsert.execute(params![run.sql, run.millis, run.at])?;
    }
    Ok(())
}

impl EmailStore {
    /// The slow query log, the statements that cost the most in all first.
    pub fn slow_queries(&self) -> Result<Vec<SlowQuery>, Box<dyn Error>> {
        record(&self.conn)?;
        let mut stmt = self.conn.prepare(
            "SELECT sql, count, total_ms, max_ms, first_seen, last_seen
             FROM slow_queries ORDER BY total_ms DESC, sql",
        )?;
        let rows = stmt.query_map([], |row| {
            Ok(SlowQuery {
                sql: row.get(0)?,
                count: row.get::<_, i64>(1)? as u64,
                total_millis: row.get(2)?,
                max_millis: row.get(3)?,
                first_seen: row.get(4)?,
                last_seen: row.get(5)?,
            })
        })?;
        Ok(rows.collect::<Result<_, _>>()?)
    }
}

/// A statement with everything that varies between runs of the same code
/// taken out, so those runs share one log entry: comments go, whitespace
/// shrinks to single spaces, every literal and parameter becomes `?`, and an
/// `IN (?, ?, …)` list of any length becomes `IN (?...)`.
pub fn canonical(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut chars = sql.chars().peekable();
    let mut space = false;
    let push = |out: &mut String, space: &mut bool, text: &str| {
        if *space && !out.is_empty() {
            out.push(' ');
        }
        *space = false;
        out.push_str(text);
    };
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => space = true,
            '-' if chars.peek() == Some(&'-') => {
                while chars.next_if(|&next| next != '\n').is_some() {}
                space = true;
            }
            '/' if chars.peek() == Some(&'*') => {
                chars.next();
                let mut last = ' ';
                for next in chars.by_ref() {
                    if last == '*' && next == '/' {
                        break;
                    }
                    last = next;
                }
                space = true;
            }
            '\'' => {
                skip_quoted(&mut chars, '\'');
                push(&mut out, &mut space, "?");
            }
            'x' | 'X' if chars.peek() == Some(&'\'') && !ends_word(&out, space) => {
                chars.next();
                skip_quoted(&mut chars, '\'');
                push(&mut out, &mut space, "?");
            }
            '"' | '`' | '[' => {
                let close = if c == '[' { ']' } else { c };
                let mut quoted = String::from(c);
                for next in chars.by_ref() {
                    quoted.push(next);
                    if next == close {
                        break;
                    }
                }
                push(&mut out, &mut space, &quoted);
            }
            '?' => {
                while chars.next_if(char::is_ascii_digit).is_some() {}
                push(&mut out, &mut space, "?");
            }
            ':' | '@' | '$' if chars.peek().is_some_and(|&next| is_word(next)) => {
                while chars.next_if(|&next| is_word(next)).is_some() {}
                push(&mut out, &mut space, "?");
            }
            c if c.is_ascii_digit() && !ends_word(&out, space) => {
                while chars.next_if(|&next| is_word(next) || next == '.').is_some() {}
                push(&mut out, &mut space, "?");
            }
            ';' => space = true,
            c => {
                let mut buf = [0; 4];
                push(&mut out, &mut space, c.encode_utf8(&mut buf));
            }
        }
    }
    fold_lists(&out)
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// The next character continues a word already written: `t1`, `x'…'` in
/// `max'…'`.
fn ends_word(out: &str, space: bool) -> bool {
    !space && out.chars().next_back().is_some_and(is_word)
}

/// Skips a quoted literal whose opening quote was read. A doubled quote is
/// an escaped one.
fn skip_quoted(chars: &mut std::iter::Peekable<std::str::Chars<'_>>, quote: char) {
    while let Some(next) = chars.next() {
        if next == quote {
            if chars.peek() == Some(&quote) {
                chars.next();
            } else {
                return;
            }
        }
    }
}

/// `(?)`, `(?,?)`, `(?, ?, ?)` … all become `(?...)`.
fn fold_lists(sql: &str) -> String {
    let mut out = String::with_capacity(sql.len());
    let mut rest = sql;
    while let Some(open) = rest.find('(') {
        out.push_str(&rest[..=open]);
        rest = &rest[open + 1..];
        let list = rest.find(')').map(|close| &rest[..close]);
        let only_slots = list.is_some_and(|list| {
            list.split(',').filter(|slot| slot.trim() == "?").count() > 1
                && list.split(',').all(|slot| slot.trim() == "?")
        });
        if only_slots {
            let close = list.map_or(0, str::len);
            out.push_str("?...");
            rest = &rest[close..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_and_comments_do_not_split_a_statement() {
        let one = canonical("SELECT id\n    FROM messages -- the hot table\n   WHERE id = ?1;");
        let two = canonical("SELECT id /* ids only */ FROM messages WHERE id = ?");
        assert_eq!(one, two);
        assert_eq!(one, "SELECT id FROM messages WHERE id = ?");
    }

    #[test]
    fn literals_and_named_parameters_become_slots() {
        assert_eq!(
            canonical("SELECT * FROM t WHERE a = 'it''s' AND b = 42 AND c = 1.5e3 AND d = :name AND e = X'00ff'"),
            "SELECT * FROM t WHERE a = ? AND b = ? AND c = ? AND d = ? AND e = ?"
        );
    }

    #[test]
    fn identifiers_keep_their_digits_and_quotes() {
        assert_eq!(
            canonical("SELECT t1.c2, \"col 3\", max(x) FROM t1"),
            "SELECT t1.c2, \"col 3\", max(x) FROM t1"
        );
    }

    #[test]
    fn in_lists_of_any_length_share_an_entry() {
        let short = canonical(&format!("SELECT id FROM m WHERE id IN ({})", placeholders(3)));
        let long = canonical(&format!("SELECT id FROM m WHERE id IN ({})", placeholders(900)));
        assert_eq!(short, long);
        assert_eq!(short, "SELECT id FROM m WHERE id IN (?...)");
        assert_eq!(canonical("SELECT count(?) FROM m"), "SELECT count(?) FROM m");
    }

    fn temp_store(name: &str) -> EmailStore {
        let path = std::env::temp_dir().join(format!(
            "inboxctl-slow-queries-{}-{}.db",
            std::process::id(),
            name
        ));
        let _ = std::fs::remove_file(&path);
        EmailStore::open(&path).expect("open temp store")
    }

    fn run(sql: &str, millis: i64, at: i64) -> Run {
        Run { sql: canonical(sql), millis, at }
    }

    #[test]
    fn repeated_slow_runs_fold_into_one_entry() {
        let store = temp_store("fold");
        let runs = vec![
            run("SELECT 1 FROM messages WHERE id = 7", 250, 1_000),
            run("SELECT 1 FROM messages\n WHERE id = 8", 400, 3_000),
            run("SELECT 1 FROM folders", 300, 2_000),
        ];
        record_runs(store.raw_connection(), runs).unwrap();
        let logged = store.slow_queries().unwrap();
        let entry = logged
            .iter()
            .find(|entry| entry.sql == "SELECT ? FROM messages WHERE id = ?")
            .expect("both runs logged under one statement");
        assert_eq!(entry.count, 2);
        assert_eq!(entry.total_millis, 650);
        assert_eq!(entry.max_millis, 400);
        assert_eq!((entry.first_seen, entry.last_seen), (1_000, 3_000));
        assert_eq!(logged.len(), 2);
        assert_eq!(logged[0], *entry, "the costliest statement comes first");
    }

    #[test]
    fn the_hook_reports_a_slow_statement_and_not_a_fast_one() {
        let store = temp_store("hook");
        let conn = store.raw_connection();
        SEEN.with(|seen| seen.borrow_mut().clear());
        // A recursive count, grown until it takes longer than the threshold
        // on the machine running the tests. Every size shares one canonical
        // statement.
        let slow = |rows: u64| {
            format!(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < {rows}) \
                 SELECT count(*) FROM n"
            )
        };
        let mut rows = 1_000_000;
        loop {
            let started = std::time::Instant::now();
            conn.query_row(&slow(rows), [], |row| row.get::<_, i64>(0)).unwrap();
            if started.elapsed() >= SLOW_QUERY + Duration::from_millis(50) {
                break;
            }
            rows *= 2;
        }
        conn.query_row("SELECT 2 + 2", [], |row| row.get::<_, i64>(0)).unwrap();
        let seen = SEEN.with(|seen| seen.borrow().clone());
        assert!(seen.contains(&canonical(&slow(rows))), "{seen:?}");
        assert!(!seen.contains(&canonical("SELECT 2 + 2")), "{seen:?}");
    }

    thread_local! {
        /// What the hook queued on this thread. The queue itself is
        /// process-wide, and another test's store may move it first.
        pub(super) static SEEN: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
    }
}
