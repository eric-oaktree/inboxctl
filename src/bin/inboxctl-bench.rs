//! inboxctl-bench — measures the interactive paths against a store.
//!
//! Two modes:
//! - default: builds (and reuses) a full-scale synthetic store in a temp
//!   directory — 71k messages shaped like a real mailbox — and reports
//!   legacy-vs-new timings for folder switching and search.
//! - `--db PATH`: runs the read-only measurements against an existing store
//!   (e.g. a `VACUUM INTO` copy of the real one). Writes nothing.
//!
//!   cargo run --release --bin inboxctl-bench -- --scale 1.0
//!   cargo run --release --bin inboxctl-bench -- --db /tmp/mail-copy.db
//!
//! `--rules` replaces the suite with the rule-count sweep: how a
//! classification pass and a list's display rules scale from a hand-written
//! file to one grown to a thousand lines. Either mode's store works.
//!
//!   cargo run --release --bin inboxctl-bench -- --db /tmp/mail-copy.db --rules
//!   cargo run --release --bin inboxctl-bench -- --rules --rule-counts 1,10,100,1000

use std::time::Instant;

use inboxctl::bench_rules::{self, Vocabulary};
use inboxctl::bench_support::populate;
use inboxctl::rules::display_rules::parse_display_rules;
use inboxctl::rules::query;
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::rules::rules_engine::eval::CompiledPred;
use inboxctl::rules::rules_engine::parse::parse_query;
use inboxctl::store::EmailStore;

const NOW: i64 = 1_760_100_000;

fn timed(label: &str, runs: usize, mut f: impl FnMut() -> usize) {
    // One warmup run (page cache), then the median of `runs`.
    let n = f();
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        let got = f();
        assert_eq!(got, n, "row count changed between runs");
        samples.push(start.elapsed());
    }
    samples.sort();
    println!(
        "  {:<52} {:>10.2?} ({} rows, median of {runs})",
        label,
        samples[runs / 2],
        n
    );
}

/// The pre-fix folder query: non-indexable filters driven from the
/// account+date index.
fn legacy_folder_count(store: &EmailStore, account: u64, path: &str) -> usize {
    let sql = "\
        SELECT m.id FROM messages m \
         WHERE m.account = ?1 \
           AND (m.imap_folder = ?2 \
            OR substr(m.imap_folder, 1, length(?2) + 1) = ?2 || '/' \
            OR EXISTS (SELECT 1 FROM placements p JOIN folders f ON f.id = p.folder_id \
                       WHERE p.message_id = m.id \
                         AND (f.path = ?2 OR substr(f.path, 1, length(?2)+1) = ?2 || '/'))) \
         ORDER BY m.date DESC LIMIT 500";
    let conn = store.raw_connection();
    let mut stmt = conn.prepare(sql).expect("prepare legacy folder query");
    stmt.query_map(rusqlite::params![account as i64, path], |_| Ok(()))
        .expect("run legacy folder query")
        .count()
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let db = args
        .iter()
        .position(|a| a == "--db")
        .and_then(|i| args.get(i + 1))
        .cloned();
    let dir = args
        .iter()
        .position(|a| a == "--dir")
        .and_then(|i| args.get(i + 1))
        .cloned()
        .unwrap_or_else(|| ".bench-store".to_string());
    let scale = args
        .iter()
        .position(|a| a == "--scale")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(1.0);
    let rules = args.iter().any(|a| a == "--rules");
    // The sweep is over three orders of magnitude by default, because that
    // is the span between a file somebody wrote and a file that grew.
    let rule_counts: Vec<usize> = args
        .iter()
        .position(|a| a == "--rule-counts")
        .and_then(|i| args.get(i + 1))
        .map(|v| v.split(',').filter_map(|n| n.trim().parse().ok()).collect())
        .unwrap_or_else(|| vec![10, 100, 1000]);
    let seed = args
        .iter()
        .position(|a| a == "--rule-seed")
        .and_then(|i| args.get(i + 1))
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(0x5EED);

    if args.iter().any(|a| a == "--mark") {
        let db = db.expect("--mark measures a copy of a real store: pass --db");
        let rules_file = args
            .iter()
            .position(|a| a == "--rules-file")
            .and_then(|i| args.get(i + 1))
            .cloned();
        bench_mark_delta(&db, rules_file.as_deref());
        return;
    }

    let store = match db {
        Some(path) => {
            let store = EmailStore::open_read_only(&path).expect("open store read-only");
            println!("store: {} messages", store.message_count().unwrap_or(0));
            store
        }
        None => synthetic_store(scale, &dir),
    };
    if rules {
        bench_rule_scaling(&store, &rule_counts, seed);
    } else {
        run_suite(&store);
    }
}

fn synthetic_store(scale: f64, dir: &str) -> EmailStore {
    let dir = std::path::Path::new(dir);
    std::fs::create_dir_all(dir).expect("create bench dir");
    let path = dir.join("bench.db");
    let mut store = EmailStore::open(&path).expect("open bench store");
    let count = store.message_count().unwrap();
    if count == 0 {
        println!("building synthetic store (scale {scale}: ~{:.0}k messages, ~1.3GB at 1.0)…", 71.0 * scale);
        let start = Instant::now();
        let total = populate(&mut store, scale, 18, 0x5EED).expect("populate");
        println!("built {total} messages in {:.1?}", start.elapsed());
    } else {
        println!("reusing synthetic store with {count} messages");
    }
    store
}

fn run_suite(store: &EmailStore) {
    println!("\nfolder switching (500 rows):");
    timed("legacy: INBOX", 5, || {
        legacy_folder_count(store, 1, "INBOX")
    });
    timed("legacy: Archive", 5, || {
        legacy_folder_count(store, 1, "Archive")
    });
    timed("new: INBOX", 10, || {
        store.list_account_folder("bench", "INBOX", 500).unwrap().len()
    });
    timed("new: Archive", 10, || {
        store.list_account_folder("bench", "Archive", 500).unwrap().len()
    });

    println!("\nsearch (500 rows):");
    timed("legacy corpus load + match: 'github'", 1, || {
        corpus_search(store, "github")
    });
    timed("legacy corpus load + match: 'zus'", 1, || {
        corpus_search(store, "zus")
    });
    timed("new: 'github'", 10, || {
        query::run_query(store, "github", 500, NOW).unwrap().len()
    });
    timed("new: 'zus'", 10, || {
        query::run_query(store, "zus", 500, NOW).unwrap().len()
    });
    timed("new: 'github is:unread'", 10, || {
        query::run_query(store, "github is:unread", 500, NOW)
            .unwrap()
            .len()
    });
    timed("new: '\"meta ads\"'", 10, || {
        query::run_query(store, "\"meta ads\"", 500, NOW).unwrap().len()
    });
    timed("new: 'from:notifications@github.com'", 10, || {
        query::run_query(store, "from:notifications@github.com", 500, NOW)
            .unwrap()
            .len()
    });
    timed("new: 'in:INBOX is:unread'", 10, || {
        query::run_query(store, "in:INBOX is:unread", 500, NOW)
            .unwrap()
            .len()
    });
}

/// The pre-fix interactive search: load the whole corpus, evaluate in memory.
fn corpus_search(store: &EmailStore, q: &str) -> usize {
    let mut corpus = store.load_facts_with_state().expect("load corpus");
    corpus.sort_by_key(|(_, facts)| std::cmp::Reverse(facts.date));
    let pred = parse_query(q).expect("parse");
    let compiled = CompiledPred::compile(
        &pred,
        &inboxctl::rules::rules_engine::Lists::default(),
    );
    compiled
        .matches_corpus(&corpus, NOW).len()
        .min(500)
}

/// How many list rows the display-rules sweep evaluates against — the
/// window's own page size, so the number is what one list load costs and not
/// what the whole corpus would.
const LIST_ROWS: u32 = 500;

/// The rule-count sweep.
///
/// Both files scale, and they scale against different things. A
/// classification pass runs once per rules-file save and over the whole
/// store, so its budget is a background pass nobody waits on; display rules
/// run per list the window loads, on a worker whose result the reader is
/// waiting for, and the rows they cover are only the ones on screen.
///
/// Each size is reported with its per-rule cost beside its total, because
/// that is the column that says whether the engine is linear in the ruleset
/// or worse: a per-rule number that holds steady across the sweep is linear
/// growth, and one that climbs is the ruleset costing more than its parts.
fn bench_rule_scaling(store: &EmailStore, counts: &[usize], seed: u64) {
    let vocabulary = Vocabulary::sample(store).expect("sample the store's vocabulary");
    println!(
        "\nrules drawn from the store: {} senders, {} domains, {} folders, {} subject words, {} tags",
        vocabulary.senders.len(),
        vocabulary.domains.len(),
        vocabulary.folders.len(),
        vocabulary.words.len(),
        vocabulary.tags.len(),
    );
    if vocabulary.tags.is_empty() {
        println!(
            "  note: this store has no tags, so the `tag:` rules match nothing and the\n\
             \x20       fixpoint has one round fewer than it would against a classified store."
        );
    }

    println!("\nclassifying the whole store (one pass, as a rules-file save runs it):");
    header();
    for &count in counts {
        let text = bench_rules::message_rules(&vocabulary, count, seed);
        let (parsed, parse) = timed_once(|| {
            parse_rules_str(&text).expect("generated message rules parse")
        });
        let (candidates, narrow) = timed_once(|| {
            query::rule_candidates(store, &parsed, NOW).expect("narrow per rule")
        });
        let (outcomes, evaluate) = timed_once(|| {
            query::classify_with_candidates(store, &parsed, NOW, &candidates)
                .expect("evaluate the fixpoint")
        });
        let active: usize = candidates.iter().map(|ids| ids.len()).sum();
        row(count, "parse", parse);
        row(count, &format!("narrow ({active} candidate rows)"), narrow);
        row(count, &format!("evaluate ({} outcomes)", outcomes.len()), evaluate);
        row(count, "whole pass", parse + narrow + evaluate);
    }

    let rows = query::run_query(store, "", LIST_ROWS, NOW).expect("load a list");
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    println!("\nrestyling one list load ({} rows, as the window loads it):", ids.len());
    header();
    for &count in counts {
        let text = bench_rules::display_rules(&vocabulary, count, seed);
        let (parsed, parse) = timed_once(|| {
            parse_display_rules(&text).expect("generated display rules parse")
        });
        // Ten times, because this one runs on every list load rather than
        // once per save, and a single sample of something that frequent is
        // not a number anybody should act on.
        let mut evaluate = std::time::Duration::MAX;
        let mut rewritten = 0;
        for _ in 0..10 {
            let start = Instant::now();
            let out = parsed.evaluate(store, &ids, NOW, &[]).expect("evaluate display rules");
            evaluate = evaluate.min(start.elapsed());
            rewritten = out.len();
        }
        row(count, "parse", parse);
        row(count, &format!("evaluate ({rewritten} rows rewritten)"), evaluate);
    }
}

/// `--mark`: what `m u` costs the rules worker. A copy of the store is
/// taken (the marks write), a message in INBOX is marked unread and read
/// again in turn, and each mark is followed by the delta the worker runs,
/// reported step by step.
fn bench_mark_delta(db: &str, rules_file: Option<&str>) {
    let copy = format!("{db}.mark-bench.db");
    let _ = std::fs::remove_file(&copy);
    let source = EmailStore::open_read_only(db).expect("open store read-only");
    source
        .raw_connection()
        .execute("VACUUM INTO ?1", [&copy])
        .expect("copy the store");
    drop(source);
    let mut store = EmailStore::open(&copy).expect("open the copy");
    println!("store copy: {} messages", store.message_count().unwrap_or(0));

    let text = match rules_file {
        Some(path) => std::fs::read_to_string(path).expect("read rules file"),
        None => "is:unread -> file Unread\n".to_string(),
    };
    // As the window parses it: a line that does not parse is left out.
    let (rules, _) = inboxctl::rules::rules_engine::parse::parse_rules_lenient(
        &text,
        &inboxctl::rules::rules_engine::parse::KnownFolders::unchecked(),
    );
    let (_, full) = timed_once(|| {
        store.ensure_threads().expect("thread");
        store
            .declare_folders(&inboxctl::rules::rules_engine::declared_folders(&rules))
            .expect("declare");
        query::classify_store_chunked(&mut store, &rules, NOW, &[], 2_000, &mut |_, _| {})
            .expect("full pass");
        store.take_reclassify_queue().expect("drain");
    });
    println!("full pass to settle the copy: {:.1}ms", full.as_secs_f64() * 1000.0);

    let id: i64 = store
        .raw_connection()
        .query_row(
            "SELECT id FROM messages WHERE imap_folder = 'INBOX' ORDER BY date DESC LIMIT 1",
            [],
            |row| row.get(0),
        )
        .expect("a message in INBOX");

    println!("\nmarking message {id}, then the delta the rules worker runs:");
    let mut steps: Vec<(&'static str, Vec<std::time::Duration>)> = Vec::new();
    let record = |steps: &mut Vec<(&'static str, Vec<std::time::Duration>)>,
                      label: &'static str,
                      took| match steps.iter_mut().find(|(l, _)| *l == label) {
        Some((_, samples)) => samples.push(took),
        None => steps.push((label, vec![took])),
    };
    let badge = inboxctl::rules::badge::BadgeRules::from_rule_set(&rules);
    let accounts: Vec<String> = {
        let conn = store.raw_connection();
        let mut stmt = conn.prepare("SELECT DISTINCT account FROM messages").expect("accounts");
        stmt.query_map([], |row| row.get(0)).expect("accounts").map(Result::unwrap).collect()
    };
    for round in 0..20 {
        let read = round % 2 == 1;
        let (_, took) = timed_once(|| {
            store.set_message_flags(&[id], Some(read), None, None).expect("mark")
        });
        record(&mut steps, "set_message_flags", took);
        let (_, took) = timed_once(|| store.ensure_threads().expect("thread"));
        record(&mut steps, "ensure_threads", took);
        let (_, took) = timed_once(|| {
            store
                .declare_folders(&inboxctl::rules::rules_engine::declared_folders(&rules))
                .expect("declare")
        });
        record(&mut steps, "declare_folders", took);
        let (changed, took) = timed_once(|| store.take_reclassify_queue().expect("drain"));
        record(&mut steps, "take_reclassify_queue", took);
        let ((outcomes, domain), took) = timed_once(|| {
            query::classify_changed(&store, &rules, NOW, &changed).expect("classify")
        });
        record(&mut steps, "classify_changed", took);
        let (_, took) = timed_once(|| {
            store.apply_outcomes_within(&outcomes, Some(&domain)).expect("apply")
        });
        record(&mut steps, "apply_outcomes_within", took);
        let (_, took) = timed_once(|| {
            store
                .rank_folders(&inboxctl::rules::rules_engine::folder_rankings(&rules))
                .expect("rank")
        });
        record(&mut steps, "rank_folders", took);

        // What the window's refresh reads once the pass lands: the open
        // list in full, then the sidebar's folders and `count` numbers.
        let (_, took) = timed_once(|| store.list_recent(u32::MAX).expect("recent").len());
        record(&mut steps, "refresh: list_recent (all)", took);
        let (_, took) = timed_once(|| store.list_folder("Unread", u32::MAX).expect("Unread").len());
        record(&mut steps, "refresh: list_folder Unread", took);
        let (_, took) = timed_once(|| {
            badge.folder_counts(&store, NOW).expect("folder counts");
        });
        record(&mut steps, "refresh: folder_counts", took);
        let (_, took) = timed_once(|| {
            for account in &accounts {
                store.account_folder_paths(account).expect("folder paths");
            }
        });
        record(&mut steps, "refresh: account_folder_paths", took);
    }
    println!("  {:<28} {:>10} {:>10}", "step", "median", "worst");
    let mut total = 0.0;
    for (label, mut samples) in steps {
        samples.sort();
        let median = samples[samples.len() / 2].as_secs_f64() * 1000.0;
        total += median;
        println!(
            "  {label:<28} {median:>8.2}ms {:>8.2}ms",
            samples[samples.len() - 1].as_secs_f64() * 1000.0
        );
    }
    println!("  {:<28} {total:>8.2}ms", "sum of medians");
    drop(store);
    let _ = std::fs::remove_file(&copy);
    let _ = std::fs::remove_file(format!("{copy}-wal"));
    let _ = std::fs::remove_file(format!("{copy}-shm"));
}

fn header() {
    println!("  {:>6} {:<40} {:>12} {:>12}", "rules", "step", "total", "per rule");
}

fn row(count: usize, label: &str, took: std::time::Duration) {
    let per_rule = took.as_secs_f64() * 1e6 / count.max(1) as f64;
    println!(
        "  {count:>6} {label:<40} {:>10.2}ms {per_rule:>10.1}us",
        took.as_secs_f64() * 1000.0
    );
}

fn timed_once<T>(f: impl FnOnce() -> T) -> (T, std::time::Duration) {
    let start = Instant::now();
    let value = f();
    (value, start.elapsed())
}
