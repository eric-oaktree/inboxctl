//! Synthetic rule files for benchmarks.
//!
//! [`crate::bench_support`] builds a mailbox to measure against; this builds
//! the other input a rules pass takes — the rules themselves — at whatever
//! size the question is about. Ten rules is a config somebody wrote by hand,
//! a thousand is one grown over years, and the cost between them is not a
//! straight line: a message rule buys a SQL narrowing of its own and a round
//! of the fixpoint, and a display rule is compiled and evaluated per listed
//! row on every list the window loads.
//!
//! Rules are drawn from the store's own vocabulary rather than from a fixed
//! word list, because a rule matching nothing is the cheap case: the planner
//! narrows it to an empty candidate set and the fixpoint never looks at it.
//! [`Vocabulary::sample`] reads the senders, folders, subject words and tags
//! that are actually in the corpus, so a synthesized ruleset does the work a
//! real one does and the numbers are about the engine and not about how well
//! the invented names happened to miss.
//!
//! Both generators are deterministic: same vocabulary, count and seed, same
//! file.

use std::collections::HashMap;
use std::error::Error;

use crate::bench_support::Rng;
use crate::store::EmailStore;

/// What a store gives a rule to name.
///
/// Every field is ordered most frequent first and may be empty — a store
/// with no tags yields no tags — so the generators below fall back rather
/// than assuming a corpus is furnished.
#[derive(Debug, Clone, Default)]
pub struct Vocabulary {
    /// Whole sender addresses, `notifications@github.com`.
    pub senders: Vec<String>,
    /// Sender domains without the leading `@`, `github.com`.
    pub domains: Vec<String>,
    /// Server folder paths.
    pub folders: Vec<String>,
    /// Words that occur in subjects often enough to match a useful share of
    /// the corpus.
    pub words: Vec<String>,
    /// Tags already on messages, for the rules that read derived state.
    pub tags: Vec<String>,
}

/// How many messages [`Vocabulary::sample`] reads to find its words. The
/// whole corpus would be a scan of every subject in the store, which is a
/// slower thing than the benchmark that follows it; the most recent slice is
/// enough to find the senders and words a rule would be written about.
const SAMPLE_ROWS: usize = 20_000;

/// How many of each kind the vocabulary keeps. Enough that a thousand rules
/// are a thousand different rules, and few enough that each name still
/// matches a worthwhile share of the store.
const KEEP: usize = 200;

/// A subject word shorter than this is a preposition, and matches so much of
/// the corpus that the rule naming it says nothing about rule cost.
const MIN_WORD: usize = 4;

impl Vocabulary {
    /// Reads the store's most common senders, folders, subject words and
    /// tags. Read-only: nothing here writes.
    pub fn sample(store: &EmailStore) -> Result<Vocabulary, Box<dyn Error>> {
        let conn = store.raw_connection();
        let mut vocabulary = Vocabulary::default();

        let mut stmt = conn.prepare(
            "SELECT from_addr, subject FROM messages ORDER BY date DESC LIMIT ?1",
        )?;
        let mut senders: HashMap<String, usize> = HashMap::new();
        let mut words: HashMap<String, usize> = HashMap::new();
        let mut rows = stmt.query([SAMPLE_ROWS as i64])?;
        while let Some(row) = rows.next()? {
            let from: String = row.get(0)?;
            let subject: String = row.get(1)?;
            let from = from.trim().to_lowercase();
            if from.contains('@') {
                *senders.entry(from).or_default() += 1;
            }
            for word in subject.split(|c: char| !c.is_alphanumeric()) {
                if word.len() >= MIN_WORD && word.chars().all(|c| c.is_ascii_alphabetic()) {
                    *words.entry(word.to_lowercase()).or_default() += 1;
                }
            }
        }
        vocabulary.senders = by_frequency(senders);
        vocabulary.words = by_frequency(words);

        let mut domains: Vec<String> = Vec::new();
        for sender in &vocabulary.senders {
            let Some((_, domain)) = sender.split_once('@') else { continue };
            let domain = domain.to_string();
            if !domains.contains(&domain) {
                domains.push(domain);
            }
        }
        domains.truncate(KEEP);
        vocabulary.domains = domains;

        vocabulary.folders = strings(
            conn,
            "SELECT imap_folder, count(*) AS n FROM messages \
              WHERE imap_folder IS NOT NULL AND imap_folder <> '' \
              GROUP BY imap_folder ORDER BY n DESC LIMIT ?1",
        )?;
        // Tags live in a table a store that has never classified may not
        // have; no tags is a valid vocabulary, not a failed one.
        vocabulary.tags = strings(
            conn,
            "SELECT tag, count(*) AS n FROM tags WHERE manual <> 2 GROUP BY tag ORDER BY n DESC LIMIT ?1",
        )
        .unwrap_or_default();

        Ok(vocabulary)
    }

    /// A vocabulary with nothing missing, for a generator that must produce
    /// its `count` rules whatever the store held. The placeholders match
    /// nothing, which is why they are a last resort and not the default.
    fn filled(&self) -> Vocabulary {
        let or_else = |values: &Vec<String>, fallback: &str| -> Vec<String> {
            if values.is_empty() {
                vec![fallback.to_string()]
            } else {
                values.clone()
            }
        };
        Vocabulary {
            senders: or_else(&self.senders, "nobody@example.invalid"),
            domains: or_else(&self.domains, "example.invalid"),
            folders: or_else(&self.folders, "INBOX"),
            words: or_else(&self.words, "unmatchable"),
            tags: or_else(&self.tags, "untagged"),
        }
    }
}

fn by_frequency(counts: HashMap<String, usize>) -> Vec<String> {
    let mut counted: Vec<(String, usize)> = counts.into_iter().collect();
    // Frequency first, then the name, so the same corpus always yields the
    // same order however the hash map happened to iterate.
    counted.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    counted.into_iter().take(KEEP).map(|(value, _)| value).collect()
}

fn strings(conn: &rusqlite::Connection, sql: &str) -> Result<Vec<String>, Box<dyn Error>> {
    let mut stmt = conn.prepare(sql)?;
    let rows = stmt.query_map([KEEP as i64], |row| row.get::<_, String>(0))?;
    Ok(rows.collect::<Result<Vec<String>, _>>()?)
}

/// A tag name a generated rule applies. Prefixed so a run against a real
/// store can never be mistaken for the reader's own tags, and unique per
/// rule so no two lines of a generated file are the same line: the parser
/// keys rules by their text and drops a repeat, so a file that repeats
/// itself is a file smaller than the count that was asked for.
fn bench_tag(index: usize) -> String {
    format!("bench-{index}")
}

const COLORS: &[&str] =
    &["red", "green", "yellow", "orange", "blue", "purple", "cyan", "pink"];

/// `count` message rules, in the mix a grown rules file has.
///
/// The shapes are cycled rather than rolled so that a count of 10 and a
/// count of 1000 are the same proportions of each — the sweep compares two
/// sizes of one file, not two different files. What varies with the seed is
/// which sender, folder and word each rule names.
///
/// The proportions are deliberate, because the planner treats the shapes
/// very differently:
///
/// - an exact sender or folder is answered from an index, and is the cheap
///   majority of any real file
/// - a regexp or a body term is not indexable: the planner narrows what it
///   can and evaluates the rest per candidate row
/// - `tag:` and `in:` read derived state, which the fixpoint may rewrite, so
///   they can force another round
/// - `thread:` is the expensive one — each distinct scope is its own truth
///   table rebuilt every round — so it appears at the rate real files use
///   it, a couple per hundred rather than a fixed share of every ten
pub fn message_rules(vocabulary: &Vocabulary, count: usize, seed: u64) -> String {
    let vocabulary = vocabulary.filled();
    let mut rng = Rng::new(seed);
    let mut out = String::new();
    for index in 0..count {
        let sender = rng.pick(&vocabulary.senders).unwrap();
        let domain = rng.pick(&vocabulary.domains).unwrap();
        let folder = rng.pick(&vocabulary.folders).unwrap();
        let word = rng.pick(&vocabulary.words).unwrap();
        let other = rng.pick(&vocabulary.words).unwrap();
        let tag = bench_tag(index);
        // Every 47th rule is a thread scope: rare, and not aligned with the
        // ten-shape cycle, so it lands on a different shape each time.
        let line = if index % 47 == 46 {
            format!("thread:from:{sender} -> tag {tag}")
        } else {
            match index % 10 {
                0 => format!("from:{sender} -> file Bench/{tag}, mark read"),
                1 => format!("from:*@{domain} -> tag {tag}"),
                2 => format!("subject:{word} -> tag {tag}"),
                3 => format!("{word} is:unread -> flag {}, tag {tag}", index % 9 + 1),
                4 => format!("in:{} {word} -> tag {tag}", quoted(folder)),
                5 => format!("from:/^{}/ -> tag {tag}", regexp_prefix(sender)),
                6 => format!("body:{word} age>30d -> tag {tag}"),
                7 => format!("{word} or {other} -> tag {tag}"),
                8 => format!("tag:{} is:flagged -> tag {tag}", bench_tag(index + 1)),
                _ => format!("-from:*@{domain} subject:{other} -> tag {tag}"),
            }
        };
        out.push_str(&line);
        out.push('\n');
    }
    out
}

/// `count` display rules, in the mix a grown display-rules file has.
///
/// Cycled like [`message_rules`], and weighted the same way against what the
/// evaluator does with each: a colour is a predicate and a field write,
/// while `match` runs a regexp over every row's text on every frame and
/// `align` re-measures the drawn band. The two expensive ones appear at the
/// rate a reader writes them, not at a tenth of the file.
pub fn display_rules(vocabulary: &Vocabulary, count: usize, seed: u64) -> String {
    let vocabulary = vocabulary.filled();
    let mut rng = Rng::new(seed);
    let mut out = String::new();
    for index in 0..count {
        let sender = rng.pick(&vocabulary.senders).unwrap();
        let domain = rng.pick(&vocabulary.domains).unwrap();
        let folder = rng.pick(&vocabulary.folders).unwrap();
        let word = rng.pick(&vocabulary.words).unwrap();
        let tag = rng.pick(&vocabulary.tags).unwrap();
        let color = COLORS[index % COLORS.len()];
        let line = match index % 10 {
            0 => format!("from:{sender} -> color:from {color}"),
            1 => format!("from:*@{domain} -> prefix:from {}", short(domain)),
            2 => format!("subject:{word} -> suffix:msg [{}]", short(word)),
            3 => format!("in:{} -> background:from #{:06x}", quoted(folder), tint(index)),
            4 => format!("{word} is:unread -> color:msg {color}"),
            5 => format!("tag:{tag} -> rsuffix:msg {}", short(tag)),
            6 => format!("from:{sender} is:flagged -> color {color}"),
            7 => format!("subject:{word} -> match:msg /{word}/ color {color}"),
            8 => format!("from:*@{domain} -> rsuffix:from {}", short(domain)),
            _ => format!("{word} -> prefix:msg *"),
        };
        out.push_str(&line);
        out.push('\n');
    }
    // The two actions that cost per drawn row rather than per match, one
    // each, at the end where a reader writes the catch-alls.
    if count > 0 {
        out.push_str("all -> match:msg /[A-Z][a-z]+/ color yellow\n");
        out.push_str("all -> align:msg /\\S/ /\\s\\S+$/\n");
    }
    out
}

/// A folder path with a space in it needs quoting; one without reads worse
/// quoted, and these files are read by people when a benchmark surprises
/// them.
fn quoted(path: &str) -> String {
    if path.contains(char::is_whitespace) {
        format!("\"{path}\"")
    } else {
        path.to_string()
    }
}

/// The local part of an address, escaped for the regexp a `from://` rule
/// carries. Anchored by the caller, so it is the prefix match a real
/// `from:/^ci-.*@/` rule is.
fn regexp_prefix(sender: &str) -> String {
    let local = sender.split('@').next().unwrap_or(sender);
    let mut escaped = String::new();
    for c in local.chars().take(8) {
        if !c.is_ascii_alphanumeric() {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    escaped
}

/// Text short enough to sit in a list row without being what the frame
/// spends its time on. A display rule's decoration is not the thing under
/// measurement.
fn short(text: &str) -> String {
    let text: String = text.chars().take(6).filter(|c| c.is_alphanumeric()).collect();
    if text.is_empty() { "x".to_string() } else { text }
}

/// A distinct, legible background per rule. The channel values stay in the
/// upper half so the row's text is still readable when a shot is taken.
fn tint(index: usize) -> u32 {
    let step = (index as u32).wrapping_mul(2_654_435_761);
    0x808080 | (step & 0x7f7f7f)
}
