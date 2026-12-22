//! Synthetic store generator for benchmarks.
//!
//! Builds a store shaped like a real one (folder mix, message counts, body
//! sizes, token frequencies measured on a 71k-message / 12.8 GB store), at a
//! configurable scale. Deterministic: same scale and seed, same store.

use std::error::Error;

use crate::content::email::MessageFlags;
use crate::store::{EmailStore, NewMessage};

/// Deterministic pseudo-random source (xorshift64*), shared with
/// [`crate::bench_rules`].
pub(crate) struct Rng(u64);

impl Rng {
    pub(crate) fn new(seed: u64) -> Rng {
        // A zero state is a fixed point of xorshift; no seed may pick it.
        Rng(seed | 1)
    }

    pub(crate) fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545F4914F6CDD1D)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }

    /// One of `items`, or `None` when there are none to pick from.
    pub(crate) fn pick<'a, T>(&mut self, items: &'a [T]) -> Option<&'a T> {
        if items.is_empty() {
            return None;
        }
        items.get(self.next() as usize % items.len())
    }
}

const LOREM: &[&str] = &[
    "acceptance", "account", "across", "address", "afterwards", "aligned",
    "although", "amount", "another", "anything", "application", "arrangement",
    "attempt", "attention", "available", "background", "because", "before",
    "beginning", "between", "bookmark", "campaign", "capacity", "careful",
    "carried", "certain", "chapter", "character", "choose", "collection",
    "combined", "comfortable", "comment", "company", "complete", "concept",
    "concerning", "condition", "considered", "contained", "context",
    "continuing", "control", "correct", "country", "covering", "creating",
    "critical", "culture", "customer", "database", "decide", "definitely",
    "description", "design", "detail", "developed", "different", "difficulty",
    "direction", "discount", "display", "document", "download", "during",
    "editor", "effective", "element", "energy", "environment", "especially",
    "estimate", "everyone", "evidence", "exactly", "excellent", "exchange",
    "existing", "experience", "explanation", "expression", "feature",
    "feedback", "field", "figure", "filter", "finance", "following",
    "forecast", "form", "framework", "function", "further", "gallery",
    "gathered", "general", "google", "grant", "group", "guidance", "handling",
    "happened", "header", "history", "holding", "hopefully", "however",
    "identity", "image", "impact", "implementation", "include", "increase",
    "indicator", "information", "inside", "instance", "integrated",
    "interface", "internet", "introduction", "issue", "item", "japanese",
    "journal", "knowledge", "language", "leading", "learning", "letter",
    "likely", "limited", "liquid", "listening", "local", "location",
    "magazine", "maintain", "majority", "management", "market", "material",
    "matter", "measure", "meeting", "memory", "message", "method", "middle",
    "minute", "mobile", "model", "modern", "moment", "monitor", "moreover",
    "mostly", "movement", "music", "necessary", "network", "normal",
    "notebook", "notice", "number", "object", "occasion", "offering",
    "opening", "operate", "opportunity", "order", "organization", "original",
    "outside", "package", "paper", "particular", "partner", "pattern",
    "performance", "period", "person", "physical", "picture", "place",
    "planning", "point", "popular", "position", "possible", "practice",
    "presence", "present", "pressure", "previous", "printing", "private",
    "problem", "process", "product", "profile", "project", "promote",
    "property", "proposal", "protect", "provide", "purpose", "quality",
    "quantity", "question", "radio", "rather", "reached", "reader", "really",
    "reason", "record", "reduce", "reference", "regional", "related",
    "release", "remaining", "remember", "remove", "repeated", "replace",
    "report", "represent", "request", "research", "reserved", "resource",
    "response", "result", "return", "running", "satisfy", "science",
    "screen", "search", "section", "security", "selection", "sending",
    "series", "service", "setting", "shape", "shared", "shipping", "should",
    "signal", "significant", "similar", "single", "situation", "skill",
    "social", "software", "solution", "somebody", "source", "specific",
    "spending", "standard", "starting", "statement", "storage", "strategy",
    "street", "strongly", "structure", "student", "subject", "successful",
    "sudden", "suggest", "summer", "support", "surely", "survey", "system",
    "teacher", "technical", "technology", "telephone", "tendency", "terms",
    "thanks", "theme", "theory", "though", "through", "together", "tomorrow",
    "topic", "total", "tourist", "towards", "traffic", "training", "travel",
    "typical", "under", "understanding", "unfortunately", "unless", "until",
    "update", "usage", "useful", "usually", "utility", "variety", "various",
    "version", "video", "view", "visitor", "voice", "warning", "weather",
    "website", "weekly", "welcome", "whatever", "whenever", "whether",
    "willing", "windows", "within", "without", "wonderful", "working",
    "writing", "written", "yesterday",
];

const SENDERS: &[&str] = &[
    "notifications@github.com",
    "noreply@linkedin.com",
    "news@nintendo.example",
    "billing@zus.gov.pl",
    "shop@allegro.example",
    "team@slack.example",
    "ci@keyframe.dev",
    "digest@hackernews.example",
    "alice@example.com",
    "bob@sample.org",
    "carol@sample.org",
    "mailer@ml.emacs.org",
    "bugs@lists.gnu.org",
    "faktura@firma.pl",
    "no-reply@transactional.example",
];

/// Folder mix mirroring a real store: (path, message count at scale 1.0).
const FOLDERS: &[(&str, u64)] = &[
    ("INBOX", 5_843),
    ("Archive", 44_600),
    ("Archive/2024", 1_585),
    ("Archive/2025", 342),
    ("MailingList/Emacs", 7_302),
    ("Lists/Emacs", 3_591),
    ("Transactional", 2_971),
    ("Github", 2_641),
    ("Sent Items", 907),
    ("Junk Mail", 177),
    ("Newslettery", 180),
];

/// Fills `store` with a synthetic mailbox.
///
/// - `scale`: multiplier on the folder mix (1.0 = a real 71k-message store).
/// - `body_kb`: average body size.
/// - `seed`: generator seed.
///
/// Token planting (per the real store's frequencies):
/// - `zus`: ~1 in 7000 messages (rare);
/// - `github`: ~1 in 7 messages (very common);
/// - `invoice`: ~1 in 40 (medium);
/// - the phrase `meta ads`: ~1 in 1400.
pub fn populate(
    store: &mut EmailStore,
    scale: f64,
    body_kb: usize,
    seed: u64,
) -> Result<u64, Box<dyn Error>> {
    let mut rng = Rng::new(seed);
    let mut batch: Vec<NewMessage> = Vec::new();
    let mut total = 0u64;
    let mut uid = 1u32;
    // Dates: INBOX gets the newest window, Archive the oldest; everything
    // else spreads between. This is what makes naive "ORDER BY date DESC"
    // folder queries expensive: Archive's newest rows sit behind most of the
    // rest of the store.
    let now = 1_760_100_000i64;
    let mut remaining_by_folder: Vec<u64> = FOLDERS
        .iter()
        .map(|(_, n)| (*n as f64 * scale).round() as u64)
        .collect();
    loop {
        let mut any_left = false;
        for (i, (path, _)) in FOLDERS.iter().enumerate() {
            if remaining_by_folder[i] == 0 {
                continue;
            }
            any_left = true;
            remaining_by_folder[i] -= 1;
            let age_span = match *path {
                "INBOX" => 90 * 86_400,
                "Archive" | "Archive/2024" | "Archive/2025" => 5 * 365 * 86_400,
                _ => 2 * 365 * 86_400,
            };
            let date = now - (rng.below(age_span as u64) as i64)
                - if path.contains("Archive") { 2 * 365 * 86_400 } else { 0 };
            let from = SENDERS[rng.below(SENDERS.len() as u64) as usize];
            let mut subject = String::from(LOREM[rng.below(LOREM.len() as u64) as usize]);
            subject.push(' ');
            subject.push_str(LOREM[rng.below(LOREM.len() as u64) as usize]);
            if rng.below(40) == 0 {
                subject.push_str(" invoice");
            }

            let mut body = String::with_capacity(body_kb * 1024);
            let mut planted_rare = false;
            while body.len() < body_kb * 1024 {
                for _ in 0..12 {
                    body.push_str(LOREM[rng.below(LOREM.len() as u64) as usize]);
                    body.push(' ');
                }
                body.push_str("\n\n");
                if rng.below(7) == 0 {
                    body.push_str("see the github workflow run for details ");
                }
                if rng.below(40) == 0 {
                    body.push_str("attached invoice for your records ");
                }
                if rng.below(1400) == 0 {
                    body.push_str("meta ads campaign report ");
                }
                if rng.below(7000) == 0 {
                    body.push_str("zus decision notice ");
                    planted_rare = true;
                }
            }
            let subject = if planted_rare {
                format!("{subject} zus")
            } else {
                subject
            };

            let flagged = rng.below(20) == 0;
            let flags = MessageFlags {
                seen: rng.below(10) < 7,
                flagged,
                answered: rng.below(30) == 0,
                draft: false,
                deleted: false,
                color: if flagged { rng.below(10) as u8 } else { 0 },
            };
            batch.push(NewMessage {
                account: "bench".to_string(),
                imap_folder: path.to_string(),
                uidvalidity: 1,
                imap_uid: uid,
                rfc_message_id: Some(format!("<synthetic-{uid}@bench>")),
                date,
                from_name: Some(format!("Sender {uid}")),
                from_addr: from.to_string(),
                to_addrs: "me@example.com".to_string(),
                cc_addrs: String::new(),
                subject: subject.clone(),
                in_reply_to: None,
                flags,
                size_bytes: body.len() as u64,
                headers: vec![
                    ("message-id".to_string(), "Message-Id".to_string(), format!("<synthetic-{uid}@bench>")),
                    ("x-bench".to_string(), "X-Bench".to_string(), "marker".to_string()),
                ],
                body: format!("{subject}\r\n\r\n{body}").into_bytes(),
                body_text: body,
                attachments: Vec::new(),
            });
            uid += 1;
            total += 1;
            if batch.len() >= 2_000 {
                store.upsert_messages(&batch)?;
                batch.clear();
                eprint!(".");
            }
        }
        if !any_left {
            break;
        }
    }
    if !batch.is_empty() {
        store.upsert_messages(&batch)?;
    }
    eprintln!();
    let folders: Vec<String> = FOLDERS.iter().map(|(p, _)| p.to_string()).collect();
    store.replace_imap_folders("bench", &folders, &[], &[])?;
    Ok(total)
}

#[cfg(test)]
mod tests {
    use super::Rng;

    #[test]
    fn the_same_seed_draws_the_same_numbers_and_a_zero_seed_still_moves() {
        let draw = |seed| {
            let mut rng = Rng::new(seed);
            [rng.next(), rng.next(), rng.next()]
        };
        assert_eq!(draw(7), draw(7));
        assert_ne!(draw(7), draw(9));
        let zero = draw(0);
        assert!(zero[0] != zero[1] && zero[1] != zero[2], "{zero:?}");
    }

    #[test]
    fn a_pick_comes_from_the_items_and_nothing_comes_from_none() {
        let mut rng = Rng::new(3);
        let items = ["a", "b", "c"];
        for _ in 0..32 {
            assert!(items.contains(rng.pick(&items).expect("there are items")));
        }
        assert_eq!(rng.pick::<&str>(&[]), None);
        assert!((0..32).all(|_| rng.below(5) < 5));
    }
}
