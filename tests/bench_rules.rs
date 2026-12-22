//! The synthetic rule files the rule-count sweep measures.
//!
//! What is checked here is the two properties the sweep rests on: a
//! generated file is the size it was asked for and parses as one, and its
//! rules actually match the store they were drawn from. A ruleset that
//! missed everything would still produce a table of timings — of the cheap
//! case, labelled as the cost — so "it matches" is the load-bearing claim,
//! not the line count.

use inboxctl::bench_rules::{display_rules, message_rules, Vocabulary};
use inboxctl::bench_support::populate;
use inboxctl::rules::display_rules::parse_display_rules;
use inboxctl::rules::query;
use inboxctl::rules::rules_engine::parse::parse_rules_str;
use inboxctl::store::EmailStore;

const NOW: i64 = 1_760_100_000;

/// Small enough to build in a couple of seconds, large enough that every
/// folder in the synthetic mix has messages in it.
const SCALE: f64 = 0.02;

/// The store every test here reads, built once however many of them run at
/// the same time. Cargo runs the tests in one process on several threads,
/// and two of them populating one SQLite file is a locked database rather
/// than a race worth having.
static STORE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

fn store() -> EmailStore {
    let path = STORE.get_or_init(|| {
        let dir = std::env::temp_dir().join("inboxctl-bench-rules");
        std::fs::create_dir_all(&dir).expect("create test dir");
        let path = dir.join("rules.db");
        let mut store = EmailStore::open(&path).expect("open store");
        if store.message_count().unwrap() == 0 {
            populate(&mut store, SCALE, 2, 0x5EED).expect("populate synthetic store");
        }
        // Fold the WAL back in so the read-only opens below see everything.
        store
            .raw_connection()
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))
            .expect("checkpoint");
        path
    });
    EmailStore::open_read_only(path).expect("open store read-only")
}

#[test]
fn the_vocabulary_names_things_the_store_holds() {
    let store = store();
    let vocabulary = Vocabulary::sample(&store).expect("sample");

    assert!(!vocabulary.senders.is_empty(), "a populated store has senders");
    assert!(!vocabulary.folders.is_empty(), "a populated store has folders");
    assert!(!vocabulary.words.is_empty(), "a populated store has subject words");

    // Each name is checked against the store rather than against a list in
    // this file: the point is that the vocabulary came from the corpus.
    let conn = store.raw_connection();
    for sender in vocabulary.senders.iter().take(5) {
        let found: i64 = conn
            .query_row(
                "SELECT count(*) FROM messages WHERE lower(from_addr) = ?1",
                [sender],
                |row| row.get(0),
            )
            .expect("count sender");
        assert!(found > 0, "{sender} was sampled but no message has it");
    }
    for folder in &vocabulary.folders {
        let found: i64 = conn
            .query_row(
                "SELECT count(*) FROM messages WHERE imap_folder = ?1",
                [folder],
                |row| row.get(0),
            )
            .expect("count folder");
        assert!(found > 0, "{folder} was sampled but no message is in it");
    }
}

#[test]
fn a_generated_rules_file_is_the_size_it_was_asked_for() {
    let vocabulary = Vocabulary::sample(&store()).expect("sample");
    for count in [1, 10, 100, 1000] {
        let parsed =
            parse_rules_str(&message_rules(&vocabulary, count, 0x5EED)).expect("parses");
        assert_eq!(parsed.rules.len(), count);
    }
}

#[test]
fn generated_display_rules_parse() {
    let vocabulary = Vocabulary::sample(&store()).expect("sample");
    for count in [1, 10, 100, 1000] {
        let text = display_rules(&vocabulary, count, 0x5EED);
        let parsed = parse_display_rules(&text).expect("parses");
        // One line per rule, and the two catch-alls the generator adds so
        // the file has an action that costs per drawn row.
        assert_eq!(text.lines().count(), count + 2);
        assert_eq!(parsed.len(), count + 2);
    }
}

#[test]
fn both_generators_are_deterministic() {
    let vocabulary = Vocabulary::sample(&store()).expect("sample");
    assert_eq!(message_rules(&vocabulary, 50, 7), message_rules(&vocabulary, 50, 7));
    assert_eq!(display_rules(&vocabulary, 50, 7), display_rules(&vocabulary, 50, 7));
    assert_ne!(message_rules(&vocabulary, 50, 7), message_rules(&vocabulary, 50, 8));
    assert_ne!(display_rules(&vocabulary, 50, 7), display_rules(&vocabulary, 50, 8));
}

#[test]
fn generated_message_rules_match_the_store_they_came_from() {
    let store = store();
    let vocabulary = Vocabulary::sample(&store).expect("sample");
    let rules = parse_rules_str(&message_rules(&vocabulary, 100, 0x5EED)).expect("parses");

    let candidates = query::rule_candidates(&store, &rules, NOW).expect("narrow");
    let matching = candidates.iter().filter(|ids| !ids.is_empty()).count();
    assert!(
        matching > candidates.len() / 2,
        "only {matching} of {} rules narrowed to anything; a ruleset that misses \
         the corpus measures the cheap case",
        candidates.len()
    );

    let outcomes =
        query::classify_with_candidates(&store, &rules, NOW, &candidates).expect("classify");
    let fired = outcomes.iter().filter(|(_, outcome)| outcome.fired > 0).count();
    assert!(fired > 0, "no rule fired on any message");
}

#[test]
fn generated_display_rules_restyle_the_rows_they_are_run_over() {
    let store = store();
    let vocabulary = Vocabulary::sample(&store).expect("sample");
    let rules = parse_display_rules(&display_rules(&vocabulary, 100, 0x5EED)).expect("parses");

    let rows = query::run_query(&store, "", 200, NOW).expect("list");
    let ids: Vec<i64> = rows.iter().map(|row| row.id).collect();
    assert!(!ids.is_empty(), "the synthetic store has messages to list");

    let rewrites = rules.evaluate(&store, &ids, NOW, &[]).expect("evaluate");
    // The file ends in two `all` rules, so the rows the evaluator loaded
    // facts for are all rewritten. It is not quite every listed row — a
    // message the fact loader has nothing to return for is skipped — so
    // what is asserted is coverage, not equality.
    assert!(
        rewrites.len() * 100 >= ids.len() * 99,
        "only {} of {} listed rows were rewritten under two `all` rules",
        rewrites.len(),
        ids.len()
    );
}
