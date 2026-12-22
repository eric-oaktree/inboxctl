//! Rules engine: the one-line rule/query language from dev/rule-language.md.
//!
//! `parse` turns rule text into the AST defined here; `eval` runs an
//! unordered, RETE-style fixpoint over a message's facts. Rules have no
//! names and no order — identity is a content hash of the normalized text.

pub mod eval;
pub mod lines;
pub mod marks;
pub mod messages;
pub mod parse;
pub mod scan;

use regex::Regex;

use super::color::Rgb;

/// Tag automatically attached when a message's actions conflict.
pub const CONFLICT_TAG: &str = "conflict";

#[derive(Debug, Clone, PartialEq)]
pub struct Rule {
    /// Content hash of the normalized rule text — the rule's identity.
    pub id: u64,
    /// The rule as written (trimmed).
    pub text: String,
    pub pred: Pred,
    pub actions: Vec<Action>,
    /// `priority <n>`, 0 when the rule names none. When rules disagree on
    /// one message, the actions of the higher priority win; a conflict is
    /// left only between rules of the same priority.
    pub priority: i32,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct RuleSet {
    pub rules: Vec<Rule>,
    pub lists: Lists,
}

/// One entry of a named list. `subjectlist` entries written in the rules
/// file are substring partials when bare, globs when they carry `*`/`?`,
/// and regexes inside `/…/`. An address-list file spells its entries
/// differently, as a word match, a whole-value `Exact`, or a regex, and
/// they compile to the same matchers. All case-insensitive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListPattern {
    Partial(String),
    Glob(String),
    Regex(String),
    /// The whole value equals this text.
    Exact(String),
}

/// A named list of sender patterns, matched by `addresslist:<NAME>`
/// against the same text `from:`, `to:` and `cc:` read: the sender's name,
/// the sender's address, and the to/cc headers. Read from its own file
/// under `$XDG_CONFIG_HOME/inboxctl/addresslists/` (see
/// the program's address-list files).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AddressList {
    pub name: String,
    pub patterns: Vec<ListPattern>,
}

/// A named list of subject partials, matched by `subjectlist:<NAME>`
/// against the subject.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubjectList {
    pub name: String,
    pub patterns: Vec<ListPattern>,
}

/// The named lists a ruleset matches against, keyed by name. Subject lists
/// are defined in the rules file; address lists are read from their own
/// files and put here by the program that owns those files.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Lists {
    pub address: std::collections::BTreeMap<String, AddressList>,
    pub subject: std::collections::BTreeMap<String, SubjectList>,
}

/// Collects every `addresslist:`/`subjectlist:` reference in `pred` that
/// `lists` does not define, as `addresslist:<NAME>`-style strings.
/// The local calendar day holding `now`, as unix seconds: its first second
/// and the first second of the next day. A day a clock change shortens or
/// stretches keeps its true length; a midnight the change skips starts the
/// day at the first instant that exists.
pub fn local_day(now: i64) -> (i64, i64) {
    use chrono::{Local, TimeZone};
    let Some(instant) = Local.timestamp_opt(now, 0).earliest() else {
        let start = now - now.rem_euclid(86_400);
        return (start, start + 86_400);
    };
    let day = instant.date_naive();
    let start_of = |date: chrono::NaiveDate| {
        let midnight = date.and_hms_opt(0, 0, 0).expect("midnight is valid");
        Local
            .from_local_datetime(&midnight)
            .earliest()
            // No midnight that day: the clock jumped past it. The first
            // hour that exists is the start of the day.
            .or_else(|| Local.from_local_datetime(&(midnight + chrono::Duration::hours(1))).earliest())
            .map_or(midnight.and_utc().timestamp(), |local| local.timestamp())
    };
    let next = day.succ_opt().unwrap_or(day);
    (start_of(day), start_of(next))
}

pub fn unknown_list_refs(pred: &Pred, lists: &Lists) -> Vec<String> {
    let mut missing = Vec::new();
    collect_unknown_list_refs(pred, lists, true, &mut missing);
    missing
}

/// [`unknown_list_refs`] over the subject lists alone. Address lists are
/// files the rules file does not define, and one a reader has yet to write
/// is not a rules-file error, so the file's own check skips them.
pub fn unknown_subject_list_refs(pred: &Pred, lists: &Lists) -> Vec<String> {
    let mut missing = Vec::new();
    collect_unknown_list_refs(pred, lists, false, &mut missing);
    missing
}

fn collect_unknown_list_refs(pred: &Pred, lists: &Lists, address: bool, out: &mut Vec<String>) {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => {
            ps.iter().for_each(|p| collect_unknown_list_refs(p, lists, address, out));
        }
        Pred::Not(p) => collect_unknown_list_refs(p, lists, address, out),
        Pred::AddressList(name) if address && !lists.address.contains_key(name) => {
            out.push(format!("addresslist:{name}"));
        }
        Pred::SubjectList(name) if !lists.subject.contains_key(name) => {
            out.push(format!("subjectlist:{name}"));
        }
        _ => {}
    }
}

/// What message facts a ruleset can read during classification: drives
/// selective loading in the store, so a classify run never materializes
/// data no rule looks at (bodies and headers dominate load cost).
///
/// The analysis is conservative: anything a predicate *could* read counts,
/// including inside `thread:` scopes and negations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactNeeds {
    /// Header fields any rule can match.
    pub headers: HeaderNeeds,
    /// Body-text access.
    pub bodies: BodyNeeds,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HeaderNeeds {
    /// Every header row (`list-id`, `references`, … — all of them).
    All,
    /// Only these downcased field names.
    Only(std::collections::BTreeSet<String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyNeeds {
    /// No rule reads body text.
    None,
    /// Every body-reading rule carries a positive text term (a bare word or
    /// phrase) that must match somewhere in from/subject/body for the rule
    /// to fire, so a message can only need its body when it matches one of
    /// these FTS5 phrase queries (a superset of the term's matcher; see
    /// `dev/rule-language.md` and the query planner's pushdown notes).
    /// Bodies load for the union of the gates' matches and nothing else.
    Gated(Vec<String>),
    /// Some rule can read body text without a gating term.
    All,
}

impl FactNeeds {
    /// Reads everything: what whole-corpus query evaluation needs.
    pub fn everything() -> FactNeeds {
        FactNeeds { headers: HeaderNeeds::All, bodies: BodyNeeds::All }
    }
}

/// Promoted fields stored as message columns; every other field name is a
/// header lookup (mirrors the evaluator's `Field::from_name`).
const PROMOTED: &[&str] = &["from", "to", "cc", "subject", "body"];

fn is_promoted(field: &str) -> bool {
    PROMOTED.contains(&field)
}

/// True when the pattern can act as an FTS gate: no glob characters (FTS
/// phrases cannot express them) and at least one tokenizer character (a
/// phrase with zero tokens matches nothing — not a sound superset).
fn fts_gate(pattern: &str) -> Option<String> {
    if pattern.is_empty() || pattern.contains('*') || pattern.contains('?') {
        return None;
    }
    let tokenizable =
        pattern.chars().any(|c| c.is_alphanumeric() || c == '_' || c == '-');
    if !tokenizable {
        return None;
    }
    // A quoted FTS5 phrase: embedded quotes doubled, no other escaping.
    Some(format!("\"{}\"", pattern.replace('"', "\"\"")))
}

/// Computes what the ruleset can read.
pub fn fact_needs(rules: &RuleSet) -> FactNeeds {
    let mut headers = std::collections::BTreeSet::new();
    let mut bodies = BodyNeeds::None;
    let mut gates: Vec<String> = Vec::new();

    for rule in &rules.rules {
        let mut reads_body = false;
        collect_needs(&rule.pred, &mut headers, &mut reads_body);
        if !reads_body {
            continue;
        }
        // A thread-scoped predicate reading body is evaluated over the whole
        // corpus during truth computation — no gate can bound that.
        let gate = if thread_scope_reads_body(&rule.pred) {
            None
        } else {
            gate_of(&rule.pred)
        };
        match gate {
            Some(g) => gates.push(g),
            None => bodies = BodyNeeds::All,
        }
    }

    if bodies == BodyNeeds::All {
        return FactNeeds { headers: HeaderNeeds::Only(headers), bodies };
    }
    let bodies = if gates.is_empty() {
        BodyNeeds::None
    } else {
        BodyNeeds::Gated(gates)
    };
    FactNeeds { headers: HeaderNeeds::Only(headers), bodies }
}

/// Collects header field names and body-text reads.
fn collect_needs(
    pred: &Pred,
    headers: &mut std::collections::BTreeSet<String>,
    reads_body: &mut bool,
) {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => {
            for p in ps {
                collect_needs(p, headers, reads_body);
            }
        }
        Pred::Not(p) => collect_needs(p, headers, reads_body),
        Pred::Word(_) | Pred::Phrase(_) => *reads_body = true,
        Pred::FieldGlob { field, .. }
        | Pred::FieldPhrase { field, .. }
        | Pred::FieldExact { field, .. }
        | Pred::FieldRegex { field, .. } => {
            if field == "body" {
                *reads_body = true;
            } else if !is_promoted(field) {
                headers.insert(field.clone());
            }
        }
        Pred::ThreadScope(inner) => collect_needs(inner, headers, reads_body),
        Pred::Size(..)
        | Pred::Age(..)
        | Pred::Date(..)
        | Pred::Today
        | Pred::Is(_)
        | Pred::ThreadId(_)
        | Pred::Id(_)
        | Pred::FlagColor(_)
        | Pred::HasAttachment
        | Pred::InFolder(_)
        | Pred::HasTag(_)
        | Pred::Account(_)
        | Pred::AddressList(_)
        | Pred::SubjectList(_) => {}
    }
}

/// Every `thread:` scope's inner predicate across the ruleset, in the same
/// depth-first, rule-by-rule order `CompiledRules::compile` assigns thread
/// predicate indices — index `i` here is thread predicate `i` there (nested
/// scopes cannot occur; the parser rejects them).
pub fn thread_scopes(rules: &RuleSet) -> Vec<&Pred> {
    fn walk<'a>(pred: &'a Pred, out: &mut Vec<&'a Pred>) {
        match pred {
            Pred::And(ps) | Pred::Or(ps) => ps.iter().for_each(|p| walk(p, out)),
            Pred::Not(p) => walk(p, out),
            Pred::ThreadScope(inner) => out.push(inner),
            _ => {}
        }
    }
    let mut out = Vec::new();
    for rule in &rules.rules {
        walk(&rule.pred, &mut out);
    }
    out
}

/// Whether the predicate reads stored derived state (`tag:`/`in:`), which
/// the fact loader leaves empty — callers evaluating one message's facts
/// have to fill it in themselves.
pub fn reads_state(pred: &Pred) -> bool {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().any(reads_state),
        Pred::Not(p) => reads_state(p),
        Pred::HasTag(_) | Pred::InFolder(_) => true,
        _ => false,
    }
}

/// Whether the predicate contains a `thread:` scope anywhere. Queries that
/// have to be answerable from one message's facts reject it.
pub fn contains_thread_scope(pred: &Pred) -> bool {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().any(contains_thread_scope),
        Pred::Not(p) => contains_thread_scope(p),
        Pred::ThreadScope(_) => true,
        _ => false,
    }
}

/// The folder paths the ruleset names outright: every `file` target written
/// as literal text, sorted and deduplicated. These folders exist because a
/// rule names them, so they stay in the folder list while nothing matches.
///
/// A templated target (`file GH/${owner}/${repo}`) is not a path until a
/// message expands it, so it is not declared — those folders still appear
/// with the first message filed into them.
pub fn declared_folders(rules: &RuleSet) -> Vec<String> {
    let mut paths: Vec<String> = rules
        .rules
        .iter()
        .flat_map(|rule| &rule.actions)
        .filter_map(|action| match action {
            Action::File(template, _) => literal_template(template),
            _ => None,
        })
        .map(|path| eval::normalize_folder_path(&path))
        .filter(|path| !path.is_empty())
        .collect();
    paths.sort();
    paths.dedup();
    paths
}

/// One `file` action that asked for a `sort` or a `limit`, as the folder
/// list needs it: which paths the action names, how to rank them and how
/// many to keep.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderRanking {
    /// The template as a path pattern, one entry per `/`-separated segment.
    /// A segment is the literal chunks it was written with, in order, with
    /// a `${…}` standing between them: `GH-${org}` is `["GH-", ""]`, and a
    /// segment that is nothing but a reference is `["", ""]`.
    pub shape: Vec<Vec<String>>,
    pub sort: Option<FolderSort>,
    pub limit: Option<u32>,
}

impl FolderRanking {
    /// Whether `path` is one of the folders this action names.
    pub fn matches(&self, path: &str) -> bool {
        shape_matches(&self.shape, path)
    }
}

/// Whether `path` is one of the folders a template of this shape names.
fn shape_matches(shape: &[Vec<String>], path: &str) -> bool {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.len() != shape.len() {
        return false;
    }
    segments.iter().zip(shape).all(|(segment, chunks)| segment_matches(segment, chunks))
}

/// How one `file` action asked its folders' sidebar rows to be drawn:
/// which paths it names, and the colors it named for them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderPainting {
    /// The template as a path pattern, shaped like [`FolderRanking::shape`].
    pub shape: Vec<Vec<String>>,
    pub paint: FolderPaint,
}

/// The colors a folder's sidebar row is drawn in. Either half is left
/// to the theme when no rule named it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub struct FolderPaint {
    /// The folder's name.
    pub text: Option<Rgb>,
    /// The fill behind the whole row.
    pub background: Option<Rgb>,
}

impl FolderPaint {
    /// Whether any color was named at all.
    pub fn is_empty(&self) -> bool {
        self.text.is_none() && self.background.is_none()
    }
}

/// Every `file` action in the ruleset that colors its folders, in rule
/// order. Unlike a ranking, several may speak about one folder: each half
/// is taken from the last action naming it, so a rule further down the
/// file overrides the color, or the background, of one above without
/// touching the other half.
pub fn folder_paintings(rules: &RuleSet) -> Vec<FolderPainting> {
    rules
        .rules
        .iter()
        .flat_map(|rule| &rule.actions)
        .filter_map(|action| match action {
            Action::File(template, modifiers) if modifiers.paints() => Some(FolderPainting {
                shape: template_shape(template),
                paint: FolderPaint { text: modifiers.color, background: modifiers.background },
            }),
            _ => None,
        })
        .collect()
}

/// The paint one folder's row ends up with: the actions naming it, merged
/// in file order with the last word on each half winning.
pub fn folder_paint(paintings: &[FolderPainting], path: &str) -> FolderPaint {
    paintings
        .iter()
        .filter(|painting| shape_matches(&painting.shape, path))
        .fold(FolderPaint::default(), |merged, painting| FolderPaint {
            text: painting.paint.text.or(merged.text),
            background: painting.paint.background.or(merged.background),
        })
}

/// A segment against its literal chunks: the first anchors the start, the
/// last the end, and the rest must occur in order in between. A `${…}`
/// matches anything but the separator, which `segment` cannot hold anyway.
fn segment_matches(segment: &str, chunks: &[String]) -> bool {
    let Some((first, rest)) = chunks.split_first() else { return segment.is_empty() };
    let Some(mut rest_of_segment) = segment.strip_prefix(first.as_str()) else { return false };
    let Some((last, middle)) = rest.split_last() else { return rest_of_segment.is_empty() };
    for chunk in middle {
        match rest_of_segment.find(chunk.as_str()) {
            Some(at) => rest_of_segment = &rest_of_segment[at + chunk.len()..],
            None => return false,
        }
    }
    rest_of_segment.len() >= last.len() && rest_of_segment.ends_with(last.as_str())
}

/// Every `file` action in the ruleset that ranks its folders, in rule
/// order. A folder matching more than one of them takes the first: the
/// rules are unordered as rules, but a folder can only sit in one place.
pub fn folder_rankings(rules: &RuleSet) -> Vec<FolderRanking> {
    rules
        .rules
        .iter()
        .flat_map(|rule| &rule.actions)
        .filter_map(|action| match action {
            Action::File(template, modifiers) if modifiers.ranks() => {
                Some(FolderRanking {
                    shape: template_shape(template),
                    sort: modifiers.sort,
                    limit: modifiers.limit,
                })
            }
            _ => None,
        })
        .collect()
}

/// The template as the segment chunks [`FolderRanking`] matches with. The
/// path a message expands is normalized (empty segments collapse), so the
/// shape drops its empty segments too and the two agree.
fn template_shape(template: &Template) -> Vec<Vec<String>> {
    let mut segments: Vec<Vec<String>> = vec![Vec::new()];
    for part in &template.parts {
        match part {
            TplPart::Lit(text) => {
                let mut pieces = text.split('/');
                let first = pieces.next().unwrap_or_default();
                let last = segments.last_mut().expect("a segment is always open");
                match last.last_mut() {
                    Some(open) => open.push_str(first),
                    None => last.push(first.to_string()),
                }
                for piece in pieces {
                    segments.push(vec![piece.to_string()]);
                }
            }
            TplPart::Ref(_) => {
                let last = segments.last_mut().expect("a segment is always open");
                if last.is_empty() {
                    last.push(String::new());
                }
                last.push(String::new());
            }
        }
    }
    // A leading, trailing or doubled separator is no segment at all, the
    // way `normalize_folder_path` reads it.
    segments.retain(|chunks| !(chunks.len() == 1 && chunks[0].is_empty()));
    segments
}

/// The literal `move` targets of one rule: the folders it names in full,
/// normalized the way [`eval`] normalizes a path it is about to move to. A
/// templated target is not a path until a message expands it, so it is not
/// one of these and cannot be checked before the mail arrives.
pub fn literal_move_targets(rule: &Rule) -> Vec<String> {
    rule.actions
        .iter()
        .filter_map(|action| match action {
            Action::Move(template) => literal_template(template),
            _ => None,
        })
        .map(|path| eval::normalize_folder_path(&path))
        .filter(|path| !path.is_empty())
        .collect()
}

/// The template's text when it interpolates nothing, `None` otherwise.
fn literal_template(template: &Template) -> Option<String> {
    template
        .parts
        .iter()
        .map(|part| match part {
            TplPart::Lit(text) => Some(text.as_str()),
            TplPart::Ref(_) => None,
        })
        .collect()
}

/// The term that keeps a predicate from choosing a `thread` key, if it has
/// one. Flags change each time the mail is read, so a key read from them
/// would regroup mail as it is read. Thread membership is what the keys
/// produce, so reading it would loop.
///
/// `age` and `date:today` are allowed: they are judged once, when the rules
/// first look at a message, and the answer stands as the mail ages.
///
/// `tag:` and `in:` are allowed. Key rules run alone, before the rest, so
/// they see only the tags the reader applied and the server folder; what
/// other rules tag or file never reaches them.
pub fn thread_key_blocker(pred: &Pred) -> Option<&'static str> {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().find_map(thread_key_blocker),
        Pred::Not(p) => thread_key_blocker(p),
        Pred::ThreadScope(_) => Some("thread:"),
        Pred::ThreadId(_) => Some("thread_id:"),
        Pred::Is(_) => Some("is:"),
        Pred::FlagColor(_) => Some("flag:"),
        _ => None,
    }
}

/// The rules that choose `thread` keys, each cut down to its `thread`
/// actions, with the lists they may read. Running these alone gives every
/// key the whole ruleset would, since none of them can read what another
/// rule produced.
pub fn thread_key_rules(rules: &RuleSet) -> RuleSet {
    let keyed = rules
        .rules
        .iter()
        .filter_map(|rule| {
            let actions: Vec<Action> = rule
                .actions
                .iter()
                .filter(|action| matches!(action, Action::Thread(_)))
                .cloned()
                .collect();
            (!actions.is_empty()).then(|| Rule { actions, ..rule.clone() })
        })
        .collect();
    RuleSet { rules: keyed, lists: rules.lists.clone() }
}

/// Whether a key rule reads state the reader changes (`tag:`, `in:`), so a
/// message has to be looked at again when its tags or folder change.
pub fn thread_keys_read_state(keyed: &RuleSet) -> bool {
    keyed.rules.iter().any(|rule| reads_state(&rule.pred))
}

/// Identity of what [`thread_key_rules`] computes: the rules' text and the
/// entries of every list they name. Keys computed under one fingerprint
/// stay valid until it changes. Empty when no rule chooses a key.
pub fn thread_key_fingerprint(keyed: &RuleSet) -> String {
    fn names(pred: &Pred, out: &mut std::collections::BTreeSet<String>) {
        match pred {
            Pred::And(ps) | Pred::Or(ps) => ps.iter().for_each(|p| names(p, out)),
            Pred::Not(p) => names(p, out),
            Pred::AddressList(name) => {
                out.insert(format!("a:{name}"));
            }
            Pred::SubjectList(name) => {
                out.insert(format!("s:{name}"));
            }
            _ => {}
        }
    }
    if keyed.rules.is_empty() {
        return String::new();
    }
    let mut text = String::new();
    let mut lists = std::collections::BTreeSet::new();
    for rule in &keyed.rules {
        text.push_str(&rule.text);
        text.push('\n');
        names(&rule.pred, &mut lists);
    }
    for name in lists {
        let entries = match name.split_at(2) {
            ("a:", list) => keyed.lists.address.get(list).map(|l| format!("{l:?}")),
            (_, list) => keyed.lists.subject.get(list).map(|l| format!("{l:?}")),
        };
        text.push_str(&format!("{name}={}\n", entries.unwrap_or_default()));
    }
    format!("{:016x}", rule_hash(&text))
}

/// Whether any `thread:` scope in the predicate reads body text.
fn thread_scope_reads_body(pred: &Pred) -> bool {
    match pred {
        Pred::ThreadScope(inner) => {
            let mut headers = Default::default();
            let mut reads_body = false;
            collect_needs(inner, &mut headers, &mut reads_body);
            reads_body || thread_scope_reads_body(inner)
        }
        Pred::And(ps) | Pred::Or(ps) => ps.iter().any(thread_scope_reads_body),
        Pred::Not(p) => thread_scope_reads_body(p),
        _ => false,
    }
}

/// A sound FTS gate for the rule, if it has one: a positive bare word or
/// phrase that is a direct conjunct of the predicate (nested `and`s
/// flatten), so the rule cannot fire unless the term matches. Terms under
/// `not`/`or` never gate (the rule can fire without them matching).
fn gate_of(pred: &Pred) -> Option<String> {
    match pred {
        Pred::Word(w) => fts_gate(w),
        Pred::Phrase(p) => fts_gate(p),
        Pred::And(parts) => parts.iter().find_map(|p| match p {
            Pred::Word(w) => fts_gate(w),
            Pred::Phrase(p) => fts_gate(p),
            _ => None,
        }),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
}

#[derive(Debug, Clone)]
pub enum Pred {
    And(Vec<Pred>),
    Or(Vec<Pred>),
    Not(Box<Pred>),
    /// Bare word: word-boundary match over from/subject/body (FTS-alike).
    Word(String),
    /// Quoted bare phrase: case-insensitive substring over from/subject/body.
    Phrase(String),
    /// `field:value` — full-word or glob (`*`/`?`) match.
    FieldGlob { field: String, pattern: String },
    /// `field:"quoted phrase"` — case-insensitive substring on the field.
    FieldPhrase { field: String, value: String },
    /// `field="value"` — case-insensitive whole-value match.
    FieldExact { field: String, value: String },
    /// `field:/re/` — regex; named/positional captures feed templates.
    FieldRegex { field: String, pattern: String, regex: Regex },
    Size(CmpOp, u64),
    /// Age relative to "now", in seconds.
    Age(CmpOp, i64),
    /// Absolute date, unix seconds.
    Date(CmpOp, i64),
    /// `date:today` — the message is dated within the local calendar day
    /// holding "now", midnight to midnight.
    Today,
    /// `is:unread` etc.
    Is(FlagPred),
    /// `flag:N` / `flag:<name>` — the message is flagged and carries that
    /// numbered flag. `flag:0` is the plain flag, the one with no number.
    FlagColor(u8),
    HasAttachment,
    /// `in:Folder/Path` — placement (materialized, includes the default).
    InFolder(String),
    /// `tag:name`
    HasTag(String),
    /// `account:id-or-name`
    Account(String),
    /// `thread_id:<id>` — the message belongs to that conversation. The
    /// id is the store's own, so this is a term the window writes when
    /// the reader asks for a thread, not one a rules file would carry.
    ThreadId(i64),
    /// `id:<id>` — the message with that store id, and no other. Like
    /// `thread_id:`, a term the window and the MCP server write, not one a
    /// rules file would carry.
    Id(i64),
    /// `thread:<term>` — some message in this thread matches the inner term.
    /// Does not nest; inner regex captures do not feed templates.
    ThreadScope(Box<Pred>),
    /// `addresslist:<NAME>` — the sender's name or address, or a to/cc
    /// header, matches an entry of the named [`AddressList`].
    AddressList(String),
    /// `subjectlist:<NAME>` — the subject matches an entry of the named
    /// [`SubjectList`].
    SubjectList(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlagPred {
    Read,
    Unread,
    Flagged,
    Answered,
    Draft,
}

// Regex is not PartialEq; compare by pattern text.
impl PartialEq for Pred {
    fn eq(&self, other: &Self) -> bool {
        use Pred::*;
        match (self, other) {
            (And(a), And(b)) | (Or(a), Or(b)) => a == b,
            (Not(a), Not(b)) => a == b,
            (Word(a), Word(b)) | (Phrase(a), Phrase(b)) => a == b,
            (
                FieldGlob { field: f1, pattern: p1 },
                FieldGlob { field: f2, pattern: p2 },
            ) => f1 == f2 && p1 == p2,
            (
                FieldPhrase { field: f1, value: v1 },
                FieldPhrase { field: f2, value: v2 },
            )
            | (
                FieldExact { field: f1, value: v1 },
                FieldExact { field: f2, value: v2 },
            ) => f1 == f2 && v1 == v2,
            (
                FieldRegex { field: f1, pattern: p1, .. },
                FieldRegex { field: f2, pattern: p2, .. },
            ) => f1 == f2 && p1 == p2,
            (Size(o1, v1), Size(o2, v2)) => o1 == o2 && v1 == v2,
            (Age(o1, v1), Age(o2, v2)) | (Date(o1, v1), Date(o2, v2)) => o1 == o2 && v1 == v2,
            (Is(a), Is(b)) => a == b,
            (FlagColor(a), FlagColor(b)) => a == b,
            (HasAttachment, HasAttachment) => true,
            (InFolder(a), InFolder(b))
            | (HasTag(a), HasTag(b))
            | (Account(a), Account(b))
            | (AddressList(a), AddressList(b))
            | (SubjectList(a), SubjectList(b)) => a == b,
            (ThreadScope(a), ThreadScope(b)) => a == b,
            (ThreadId(a), ThreadId(b)) => a == b,
            (Today, Today) => true,
            (Id(a), Id(b)) => a == b,
            _ => false,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Virtual placement; many per message is normal. The
    /// [`FileModifiers`] are what `sort`/`limit`/`color`/`background`
    /// after the path asked for.
    File(Template, FileModifiers),
    /// Physical server-side move; more than one distinct target = conflict.
    Move(Template),
    /// Physical move to the account's archive folder, from any folder
    /// except trash (a rule must never resurrect deleted mail).
    Archive,
    /// Permanent removal from the server: the message is expunged, not
    /// moved to trash, and nothing can bring it back.
    Delete,
    Tag(Vec<TagOp>),
    /// `mark read` (true) / `mark unread` (false).
    Mark(bool),
    /// `flag` / `flag <N>` (the numbered flag, 0 for a plain one) and
    /// `unflag` (`None`, which clears the number along with the flag).
    Flag(Option<u8>),
    Drop,
    Forward(String),
    Notify(Option<Template>),
    Sound(String),
    Script(String),
    /// `dot [<color>] [<corner>] [<size>]`: a match draws that dot on the
    /// Dock icon.
    Dot(marks::MarkStyle),
    /// `count [icon|folder|folder:<path>] [<color>] [<corner>] [<size>]`:
    /// matching messages are added to that counter on the Dock icon, beside
    /// the sidebar folders holding them (or beside the one folder the rule
    /// named), or — naming neither surface — both.
    Count(marks::CountStyle),
    /// `thread <key>`: every message whose rules expand the same key joins
    /// one thread, whatever its headers say. The rule may read only what a
    /// message says, never its state: see [`thread_key_blocker`].
    Thread(Template),
}

/// What the modifiers after a `file` path asked for. `sort`/`limit` speak
/// about the folders the path names as a list: how they are ranked among
/// themselves and how many of them the folder list keeps. `color`/
/// `background` speak about each one's row in the sidebar. All are
/// optional and come in any order, so `file ${org}/${repo} sort count
/// limit 5` and `... limit 5 sort count` say the same thing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FileModifiers {
    pub sort: Option<FolderSort>,
    /// At most this many folders stay listed; the rest fall off the end of
    /// the ranking. `None` is every folder the path names.
    pub limit: Option<u32>,
    /// The folder's name in the sidebar.
    pub color: Option<Rgb>,
    /// The fill behind the folder's whole sidebar row.
    pub background: Option<Rgb>,
}

impl FileModifiers {
    /// Whether the action orders its folders at all — a `file` with no
    /// `sort` and no `limit` ranks nothing and costs nothing.
    pub fn ranks(&self) -> bool {
        self.sort.is_some() || self.limit.is_some()
    }

    /// Whether the action colors its folders' rows.
    pub fn paints(&self) -> bool {
        self.color.is_some() || self.background.is_some()
    }
}

/// A sort key and whether it was written with a leading `-`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderSort {
    pub key: SortKey,
    /// `-name`, `-date`, `-count`: the key's own order, turned around.
    pub reverse: bool,
}

/// Every key's own order puts the folder a reader wants first: the earliest
/// name, the newest mail, the fullest folder.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortKey {
    /// By folder name, A first.
    Name,
    /// By the date of the newest message filed there, newest first.
    Date,
    /// By how many messages are filed there, most first.
    Count,
}

impl SortKey {
    pub fn name(self) -> &'static str {
        match self {
            SortKey::Name => "name",
            SortKey::Date => "date",
            SortKey::Count => "count",
        }
    }

    pub fn parse(word: &str) -> Option<(SortKey, bool)> {
        let (word, reverse) = match word.strip_prefix('-') {
            Some(rest) => (rest, true),
            None => (word, false),
        };
        let key = match word {
            "name" => SortKey::Name,
            "date" => SortKey::Date,
            "count" => SortKey::Count,
            _ => return None,
        };
        Some((key, reverse))
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct TagOp {
    pub add: bool,
    pub name: String,
}

/// A `file`/`move`/`notify` argument with `${capture}` interpolation.
#[derive(Debug, Clone, PartialEq)]
pub struct Template {
    pub parts: Vec<TplPart>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum TplPart {
    Lit(String),
    /// Regex capture name, positional index ("1"), or a promoted field name.
    Ref(String),
}

impl Template {
    pub fn references(&self) -> impl Iterator<Item = &str> {
        self.parts.iter().filter_map(|p| match p {
            TplPart::Ref(name) => Some(name.as_str()),
            TplPart::Lit(_) => None,
        })
    }
}

/// FNV-1a 64 — stable content hash for rule identity.
pub fn rule_hash(text: &str) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in text.bytes() {
        hash ^= byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}
