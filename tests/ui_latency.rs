//! Frame budgets for the interactive paths.
//!
//! [`perf`] bounds what the store takes; this bounds what the thread that
//! paints takes, which is the one a reader watches. It drives the real
//! widgets through typing, walking, scrolling and resizing against a
//! synthetic mailbox and fails when any frame misses the refresh budget.
//!
//! Ignored by default, and run alone for numbers worth reading — `cargo test
//! --release --test ui_latency -- --ignored --nocapture`. Under a plain
//! `cargo test` every other test binary competes for the same cores; the
//! harness declines to judge the worst samples on a busy machine, but a
//! median it still judges is a median someone else moved.
//!
//! [`perf`]: ../perf/index.html

use inboxctl::bench_support::populate;
use inboxctl::gui::uibench;
use inboxctl::store::EmailStore;

/// Small enough to build quickly, large enough that a list, a search and a
/// folder read all touch real index pages.
const SCALE: f64 = 0.2;
const BODY_KB: usize = 2;

fn store_path() -> std::path::PathBuf {
    // Shared with `perf`: the synthetic store is expensive to build and
    // both suites want the same one.
    let dir = std::env::temp_dir().join("inboxctl-perf");
    std::fs::create_dir_all(&dir).expect("create bench dir");
    let path = dir.join("perf.db");
    let store = EmailStore::open(&path).expect("open perf store");
    if store.message_count().unwrap() == 0 {
        let mut writable = EmailStore::open(&path).expect("reopen store for writes");
        populate(&mut writable, SCALE, BODY_KB, 0x5EED).expect("populate synthetic store");
        // The pragma answers with a row, so it has to be queried, not executed.
        writable
            .raw_connection()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
    }
    path
}

#[test]
#[ignore = "frame budgets; run deliberately on an idle machine with --ignored"]
fn the_window_holds_its_frame_budget() {
    let path = store_path();
    let args = [
        "--db".to_string(),
        path.display().to_string(),
        // A quarter of a Retina screen: enough pixels for the rasterizer's
        // cost to show, few enough that the suite stays quick.
        "--width".to_string(),
        "1512".to_string(),
        "--height".to_string(),
        "945".to_string(),
        "--query".to_string(),
        "github".to_string(),
    ];
    if let Err(error) = uibench::main(&args) {
        panic!("{error}");
    }
}
