//! RETE-style unordered evaluation of a ruleset over one message's facts.
//!
//! Semantics per dev/rule-language.md: every matching rule fires, each
//! (rule, message) pair at most once, facts only accumulate during a pass
//! (tag removals and flag writes are deferred to the outcome), evaluation
//! runs to a fixpoint, and contradictory actions become a classification
//! conflict that adds the built-in `conflict` tag.
//!
//! Performance: rules are compiled once per ruleset (`CompiledRules`) —
//! globs and phrases become case-insensitive regexes up front, and matching
//! borrows the facts instead of cloning them. Compile once, then run the
//! compiled form over every message.
//!
//! A pass runs in rounds, and each round has two halves. The match half
//! checks every rule against the message set it may match, rules spread
//! over worker threads, all reading one frozen snapshot of the derived
//! state. The join half collects each message's matched rules and applies
//! them. A rule therefore never sees what another rule did in the same
//! round, which is what keeps the result independent of rule order, and
//! the next round sees all of it.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::atomic::{AtomicUsize, Ordering};

use regex::Regex;

use super::{
    Action, CmpOp, FlagPred, ListPattern, Lists, Pred, RuleSet, Template, TplPart, CONFLICT_TAG,
};

/// Everything a rule condition can see about one message.
#[derive(Debug, Clone, Default)]
pub struct MessageFacts {
    /// The store's id for this message (matched by `id:`).
    pub id: i64,
    pub from_name: String,
    pub from_addr: String,
    pub to_addrs: String,
    pub cc_addrs: String,
    pub subject: String,
    pub body_text: String,
    /// All headers as (downcased name, value).
    pub headers: Vec<(String, String)>,
    pub size_bytes: u64,
    /// Message date, unix seconds.
    pub date: i64,
    pub seen: bool,
    pub answered: bool,
    pub flagged: bool,
    /// Which numbered flag the message carries (0 = a plain flag, or none),
    /// matched by `flag:`.
    pub flag_color: u8,
    pub draft: bool,
    pub has_attachment: bool,
    /// Account id as text (matched by `account:`).
    pub account: String,
    /// Server-side folder; becomes the default placement.
    pub server_folder: String,
    /// Thread this message belongs to (its own id when alone).
    pub thread_id: i64,
    /// Derived state as stored (used by query evaluation; classification
    /// starts fresh and ignores these).
    pub tags: BTreeSet<String>,
    pub folders: BTreeSet<String>,
}

/// How a `flag` action reads back in a conflict message.
fn describe_flag_action(color: &Option<u8>) -> String {
    match color {
        None => "unflag".to_string(),
        Some(0) => "flag".to_string(),
        Some(color) => format!("flag {color}"),
    }
}

/// The accumulated result of classifying one message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    /// Virtual placements, including the default server-mirroring one.
    pub placements: BTreeSet<String>,
    /// Net tags after add/remove resolution (conflict pairs withheld).
    pub tags: BTreeSet<String>,
    /// `Some(true)` = mark read; `None` = untouched or withheld.
    pub mark_read: Option<bool>,
    pub flagged: Option<bool>,
    /// The numbered flag a `flag N` action asked for. Only ever set
    /// alongside `flagged: Some(true)`; `unflag` clears it with the flag.
    pub flag_color: Option<u8>,
    /// Physical move target, if exactly one distinct one was requested.
    pub move_to: Option<String>,
    /// `archive`: move to the account's archive folder unless the message
    /// sits in trash (withheld when a `move` target is also present).
    pub archive: bool,
    /// `delete`: expunge the message from the server for good (withheld
    /// when a `move` or an `archive` is also present).
    pub delete: bool,
    /// Declared-but-noop actions, rendered for display/logging.
    pub pending: Vec<String>,
    /// Human-readable conflict descriptions; non-empty ⇒ `conflict` tag set.
    pub conflicts: Vec<String>,
    /// Non-fatal notes, e.g. a rule trying to remove a manual tag.
    pub warnings: Vec<String>,
    /// How many rules fired.
    pub fired: usize,
    /// The keys `thread` actions chose. Messages sharing one join a thread.
    pub thread_keys: BTreeSet<String>,
}

/// Iteration cap — belt and braces; monotonic single-fire cannot loop.
const MAX_PASSES: usize = 100;

/// Capture environment from regex matches, feeding templates.
type Env = BTreeMap<String, String>;

// ---------------------------------------------------------------------------
// Compiled predicates
// ---------------------------------------------------------------------------

/// Which field a term targets; promoted fields avoid string comparison.
#[derive(Debug, Clone)]
enum Field {
    From,
    To,
    Cc,
    Subject,
    Body,
    Header(String),
}

impl Field {
    fn from_name(name: &str) -> Field {
        match name {
            "from" => Field::From,
            "to" => Field::To,
            "cc" => Field::Cc,
            "subject" => Field::Subject,
            "body" => Field::Body,
            other => Field::Header(other.to_string()),
        }
    }

    /// Calls `f` on each value of the field until one returns `true`.
    fn any_value(&self, facts: &MessageFacts, mut f: impl FnMut(&str) -> bool) -> bool {
        match self {
            Field::From => f(&facts.from_name) || f(&facts.from_addr),
            Field::To => f(&facts.to_addrs),
            Field::Cc => f(&facts.cc_addrs),
            Field::Subject => f(&facts.subject),
            Field::Body => f(&facts.body_text),
            Field::Header(name) => facts
                .headers
                .iter()
                .any(|(n, v)| n == name && f(v)),
        }
    }
}

/// A word/glob pattern precompiled to one case-insensitive regex that
/// covers both match modes in a single scan of the value:
/// whole-value (globs may cross segment boundaries there) or any word
/// segment (bounded by non-segment chars; segments are runs of
/// alphanumeric/`_`/`-`, so addresses split on `@`/`.`).
#[derive(Debug, Clone)]
enum TextPat {
    /// No glob chars: a case-insensitive literal scan (regex literal fast
    /// path — memmem speed) plus manual segment-boundary verification. The
    /// flags say which ends of the literal are segment characters: only
    /// those need a boundary, so `"Merged #"` finds `Merged #793`.
    Plain { re: Regex, bound_start: bool, bound_end: bool },
    /// Real glob: one boundary-aware regex over the value.
    Glob(Regex),
}

/// Segment character class (a segment is a run of these; addresses split
/// on `@`/`.`, prose on punctuation).
const SEG: &str = r"[\p{L}\p{N}_\-]";
const NOT_SEG: &str = r"[^\p{L}\p{N}_\-]";

fn is_seg_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

impl TextPat {
    /// Literal pattern (`*`/`?` have no glob meaning): word-bounded matcher.
    fn literal(needle: &str) -> TextPat {
        let re = Regex::new(&format!("(?i){}", regex::escape(needle)))
            .expect("escaped literal is a valid regex");
        TextPat::Plain {
            re,
            bound_start: needle.chars().next().is_some_and(is_seg_char),
            bound_end: needle.chars().next_back().is_some_and(is_seg_char),
        }
    }

    fn compile(pattern: &str) -> TextPat {
        if !pattern.contains('*') && !pattern.contains('?') {
            return TextPat::literal(pattern);
        }
        let mut whole = String::new(); // `*` crosses segment boundaries
        let mut seg = String::new(); // `*` stays within a segment
        for c in pattern.chars() {
            match c {
                '*' => {
                    whole.push_str(".*");
                    seg.push_str(SEG);
                    seg.push('*');
                }
                '?' => {
                    whole.push('.');
                    seg.push_str(SEG);
                }
                c => {
                    let escaped = regex::escape(&c.to_string());
                    whole.push_str(&escaped);
                    seg.push_str(&escaped);
                }
            }
        }
        let re = format!(
            r"(?i)(?:\A(?:{whole})\z)|(?:(?:\A|{NOT_SEG})(?:{seg})(?:{NOT_SEG}|\z))"
        );
        TextPat::Glob(Regex::new(&re).expect("escaped glob is always a valid regex"))
    }

    /// Full-word or glob matching per the doc: the whole value, or any word
    /// segment bounded by non-segment chars.
    fn matches(&self, value: &str) -> bool {
        match self {
            TextPat::Plain { re, bound_start, bound_end } => re.find_iter(value).any(|m| {
                let before = value[..m.start()].chars().next_back();
                let after = value[m.end()..].chars().next();
                !(*bound_start && before.is_some_and(is_seg_char))
                    && !(*bound_end && after.is_some_and(is_seg_char))
            }),
            TextPat::Glob(re) => re.is_match(value),
        }
    }
}

/// One named-list entry compiled for matching (all case-insensitive).
#[derive(Debug, Clone)]
enum ListMatcher {
    /// Bare/quoted partial: substring scan.
    Partial(Regex),
    /// Entry with `*`/`?`: same word/segment glob semantics as `field:value`.
    Glob(TextPat),
    /// `/…/` entry, and the anchored form a whole-value entry compiles to.
    Regex(Regex),
}

impl ListMatcher {
    fn compile(pattern: &ListPattern) -> ListMatcher {
        match pattern {
            ListPattern::Partial(p) => ListMatcher::Partial(
                Regex::new(&format!("(?i){}", regex::escape(p)))
                    .expect("escaped partial is a valid regex"),
            ),
            ListPattern::Glob(p) => ListMatcher::Glob(TextPat::compile(p)),
            ListPattern::Exact(p) => ListMatcher::Regex(
                Regex::new(&format!(r"(?i)\A{}\z", regex::escape(p)))
                    .expect("escaped literal is a valid regex"),
            ),
            ListPattern::Regex(p) => ListMatcher::Regex(
                // Validated at parse time; an invalid pattern (hand-built
                // AST) degrades to a never-matching literal.
                Regex::new(&format!("(?i){p}")).unwrap_or_else(|_| {
                    Regex::new(r"\z.\A").expect("never-match regex is valid")
                }),
            ),
        }
    }

    fn matches(&self, value: &str) -> bool {
        match self {
            ListMatcher::Partial(re) | ListMatcher::Regex(re) => re.is_match(value),
            ListMatcher::Glob(pat) => pat.matches(value),
        }
    }
}

#[derive(Debug, Clone)]
enum CPred {
    And(Vec<CPred>),
    Or(Vec<CPred>),
    Not(Box<CPred>),
    /// Bare word over from/subject/body.
    Word(TextPat),
    /// Bare quoted phrase over from/subject/body: word-bounded on both ends,
    /// like a bare word (`"your race"` does not match "your races").
    Phrase(TextPat),
    FieldPat(Field, TextPat),
    /// Case-insensitive substring on a field.
    FieldPhrase(Field, Regex),
    /// Case-insensitive whole-value match.
    FieldExact(Field, Regex),
    FieldRegex(Field, Regex),
    /// `flag:N` — flagged, and carrying that numbered flag.
    FlagColor(u8),
    Size(CmpOp, u64),
    Age(CmpOp, i64),
    Date(CmpOp, i64),
    Today,
    Is(FlagPred),
    HasAttachment,
    InFolder(String),
    HasTag(String),
    Account(String),
    /// `thread_id:<id>` — the conversation the message belongs to.
    ThreadId(i64),
    /// `id:<id>` — this one message.
    Id(i64),
    /// `thread:<term>` — index into the compiled thread-predicate table.
    Thread(usize),
    /// `addresslist:<NAME>`, resolved to its entries at compile time.
    /// Matched against the sender's name and address and the to/cc headers.
    AddressList(Vec<ListMatcher>),
    /// `subjectlist:<NAME>`, resolved to its entries at compile time.
    SubjectList(Vec<ListMatcher>),
}

/// Which thread ids currently satisfy each thread-scoped predicate;
/// indexed like the compiled thread-predicate table.
pub type ThreadTruth = Vec<std::collections::HashSet<i64>>;

/// Computes the truth table: a thread satisfies a predicate when any of its
/// messages does. `state` yields each message with its visible derived state.
fn thread_truth<'a>(
    preds: &[CPred],
    msgs: impl Iterator<Item = (&'a MessageFacts, &'a BTreeSet<String>, &'a BTreeSet<String>)>,
    now: i64,
) -> ThreadTruth {
    let mut truth: ThreadTruth = vec![Default::default(); preds.len()];
    for (facts, tags, folders) in msgs {
        for (i, pred) in preds.iter().enumerate() {
            if truth[i].contains(&facts.thread_id) {
                continue;
            }
            // Nested predicates cannot contain `thread:` (parser-enforced),
            // so Solo context is safe here.
            let ctx = Ctx { facts, now, tags, folders, preds, threads: ThreadCtx::Solo };
            if eval(pred, &ctx).is_some() {
                truth[i].insert(facts.thread_id);
            }
        }
    }
    truth
}

/// A query predicate compiled for repeated evaluation.
#[derive(Debug, Clone)]
pub struct CompiledPred {
    root: CPred,
    thread_preds: Vec<CPred>,
}

impl CompiledPred {
    /// `lists` resolves `addresslist:`/`subjectlist:` references — a name it
    /// does not define compiles to a never-matching predicate (callers
    /// validate with [`super::unknown_list_refs`] to report instead).
    pub fn compile(pred: &Pred, lists: &Lists) -> CompiledPred {
        let mut thread_preds = Vec::new();
        let root = compile_pred(pred, lists, &mut thread_preds);
        CompiledPred { root, thread_preds }
    }

    /// Evaluates against a single message's facts (derived state read from
    /// the facts themselves). `thread:` terms see only this message.
    pub fn matches(&self, facts: &MessageFacts, now: i64) -> Option<Env> {
        let ctx = Ctx {
            facts,
            now,
            tags: &facts.tags,
            folders: &facts.folders,
            preds: &self.thread_preds,
            threads: ThreadCtx::Solo,
        };
        eval(&self.root, &ctx)
    }

    /// Evaluates against a whole corpus so `thread:` terms see thread-mates:
    /// returns the ids of matching messages. Facts must carry their stored
    /// derived state (`load_facts_with_state`).
    pub fn matches_corpus(&self, all: &[(i64, MessageFacts)], now: i64) -> Vec<i64> {
        let truth = thread_truth(
            &self.thread_preds,
            all.iter().map(|(_, f)| (f, &f.tags, &f.folders)),
            now,
        );
        all.iter()
            .filter(|(_, facts)| {
                let ctx = Ctx {
                    facts,
                    now,
                    tags: &facts.tags,
                    folders: &facts.folders,
                    preds: &self.thread_preds,
                    threads: ThreadCtx::Table(&truth),
                };
                eval(&self.root, &ctx).is_some()
            })
            .map(|(id, _)| *id)
            .collect()
    }

    /// Builds the thread truth table from a stream of messages with their
    /// stored derived state — the streaming counterpart of the corpus pass
    /// inside `matches_corpus`, for evaluators that do not hold a corpus.
    pub fn thread_truth_over<'a>(
        &self,
        msgs: impl Iterator<Item = (&'a MessageFacts, &'a BTreeSet<String>, &'a BTreeSet<String>)>,
        now: i64,
    ) -> ThreadTruth {
        thread_truth(&self.thread_preds, msgs, now)
    }

    /// Single-message evaluation against a prebuilt thread truth table
    /// (`thread_truth_over`): the streaming counterpart of `matches_corpus`'s
    /// per-message pass.
    pub fn matches_with_threads(
        &self,
        facts: &MessageFacts,
        now: i64,
        truth: &ThreadTruth,
    ) -> bool {
        let ctx = Ctx {
            facts,
            now,
            tags: &facts.tags,
            folders: &facts.folders,
            preds: &self.thread_preds,
            threads: ThreadCtx::Table(truth),
        };
        eval(&self.root, &ctx).is_some()
    }
}

/// A term on one header (`list-id:github`, `message-id="<a@b>"`), compiled
/// to judge a single value. A caller holding a header's rows finds the
/// messages the term matches without building facts for each of them.
#[derive(Debug, Clone)]
pub struct HeaderTerm {
    /// The header, lowercased as the store keeps it.
    pub name: String,
    test: CPred,
}

impl HeaderTerm {
    /// `None` for anything but a term on a header.
    pub fn of(pred: &Pred) -> Option<HeaderTerm> {
        let (Pred::FieldGlob { field, .. }
        | Pred::FieldPhrase { field, .. }
        | Pred::FieldExact { field, .. }
        | Pred::FieldRegex { field, .. }) = pred
        else {
            return None;
        };
        let Field::Header(name) = Field::from_name(field) else { return None };
        let test = compile_pred(pred, &Lists::default(), &mut Vec::new());
        Some(HeaderTerm { name, test })
    }

    /// Whether one value of the header satisfies the term.
    pub fn matches(&self, value: &str) -> bool {
        match &self.test {
            CPred::FieldPat(_, pat) => pat.matches(value),
            CPred::FieldPhrase(_, re) | CPred::FieldExact(_, re) | CPred::FieldRegex(_, re) => {
                re.is_match(value)
            }
            _ => false,
        }
    }
}

fn compile_pred(pred: &Pred, lists: &Lists, thread_preds: &mut Vec<CPred>) -> CPred {
    /// Case-insensitive substring matcher.
    fn contains_re(needle: &str) -> Regex {
        Regex::new(&format!("(?i){}", regex::escape(needle))).expect("escaped needle is valid")
    }
    /// Case-insensitive whole-value matcher.
    fn exact_re(value: &str) -> Regex {
        Regex::new(&format!("(?i)^{}$", regex::escape(value))).expect("escaped value is valid")
    }

    match pred {
        Pred::And(ps) => {
            CPred::And(ps.iter().map(|p| compile_pred(p, lists, thread_preds)).collect())
        }
        Pred::Or(ps) => {
            CPred::Or(ps.iter().map(|p| compile_pred(p, lists, thread_preds)).collect())
        }
        Pred::Not(p) => CPred::Not(Box::new(compile_pred(p, lists, thread_preds))),
        Pred::Word(w) => CPred::Word(TextPat::compile(w)),
        Pred::Phrase(p) => CPred::Phrase(TextPat::literal(p)),
        Pred::FieldGlob { field, pattern } => {
            CPred::FieldPat(Field::from_name(field), TextPat::compile(pattern))
        }
        Pred::FieldPhrase { field, value } => {
            CPred::FieldPhrase(Field::from_name(field), contains_re(value))
        }
        Pred::FieldExact { field, value } => {
            CPred::FieldExact(Field::from_name(field), exact_re(value))
        }
        Pred::FieldRegex { field, regex, .. } => {
            CPred::FieldRegex(Field::from_name(field), regex.clone())
        }
        Pred::FlagColor(color) => CPred::FlagColor(*color),
        Pred::Size(op, v) => CPred::Size(*op, *v),
        Pred::Age(op, v) => CPred::Age(*op, *v),
        Pred::Date(op, v) => CPred::Date(*op, *v),
        Pred::Today => CPred::Today,
        Pred::Is(f) => CPred::Is(*f),
        Pred::HasAttachment => CPred::HasAttachment,
        Pred::InFolder(p) => CPred::InFolder(p.clone()),
        Pred::HasTag(t) => CPred::HasTag(t.clone()),
        Pred::Account(a) => CPred::Account(a.clone()),
        Pred::ThreadId(id) => CPred::ThreadId(*id),
        Pred::Id(id) => CPred::Id(*id),
        Pred::ThreadScope(inner) => {
            let compiled = compile_pred(inner, lists, thread_preds);
            thread_preds.push(compiled);
            CPred::Thread(thread_preds.len() - 1)
        }
        // An undefined name yields no matchers, so it never matches.
        Pred::AddressList(name) => CPred::AddressList(
            lists
                .address
                .get(name)
                .map(|l| l.patterns.iter().map(ListMatcher::compile).collect())
                .unwrap_or_default(),
        ),
        Pred::SubjectList(name) => CPred::SubjectList(
            lists
                .subject
                .get(name)
                .map(|l| l.patterns.iter().map(ListMatcher::compile).collect())
                .unwrap_or_default(),
        ),
    }
}

/// Evaluation context: base facts plus the derived overlay. During
/// classification the overlay grows; queries point it at the stored state.
struct Ctx<'a> {
    facts: &'a MessageFacts,
    now: i64,
    tags: &'a BTreeSet<String>,
    folders: &'a BTreeSet<String>,
    /// Compiled thread-predicate table (targets of `CPred::Thread`).
    preds: &'a [CPred],
    threads: ThreadCtx<'a>,
}

#[derive(Clone, Copy)]
enum ThreadCtx<'a> {
    /// Single-message evaluation: the thread is just this message.
    Solo,
    /// Round-frozen truth table over the whole corpus.
    Table(&'a ThreadTruth),
}

fn eval(pred: &CPred, ctx: &Ctx<'_>) -> Option<Env> {
    let facts = ctx.facts;
    match pred {
        CPred::And(parts) => {
            let mut env = Env::new();
            for p in parts {
                env.extend(eval(p, ctx)?);
            }
            Some(env)
        }
        CPred::Or(parts) => parts.iter().find_map(|p| eval(p, ctx)),
        CPred::Not(inner) => match eval(inner, ctx) {
            Some(_) => None,
            None => Some(Env::new()),
        },
        CPred::Word(pat) => [&facts.from_name, &facts.from_addr, &facts.subject, &facts.body_text]
            .iter()
            .any(|f| pat.matches(f))
            .then(Env::new),
        CPred::Phrase(pat) => [&facts.from_name, &facts.from_addr, &facts.subject, &facts.body_text]
            .iter()
            .any(|f| pat.matches(f))
            .then(Env::new),
        CPred::FieldPat(field, pat) => {
            field.any_value(facts, |v| pat.matches(v)).then(Env::new)
        }
        CPred::FieldPhrase(field, re) | CPred::FieldExact(field, re) => {
            field.any_value(facts, |v| re.is_match(v)).then(Env::new)
        }
        CPred::FieldRegex(field, regex) => {
            let mut env = None;
            field.any_value(facts, |value| {
                if let Some(caps) = regex.captures(value) {
                    let mut e = Env::new();
                    for i in 1..caps.len() {
                        if let Some(m) = caps.get(i) {
                            e.insert(i.to_string(), m.as_str().to_string());
                        }
                    }
                    for name in regex.capture_names().flatten() {
                        if let Some(m) = caps.name(name) {
                            e.insert(name.to_string(), m.as_str().to_string());
                        }
                    }
                    env = Some(e);
                    true
                } else {
                    false
                }
            });
            env
        }
        CPred::FlagColor(color) => {
            (facts.flagged && facts.flag_color == *color).then(Env::new)
        }
        CPred::Size(op, bytes) => cmp(facts.size_bytes as i64, *op, *bytes as i64).then(Env::new),
        CPred::Age(op, seconds) => cmp(ctx.now - facts.date, *op, *seconds).then(Env::new),
        CPred::Date(op, epoch) => cmp(facts.date, *op, *epoch).then(Env::new),
        CPred::Today => {
            let (start, end) = super::local_day(ctx.now);
            (start..end).contains(&facts.date).then(Env::new)
        }
        CPred::Is(flag) => {
            let hit = match flag {
                FlagPred::Read => facts.seen,
                FlagPred::Unread => !facts.seen,
                FlagPred::Flagged => facts.flagged,
                FlagPred::Answered => facts.answered,
                FlagPred::Draft => facts.draft,
            };
            hit.then(Env::new)
        }
        CPred::HasAttachment => facts.has_attachment.then(Env::new),
        CPred::InFolder(path) => {
            // Also matches descendants, so a group node like "Work" covers "Work/Alpha".
            let hit = |f: &str| {
                f == path || (f.len() > path.len() && f.as_bytes()[path.len()] == b'/' && f.starts_with(path.as_str()))
            };
            (ctx.folders.iter().any(|f| hit(f)) || hit(&facts.server_folder)).then(Env::new)
        }
        CPred::HasTag(tag) => ctx.tags.contains(tag).then(Env::new),
        CPred::Account(name) => facts.account.eq_ignore_ascii_case(name).then(Env::new),
        CPred::ThreadId(id) => (facts.thread_id == *id).then(Env::new),
        CPred::Id(id) => (facts.id == *id).then(Env::new),
        // Scoped captures don't feed templates: always an empty env.
        CPred::Thread(i) => match ctx.threads {
            ThreadCtx::Table(truth) => truth[*i].contains(&facts.thread_id).then(Env::new),
            ThreadCtx::Solo => eval(&ctx.preds[*i], ctx).map(|_| Env::new()),
        },
        // The same text `from:`, `to:` and `cc:` read: the sender's name
        // as well as the sender's address, and the to/cc headers as they
        // were written, names and all.
        CPred::AddressList(matchers) => {
            [&facts.from_name, &facts.from_addr, &facts.to_addrs, &facts.cc_addrs]
                .iter()
                .any(|f| matchers.iter().any(|m| m.matches(f)))
                .then(Env::new)
        }
        CPred::SubjectList(matchers) => {
            matchers.iter().any(|m| m.matches(&facts.subject)).then(Env::new)
        }
    }
}

// ---------------------------------------------------------------------------
// Compiled ruleset + classification
// ---------------------------------------------------------------------------

/// Per-message evaluation state: the derived overlay plus accumulators.
struct WorkState {
    /// Overlay tags, seeded with the facts' stored (manual) tags — visible
    /// to predicates, not re-emitted as derived.
    tags: BTreeSet<String>,
    folders: BTreeSet<String>,
    fired: Vec<bool>,
    fired_count: usize,
    // Each contested action keeps the highest `priority` among the rules
    // that asked for it; `finalize` lets the higher priority win.
    marks: BTreeMap<bool, i32>,
    flags: BTreeMap<Option<u8>, i32>,
    moves: BTreeMap<String, i32>,
    archive: Option<i32>,
    delete: Option<i32>,
    tags_added: BTreeMap<String, i32>,
    tags_removed: BTreeMap<String, i32>,
    pending: Vec<String>,
    thread_keys: BTreeSet<String>,
}

impl WorkState {
    fn new(facts: &MessageFacts, rule_count: usize) -> WorkState {
        let mut folders = BTreeSet::new();
        if !facts.server_folder.is_empty() {
            folders.insert(facts.server_folder.clone());
        }
        WorkState {
            tags: facts.tags.clone(),
            folders,
            fired: vec![false; rule_count],
            fired_count: 0,
            marks: BTreeMap::new(),
            flags: BTreeMap::new(),
            moves: BTreeMap::new(),
            archive: None,
            delete: None,
            tags_added: BTreeMap::new(),
            tags_removed: BTreeMap::new(),
            pending: Vec::new(),
            thread_keys: BTreeSet::new(),
        }
    }

    fn apply(&mut self, actions: &[Action], priority: i32, env: &Env, facts: &MessageFacts) {
        for action in actions {
            match action {
                Action::File(t, _) => {
                    let path = folder_path(t, env, facts);
                    // An all-separator template (`file "/"`) normalizes to
                    // nothing — not a placement.
                    if !path.is_empty() {
                        self.folders.insert(path);
                    }
                }
                Action::Move(t) => {
                    // An empty target (`move "/"`, a capture that expanded
                    // to nothing) names no folder to move to.
                    let path = folder_path(t, env, facts);
                    if !path.is_empty() {
                        raise(&mut self.moves, path, priority);
                    }
                }
                Action::Archive => self.archive = self.archive.max(Some(priority)),
                Action::Delete => self.delete = self.delete.max(Some(priority)),
                Action::Tag(ops) => {
                    for op in ops {
                        if op.add {
                            raise(&mut self.tags_added, op.name.clone(), priority);
                            // Additions are visible to later matching.
                            self.tags.insert(op.name.clone());
                        } else {
                            // Removals are deferred: never retract facts.
                            raise(&mut self.tags_removed, op.name.clone(), priority);
                        }
                    }
                }
                Action::Mark(read) => {
                    raise(&mut self.marks, *read, priority);
                }
                Action::Flag(color) => {
                    raise(&mut self.flags, *color, priority);
                }
                Action::Drop => self.pending.push("drop".to_string()),
                Action::Forward(addr) => self.pending.push(format!("forward {addr}")),
                Action::Notify(t) => {
                    let msg = t
                        .as_ref()
                        .map(|t| expand(t, env, facts))
                        .unwrap_or_else(|| format!("{}: {}", facts.from_addr, facts.subject));
                    self.pending.push(format!("notify {msg}"));
                }
                Action::Sound(name) => self.pending.push(format!("sound {name}")),
                Action::Script(script) => self.pending.push(format!("script {script}")),
                // The Dock badge is answered over the corpus by the badge
                // rules, not from a per-message outcome.
                Action::Dot(_) | Action::Count(_) => {}
                Action::Thread(t) => {
                    // A key whose capture came out empty is only its
                    // literal text, which would join every message the
                    // rule matched into one thread.
                    let filled = t.references().all(|name| match env.get(name) {
                        Some(value) => !value.is_empty(),
                        None => !template_field(name, facts).is_empty(),
                    });
                    let key = expand(t, env, facts);
                    let key = key.trim();
                    if filled && !key.is_empty() {
                        self.thread_keys.insert(key.to_string());
                    }
                }
            }
        }
    }

    /// Conflict resolution and outcome assembly. Where rules disagree, only
    /// the highest priority among them is weighed; a conflict is what is left
    /// when rules of that one priority still disagree.
    fn finalize(mut self, facts: &MessageFacts) -> Outcome {
        let mut conflicts = Vec::new();
        let marks = highest(self.marks);
        let mark_read = match marks.as_slice() {
            [_, _] => {
                conflicts.push("mark read vs mark unread".to_string());
                None
            }
            _ => marks.first().copied(),
        };
        let flags = highest(self.flags);
        let (flagged, flag_color) = match flags.as_slice() {
            [] => (None, None),
            // Unflagging takes the number with it: a message that is
            // not flagged carries no numbered flag either.
            [None] => (Some(false), Some(0)),
            [Some(color)] => (Some(true), Some(*color)),
            _ => {
                conflicts.push(flags.iter().map(describe_flag_action).collect::<Vec<_>>().join(" vs "));
                (None, None)
            }
        };
        // A move, an archive and a delete all decide where the message ends
        // up, so they compete as one: only the highest priority among them
        // is weighed.
        let place = self.moves.values().copied().chain(self.archive).chain(self.delete).max();
        let moves: Vec<String> =
            self.moves.into_iter().filter(|(_, p)| Some(*p) == place).map(|(target, _)| target).collect();
        let archive = self.archive.is_some() && self.archive == place;
        let delete = self.delete.is_some() && self.delete == place;
        let move_to = match moves.len() {
            0 | 1 => moves.into_iter().next(),
            _ => {
                conflicts.push(format!("multiple move targets: {}", moves.join(", ")));
                None
            }
        };
        // Archive and an explicit move are both physical moves; requesting
        // both is a conflict and neither happens.
        let (move_to, archive) = match (move_to, archive) {
            (Some(target), true) => {
                conflicts.push(format!("archive vs move {target}"));
                (None, false)
            }
            resolved => resolved,
        };
        // A delete cannot be taken back, so one that meets a request to
        // keep the message somewhere is read as a mistake: neither happens.
        let (move_to, archive, delete) = match (move_to, archive, delete) {
            (Some(target), _, true) => {
                conflicts.push(format!("delete vs move {target}"));
                (None, false, false)
            }
            (None, true, true) => {
                conflicts.push("delete vs archive".to_string());
                (None, false, false)
            }
            resolved => resolved,
        };
        let both: Vec<(String, i32, i32)> = self
            .tags_added
            .iter()
            .filter_map(|(tag, &add)| self.tags_removed.get(tag).map(|&remove| (tag.clone(), add, remove)))
            .collect();
        for (tag, add, remove) in both {
            if add == remove {
                conflicts.push(format!("tag +{tag} vs tag -{tag}"));
            }
            if add <= remove {
                self.tags_added.remove(&tag);
            }
            if remove <= add {
                self.tags_removed.remove(&tag);
            }
        }
        // Rules cannot remove manual tags — surface it instead of silently
        // doing nothing (the store protects manual rows regardless).
        let mut warnings = Vec::new();
        for tag in self.tags_removed.keys().filter(|t| facts.tags.contains(*t)) {
            warnings.push(format!("rule tried to remove manual tag `{tag}`; kept"));
        }
        let mut tags: BTreeSet<String> =
            self.tags_added.into_keys().filter(|tag| !self.tags_removed.contains_key(tag)).collect();
        if !conflicts.is_empty() {
            tags.insert(CONFLICT_TAG.to_string());
        }

        Outcome {
            placements: self.folders,
            tags,
            mark_read,
            flagged,
            flag_color,
            move_to,
            archive,
            delete,
            pending: self.pending,
            conflicts,
            warnings,
            fired: self.fired_count,
            thread_keys: self.thread_keys,
        }
    }
}

/// Records that a rule of `priority` asked for `key`, keeping the highest.
fn raise<K: Ord>(asked: &mut BTreeMap<K, i32>, key: K, priority: i32) {
    let held = asked.entry(key).or_insert(priority);
    *held = (*held).max(priority);
}

/// What the rules of the highest priority asked for.
fn highest<K: Ord>(asked: BTreeMap<K, i32>) -> Vec<K> {
    let Some(top) = asked.values().copied().max() else {
        return Vec::new();
    };
    asked.into_iter().filter(|(_, priority)| *priority == top).map(|(key, _)| key).collect()
}

/// A ruleset compiled once, cheap to run over many messages.
pub struct CompiledRules<'a> {
    rules: Vec<(u64, CPred, &'a [Action], i32)>,
    thread_preds: Vec<CPred>,
}

impl<'a> CompiledRules<'a> {
    pub fn compile(rules: &'a RuleSet) -> CompiledRules<'a> {
        let mut thread_preds = Vec::new();
        let rules = rules
            .rules
            .iter()
            .map(|r| {
                (
                    r.id,
                    compile_pred(&r.pred, &rules.lists, &mut thread_preds),
                    r.actions.as_slice(),
                    r.priority,
                )
            })
            .collect();
        CompiledRules { rules, thread_preds }
    }

    /// Classifies a whole corpus with cross-message (`thread:`) support:
    /// rounds against a frozen thread-truth snapshot, re-frozen between
    /// rounds, until a round fires nothing (semi-naive fixpoint).
    pub fn classify_all(
        &self,
        all: &[(i64, MessageFacts)],
        now: i64,
    ) -> Vec<(i64, Outcome)> {
        let everyone: Vec<Vec<usize>> =
            vec![(0..all.len()).collect(); self.rules.len()];
        let no_fixed: ThreadTruth = vec![Default::default(); self.thread_preds.len()];
        self.classify_narrowed(all, &everyone, &no_fixed, now)
    }

    /// [`Self::classify_all`] restricted to pre-narrowed candidates: rule
    /// `idx` is only ever evaluated against `candidates[idx]` (indices into
    /// `all`, each a sound superset of the rule's possible matches), and
    /// each `thread:` scope's truth is the union of the recomputed
    /// active-set contribution and `fixed_truth` (threads satisfied by
    /// messages outside `all`, whose state cannot change during the run).
    pub fn classify_narrowed(
        &self,
        all: &[(i64, MessageFacts)],
        candidates: &[Vec<usize>],
        fixed_truth: &ThreadTruth,
        now: i64,
    ) -> Vec<(i64, Outcome)> {
        let mut states: Vec<WorkState> =
            all.iter().map(|(_, f)| WorkState::new(f, self.rules.len())).collect();

        for _round in 0..MAX_PASSES {
            // Freeze this round's thread truth from current derived state.
            let mut truth = thread_truth(
                &self.thread_preds,
                all.iter()
                    .zip(states.iter())
                    .map(|((_, f), st)| (f, &st.tags, &st.folders)),
                now,
            );
            for (table, fixed) in truth.iter_mut().zip(fixed_truth) {
                table.extend(fixed.iter().copied());
            }
            let matched = self.match_round(all, candidates, &states, &truth, now);
            // Join: rules in index order, so each message takes its matched
            // rules' actions in the order the rules are listed.
            let mut any = false;
            for (idx, hits) in matched.into_iter().enumerate() {
                let (_, _, actions, priority) = self.rules[idx];
                for (member, env) in hits {
                    let state = &mut states[member];
                    state.fired[idx] = true;
                    state.fired_count += 1;
                    any = true;
                    state.apply(actions, priority, &env, &all[member].1);
                }
            }
            if !any {
                break;
            }
        }

        all.iter()
            .zip(states)
            .map(|((id, facts), state)| (*id, state.finalize(facts)))
            .collect()
    }

    /// The match half of a round: for every rule, the candidates it has not
    /// fired on that match it now, with their captures. Nothing is written,
    /// so rules run on worker threads side by side, each over its own
    /// candidate set. Workers take the next unclaimed rule until none is
    /// left, which spreads one heavy rule and many light ones evenly.
    fn match_round(
        &self,
        all: &[(i64, MessageFacts)],
        candidates: &[Vec<usize>],
        states: &[WorkState],
        truth: &ThreadTruth,
        now: i64,
    ) -> Vec<Vec<(usize, Env)>> {
        let match_rule = |idx: usize| -> Vec<(usize, Env)> {
            let pred = &self.rules[idx].1;
            candidates[idx]
                .iter()
                .filter(|&&member| !states[member].fired[idx])
                .filter_map(|&member| {
                    let state = &states[member];
                    let ctx = Ctx {
                        facts: &all[member].1,
                        now,
                        tags: &state.tags,
                        folders: &state.folders,
                        preds: &self.thread_preds,
                        threads: ThreadCtx::Table(truth),
                    };
                    eval(pred, &ctx).map(|env| (member, env))
                })
                .collect()
        };

        let work: usize = candidates.iter().map(Vec::len).sum();
        let workers = match_workers(self.rules.len(), work);
        if workers <= 1 {
            return (0..self.rules.len()).map(match_rule).collect();
        }

        let next = AtomicUsize::new(0);
        let mut matched: Vec<Vec<(usize, Env)>> = vec![Vec::new(); self.rules.len()];
        std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|_| {
                    scope.spawn(|| {
                        let mut done = Vec::new();
                        loop {
                            let idx = next.fetch_add(1, Ordering::Relaxed);
                            if idx >= self.rules.len() {
                                break done;
                            }
                            done.push((idx, match_rule(idx)));
                        }
                    })
                })
                .collect();
            for handle in handles {
                for (idx, hits) in handle.join().expect("rule match worker panicked") {
                    matched[idx] = hits;
                }
            }
        });
        matched
    }

    /// Classifies one message in isolation; `thread:` terms see only it.
    /// `now` is the reference time for `age` predicates (unix seconds).
    pub fn classify(&self, facts: &MessageFacts, now: i64) -> Outcome {
        let all = [(0i64, facts.clone())];
        self.classify_all(&all, now).pop().expect("one input yields one outcome").1
    }
}

/// Below this many (rule, message) checks in a round, starting threads
/// costs more than the checks they would share out.
const PARALLEL_MIN_CHECKS: usize = 256;

/// How many threads a round's match half runs on: one per core, never more
/// than there are rules, and one when the round is too small to split.
fn match_workers(rules: usize, checks: usize) -> usize {
    if checks < PARALLEL_MIN_CHECKS {
        return 1;
    }
    std::thread::available_parallelism().map_or(1, |n| n.get()).min(rules)
}

/// One-shot classification. Compiles the ruleset first — for repeated use
/// (many messages) build a [`CompiledRules`] once instead.
pub fn classify(rules: &RuleSet, facts: &MessageFacts, now: i64) -> Outcome {
    CompiledRules::compile(rules).classify(facts, now)
}

/// One-shot corpus classification with `thread:` support.
pub fn classify_all(
    rules: &RuleSet,
    all: &[(i64, MessageFacts)],
    now: i64,
) -> Vec<(i64, Outcome)> {
    CompiledRules::compile(rules).classify_all(all, now)
}

/// One-shot predicate evaluation. For repeated use build a
/// [`CompiledPred`] once instead.
pub fn eval_pred(pred: &Pred, lists: &Lists, facts: &MessageFacts, now: i64) -> Option<Env> {
    CompiledPred::compile(pred, lists).matches(facts, now)
}

fn cmp(left: i64, op: CmpOp, right: i64) -> bool {
    match op {
        CmpOp::Lt => left < right,
        CmpOp::Le => left <= right,
        CmpOp::Gt => left > right,
        CmpOp::Ge => left >= right,
    }
}

/// The promoted field a template names, for a reference no capture
/// defines. Validated at parse time: any other name is a capture.
fn template_field<'a>(name: &str, facts: &'a MessageFacts) -> &'a str {
    match name {
        "from" => &facts.from_addr,
        "to" => &facts.to_addrs,
        "cc" => &facts.cc_addrs,
        "subject" => &facts.subject,
        "body" => &facts.body_text,
        _ => "",
    }
}

fn expand(template: &Template, env: &Env, facts: &MessageFacts) -> String {
    let mut out = String::new();
    for part in &template.parts {
        match part {
            TplPart::Lit(s) => out.push_str(s),
            TplPart::Ref(name) => {
                match env.get(name) {
                    Some(v) => out.push_str(v),
                    None => out.push_str(template_field(name, facts)),
                }
            }
        }
    }
    out
}

/// Expands a folder-path template and normalizes it: `/` is the hierarchy
/// separator, so repeated separators collapse and leading/trailing ones
/// fall away (`GH2//${owner}//` files under `GH2/<owner>` like the same path
/// written with single separators would).
fn folder_path(template: &Template, env: &Env, facts: &MessageFacts) -> String {
    normalize_folder_path(&expand(template, env, facts))
}

/// The normalization half of [`folder_path`], over an already-expanded path.
/// A path a rule states literally goes through here too, so a declared
/// folder and the placements filed into it land on one spelling.
pub fn normalize_folder_path(path: &str) -> String {
    let trimmed = path.trim_matches('/');
    if trimmed.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(trimmed.len());
    let mut in_sep = false;
    for c in trimmed.chars() {
        if c == '/' {
            in_sep = true;
        } else {
            if in_sep {
                out.push('/');
                in_sep = false;
            }
            out.push(c);
        }
    }
    out
}
