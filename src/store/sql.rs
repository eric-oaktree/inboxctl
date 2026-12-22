//! The few pieces of SQL plumbing the store modules share: placeholder
//! lists, chunked `IN (…)` reads and temp-table fills.

use rusqlite::{Connection, ToSql};

/// `n` positional placeholders for an `IN (…)` list: `?,?,?`.
pub(super) fn placeholders(n: usize) -> String {
    let mut out = String::with_capacity(n * 2);
    for i in 0..n {
        if i > 0 {
            out.push(',');
        }
        out.push('?');
    }
    out
}

/// Hands `items` to `each` at most `size` at a time, along with the
/// placeholder list that binds one chunk. Every id in an `IN (…)` list is a
/// bound parameter and SQLite caps how many one statement may carry; `size`
/// is what keeps a caller under that cap, counting every time it binds the
/// chunk. The placeholder list is built once per chunk length, so a long
/// walk pays for it twice at most.
pub(super) fn for_chunks<T, E>(
    items: &[T],
    size: usize,
    mut each: impl FnMut(&[T], &str) -> Result<(), E>,
) -> Result<(), E> {
    let mut slots = String::new();
    let mut slots_for = 0;
    for chunk in items.chunks(size) {
        if chunk.len() != slots_for {
            slots = placeholders(chunk.len());
            slots_for = chunk.len();
        }
        each(chunk, &slots)?;
    }
    Ok(())
}

/// Empties a connection-local temp table and fills it with `values`.
/// `create` is the batch that declares the table and deletes what an earlier
/// fill left in it; `insert` is the one-parameter statement that adds a row.
/// Both are static text, so the insert stays in the statement cache.
pub(super) fn fill_temp<T: ToSql>(
    conn: &Connection,
    create: &str,
    insert: &str,
    values: impl IntoIterator<Item = T>,
) -> rusqlite::Result<()> {
    conn.execute_batch(create)?;
    let mut insert = conn.prepare_cached(insert)?;
    for value in values {
        insert.execute([value])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placeholders_bind_one_parameter_each() {
        assert_eq!(placeholders(0), "");
        assert_eq!(placeholders(1), "?");
        assert_eq!(placeholders(3), "?,?,?");
    }

    #[test]
    fn placeholders_form_a_statement_sqlite_accepts() {
        let conn = Connection::open_in_memory().unwrap();
        let sql = format!("SELECT 1 WHERE 2 IN ({})", placeholders(3));
        let hit: i64 =
            conn.query_row(&sql, [1, 2, 3], |row| row.get(0)).expect("three slots, three values");
        assert_eq!(hit, 1);
    }

    #[test]
    fn chunks_cover_every_item_once_in_order() {
        let items: Vec<i64> = (0..11).collect();
        let mut seen = Vec::new();
        let mut sizes = Vec::new();
        for_chunks(&items, 4, |chunk, slots| {
            assert_eq!(slots.matches('?').count(), chunk.len());
            sizes.push(chunk.len());
            seen.extend_from_slice(chunk);
            Ok::<(), ()>(())
        })
        .unwrap();
        assert_eq!(seen, items);
        assert_eq!(sizes, [4, 4, 3]);
    }

    #[test]
    fn chunks_of_nothing_never_call_back() {
        let mut calls = 0;
        for_chunks(&[] as &[i64], 4, |_, _| {
            calls += 1;
            Ok::<(), ()>(())
        })
        .unwrap();
        assert_eq!(calls, 0);
    }

    #[test]
    fn chunk_walk_stops_at_the_first_error() {
        let items: Vec<i64> = (0..10).collect();
        let mut calls = 0;
        let result = for_chunks(&items, 2, |_, _| {
            calls += 1;
            if calls == 2 { Err("stop") } else { Ok(()) }
        });
        assert_eq!(result, Err("stop"));
        assert_eq!(calls, 2);
    }

    fn temp_ids(conn: &Connection) -> Vec<i64> {
        let mut stmt = conn.prepare("SELECT id FROM picked ORDER BY id").unwrap();
        stmt.query_map([], |row| row.get(0)).unwrap().collect::<Result<_, _>>().unwrap()
    }

    const CREATE: &str = "CREATE TEMP TABLE IF NOT EXISTS picked (id INTEGER PRIMARY KEY);
                          DELETE FROM picked;";
    const INSERT: &str = "INSERT OR IGNORE INTO picked (id) VALUES (?1)";

    #[test]
    fn fill_temp_replaces_what_an_earlier_fill_left() {
        let conn = Connection::open_in_memory().unwrap();
        fill_temp(&conn, CREATE, INSERT, [1i64, 2, 3]).unwrap();
        fill_temp(&conn, CREATE, INSERT, [7i64, 5, 7]).unwrap();
        assert_eq!(temp_ids(&conn), [5, 7]);
    }

    #[test]
    fn fill_temp_with_nothing_leaves_an_empty_table() {
        let conn = Connection::open_in_memory().unwrap();
        fill_temp(&conn, CREATE, INSERT, [4i64]).unwrap();
        fill_temp(&conn, CREATE, INSERT, std::iter::empty::<i64>()).unwrap();
        assert!(temp_ids(&conn).is_empty());
    }
}
