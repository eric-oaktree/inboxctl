//! The text of the Slow query log window (`o d S`): each logged statement
//! under a line of how often and how long it ran.

use crate::labels::slow_queries as lb;
use crate::store::{SlowQuery, SLOW_QUERY};

pub fn text(entries: &[SlowQuery]) -> String {
    let threshold = SLOW_QUERY.as_millis();
    if entries.is_empty() {
        return lb::empty(threshold);
    }
    let mut out = lb::heading(threshold);
    for entry in entries {
        let average = entry.total_millis / entry.count.max(1) as i64;
        out.push_str("\n\n");
        out.push_str(&lb::summary(entry.total_millis, entry.count, entry.max_millis, average, &time(entry.last_seen)));
        out.push('\n');
        out.push_str(&entry.sql);
    }
    out.push('\n');
    out
}

fn time(millis: i64) -> String {
    match chrono::DateTime::from_timestamp_millis(millis) {
        Some(utc) => utc.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string(),
        None => millis.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(sql: &str, count: u64, total_millis: i64) -> SlowQuery {
        SlowQuery { sql: sql.into(), count, total_millis, max_millis: total_millis, first_seen: 0, last_seen: 0 }
    }

    #[test]
    fn every_statement_is_shown_in_the_order_given() {
        let shown = text(&[entry("SELECT b", 2, 900), entry("SELECT a", 1, 300)]);
        let b = shown.find("SELECT b").expect("first statement shown");
        let a = shown.find("SELECT a").expect("second statement shown");
        assert!(b < a);
    }

    #[test]
    fn the_average_divides_the_total_by_the_runs() {
        let shown = text(&[entry("SELECT a", 4, 1_000)]);
        assert!(shown.contains("250"), "{shown}");
    }
}
