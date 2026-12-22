//! Performance bounds for the interactive paths: folder switching and
//! search. Budget: <50 ms is the goal, <100 ms the hard limit.
//!
//! The store is a scaled-down synthetic mailbox (see `bench_support`). The
//! test is ignored by default: a wall-clock budget says nothing on a machine
//! that is running other jobs, and a debug build misses every budget anyway.
//! Ask for it by name, on an idle machine:
//!
//!     cargo test --release --test perf -- --ignored --nocapture
//!
//! Timings are printed so regressions are visible before they assert.

use std::time::Instant;

use inboxctl::bench_support::populate;
use inboxctl::store::EmailStore;

const SCALE: f64 = 0.2; // ~14k messages
const BODY_KB: usize = 2; // ~29 MB of text
const WARMUP: usize = 2;
const RUNS: usize = 8;

fn store() -> EmailStore {
    // A stable directory (not pid-based): the synthetic store is expensive
    // to build and is reused across runs.
    let dir = std::env::temp_dir().join("inboxctl-perf");
    std::fs::create_dir_all(&dir).expect("create bench dir");
    let path = dir.join("perf.db");
    let store = EmailStore::open(&path).expect("open perf store");
    if store.message_count().unwrap() == 0 {
        eprintln!("building synthetic store (scale {SCALE}, {BODY_KB}KB bodies)…");
        let mut writable = EmailStore::open(&path).expect("reopen store for writes");
        let total =
            populate(&mut writable, SCALE, BODY_KB, 0x5EED).expect("populate synthetic store");
        eprintln!("{total} messages");
        // Fold the WAL back into the db file so the store reads standalone.
        // The pragma answers with a row, so it has to be queried, not executed.
        writable
            .raw_connection()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
    }
    store
}

/// Median-of-RUNS wall time of `f`, after WARMUP discarded runs.
fn timed(label: &str, mut f: impl FnMut()) -> std::time::Duration {
    for _ in 0..WARMUP {
        f();
    }
    let mut samples: Vec<std::time::Duration> = Vec::with_capacity(RUNS);
    for _ in 0..RUNS {
        let start = Instant::now();
        f();
        samples.push(start.elapsed());
    }
    samples.sort();
    let median = samples[RUNS / 2];
    println!("  {label:<44} {median:>10.2?} (median of {RUNS})");
    median
}

fn assert_budget(label: &str, median: std::time::Duration, budget_ms: u64) {
    assert!(
        median.as_millis() < budget_ms as u128,
        "{label} took {median:?} — over the {budget_ms}ms budget"
    );
}

const NOW: i64 = 1_760_100_000;

#[test]
#[ignore = "timing budgets; run deliberately on an idle machine with --ignored"]
fn interactive_paths_meet_the_budget() {
    let store = store();
    println!("folder switching (scale {SCALE}):");

    let shallow = timed("INBOX (shallow, newest rows)", || {
        let rows = store.list_account_folder("bench", "INBOX", 500).unwrap();
        assert_eq!(rows.len(), 500);
    });
    assert_budget("INBOX", shallow, 50);

    // Archive: 44.6k messages at scale 1.0, all dated behind the rest of
    // the store — the pathological case for a naive ORDER BY date scan.
    let deep = timed("Archive (deep, old rows, descendants)", || {
        let rows = store.list_account_folder("bench", "Archive", 500).unwrap();
        assert_eq!(rows.len(), 500);
    });
    assert_budget("Archive", deep, 50);

    let account = timed("whole account", || {
        let rows = store.list_account("bench", 500).unwrap();
        assert_eq!(rows.len(), 500);
    });
    assert_budget("account", account, 50);

    println!("search (scale {SCALE}):");

    let rare = timed("rare word (zus)", || {
        let rows = inboxctl::rules::query::run_query(&store, "zus", 500, NOW).unwrap();
        assert!(!rows.is_empty(), "rare word must be planted");
    });
    assert_budget("rare word", rare, 50);

    let common = timed("common word (github)", || {
        let rows = inboxctl::rules::query::run_query(&store, "github", 500, NOW).unwrap();
        assert_eq!(rows.len(), 500);
    });
    assert_budget("common word", common, 50);

    let narrowed = timed("word + account + unread", || {
        let rows = inboxctl::rules::query::run_query(&store, "github account:bench is:unread", 500, NOW)
            .unwrap();
        assert!(!rows.is_empty());
    });
    assert_budget("word+structural", narrowed, 50);

    let phrase = timed("phrase (\"meta ads\")", || {
        let rows = inboxctl::rules::query::run_query(&store, "\"meta ads\"", 500, NOW).unwrap();
        assert!(!rows.is_empty(), "phrase must be planted");
    });
    assert_budget("phrase", phrase, 50);

    let structural = timed("folder + unread (no text)", || {
        let rows = inboxctl::rules::query::run_query(&store, "in:INBOX is:unread", 500, NOW).unwrap();
        assert!(!rows.is_empty());
        assert!(rows.len() <= 500);
    });
    assert_budget("structural", structural, 50);

    let hybrid = timed("from:addr (FTS narrow + exact verify)", || {
        let rows =
            inboxctl::rules::query::run_query(&store, "from:notifications@github.com", 500, NOW).unwrap();
        assert!(!rows.is_empty());
    });
    assert_budget("hybrid verify", hybrid, 100);

    // An `or` FTS cannot say whole: each arm narrows on its own, and the
    // residual judges only the union.
    let either = timed("from:addr or in:folder (arm union)", || {
        let rows = inboxctl::rules::query::run_query(
            &store,
            "from:notifications@github.com or in:Archive",
            500,
            NOW,
        )
        .unwrap();
        assert_eq!(rows.len(), 500);
    });
    assert_budget("or arm union", either, 100);

    // The intentionally expensive one: residual regex over the narrowed
    // stream. Kept under the hard limit only.
    let residual = timed("subject regex (residual scan)", || {
        let rows = inboxctl::rules::query::run_query(&store, "subject:/invoice/", 500, NOW).unwrap();
        assert!(!rows.is_empty());
    });
    assert_budget("residual regex", residual, 100);
}
