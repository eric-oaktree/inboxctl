//! Query planning: turns a parsed query-language predicate into SQLite work.
//!
//! Every interactive search goes through here. The goal is that the common
//! query shapes — words, phrases, `from:`/`subject:`/`body:` terms, and the
//! structural predicates (`account:`, `in:`, `tag:`, `is:`, `size:`, `age:`,
//! `date:`, `has:`) — execute entirely as indexed SQL (FTS5 for text), with
//! no in-memory corpus. Anything SQL cannot express exactly (globs, regexes,
//! `to:`/`cc:`, arbitrary headers, `or`/`not`) is verified per streamed row
//! against only the rows SQL already narrowed.
//!
//! Exactness contract: for every predicate, the streaming evaluator returns
//! the same rows the whole-corpus evaluator would (see `tests/query_engine.rs`):
//! - a text term whose characters are all word segments becomes one FTS
//!   token, and with `tokenchars '_-'` the tokenizer's tokens are exactly
//!   the matcher's segments, so token equality is segment-bounded equality;
//! - any other text term is pushed as an FTS phrase (a superset: FTS accepts
//!   any separator between the phrase's tokens where the matcher wants the
//!   literal characters) AND kept in the residual, which then rejects the
//!   false positives row by row.

use std::error::Error;

use crate::rules::rules_engine::eval::{CompiledPred, HeaderTerm, MessageFacts, ThreadTruth};
use crate::rules::rules_engine::{FlagPred, Lists, Pred, RuleSet};
use crate::store::{EmailStore, ListedRow};

// The plan's SQL half is the store's input, so the store defines it; the
// planner fills it in and hands it back.
pub use crate::store::{Bounds, ResidualNeeds, SqlQuery};

/// A planned query.
#[derive(Debug, Clone)]
pub enum Plan {
    /// SQL answers it completely.
    Fast(SqlQuery),
    /// SQL narrows the candidates; the residual predicate verifies each
    /// streamed row exactly.
    Hybrid { sql: SqlQuery, residual: Pred, needs: ResidualNeeds },
}

/// What stored state the plan may read. Interactive queries see everything;
/// classification derives tags and placements fresh, so its plans must not
/// push `tag:`/`in:` into SQL slots that read the previous run's output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlanMode {
    Query,
    Classify,
}

/// Plans a parsed query.
pub fn plan_query(pred: &Pred) -> Plan {
    plan_mode(pred, PlanMode::Query)
}

/// Plans a rule predicate for classification-time narrowing: like
/// [`plan_query`], but `tag:`/`in:` stay in the residual (their truth comes
/// from the evaluation overlay, not the stored derived state).
pub fn plan_classify(pred: &Pred) -> Plan {
    plan_mode(pred, PlanMode::Classify)
}

fn plan_mode(pred: &Pred, mode: PlanMode) -> Plan {
    let mut sql = SqlQuery::default();
    let mut residual = Vec::new();
    absorb_conjunction(pred, &mut sql, &mut residual, mode);
    if residual.is_empty() {
        Plan::Fast(sql)
    } else {
        let needs = needs_of(&residual);
        let residual = match residual.len() {
            1 => residual.pop().expect(crate::labels::query::CHECKED_LENGTH),
            _ => Pred::And(residual),
        };
        Plan::Hybrid { sql, residual, needs }
    }
}

/// Flattens nested `and` groups, pushing each conjunct into `sql` when it is
/// exactly expressible there; everything else lands in `residual`.
fn absorb_conjunction(
    pred: &Pred,
    sql: &mut SqlQuery,
    residual: &mut Vec<Pred>,
    mode: PlanMode,
) {
    match pred {
        Pred::And(parts) => {
            for part in parts {
                absorb_conjunction(part, sql, residual, mode);
            }
        }
        other => {
            if !absorb_term(other, sql, mode) {
                residual.push(other.clone());
            }
        }
    }
}

/// Is the character a word segment character (`[alnum_-]`, the tokenizer's
/// token class with `tokenchars '_-'`)?
fn is_seg_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

/// Pushes a text term into the FTS match expression. Returns `true` when the
/// pushdown is exact (all characters are segments, so one FTS token equals
/// one matcher segment); `false` means the phrase only narrows and the term
/// must also stay in the residual.
fn push_fts(sql: &mut SqlQuery, (term, exact): (String, bool)) -> bool {
    sql.fts = Some(match sql.fts.take() {
        // FTS5 reads two adjacent phrases as `AND`, but not a phrase next to
        // a parenthesized group: that needs the operator spelled out.
        Some(existing) if existing.ends_with(')') || term.starts_with('(') => {
            format!("{existing} AND {term}")
        }
        Some(existing) => format!("{existing} {term}"),
        None => term,
    });
    exact
}

/// The FTS match term for one text pattern, and whether it is exact (all
/// characters are segments, so one FTS token equals one matcher segment).
/// A non-exact term only narrows.
fn text_term(columns: Option<&str>, pattern: &str) -> Option<(String, bool)> {
    if pattern.is_empty() {
        return None;
    }
    // A quoted FTS5 string: double quotes doubled, no other escaping needed.
    let quoted = format!("\"{}\"", pattern.replace('"', "\"\""));
    let term = match columns {
        Some(cols) => format!("{cols} : {quoted}"),
        None => quoted,
    };
    Some((term, pattern.chars().all(is_seg_char)))
}

/// The FTS match term for a predicate built only from text terms, `and`
/// and `or`. Every message the predicate matches also matches the term, so
/// the term narrows candidates even when it is not exact. `None` when any
/// part has no text term: an `or` arm that FTS cannot see (`is:unread`,
/// `not`, a glob) could match mail the term would drop.
fn fts_term(pred: &Pred) -> Option<(String, bool)> {
    match pred {
        Pred::Word(word) | Pred::Phrase(word) => text_term(None, word),
        Pred::FieldGlob { field, pattern } => {
            if pattern.contains('*') || pattern.contains('?') {
                return None;
            }
            match field.as_str() {
                "from" => text_term(Some(crate::labels::query::FROM_NAME_FROM_ADDR), pattern),
                "subject" => text_term(Some("subject"), pattern),
                "body" => text_term(Some("body_text"), pattern),
                _ => None,
            }
        }
        Pred::And(parts) | Pred::Or(parts) if !parts.is_empty() => {
            let joiner = if matches!(pred, Pred::Or(_)) { " OR " } else { " AND " };
            let mut terms = Vec::with_capacity(parts.len());
            let mut exact = true;
            for part in parts {
                let (term, part_exact) = fts_term(part)?;
                terms.push(term);
                exact &= part_exact;
            }
            Some((format!("({})", terms.join(joiner)), exact))
        }
        _ => None,
    }
}

/// Tries to absorb one conjunct into SQL. Returns `true` when fully expressed
/// there. A `false` return may still have added an FTS narrowing term.
fn absorb_term(pred: &Pred, sql: &mut SqlQuery, mode: PlanMode) -> bool {
    // The tag/folder slots read stored derived state — off limits when
    // planning for classification.
    if mode == PlanMode::Classify
        && matches!(pred, Pred::HasTag(_) | Pred::InFolder(_))
    {
        return false;
    }
    match pred {
        // An `or` of nothing matches nothing: an `mcp:` passphrase nobody
        // set. Said in SQL, it costs no pass over the store.
        Pred::Or(parts) if parts.is_empty() => {
            sql.impossible = true;
            true
        }
        Pred::Word(_) | Pred::Phrase(_) | Pred::FieldGlob { .. } | Pred::Or(_) => {
            fts_term(pred).is_some_and(|term| push_fts(sql, term))
        }
        Pred::Size(op, value) => {
            sql.size.absorb(*op, *value as i64);
            sql.impossible |= sql.size.is_empty();
            true
        }
        Pred::Age(op, seconds) => {
            sql.age.absorb(*op, *seconds);
            sql.impossible |= sql.age.is_empty();
            true
        }
        Pred::Date(op, epoch) => {
            sql.date.absorb(*op, *epoch);
            sql.impossible |= sql.date.is_empty();
            true
        }
        // The day is only known against the run's `now`; the bindings
        // turn the slot into date bounds.
        Pred::Today => {
            sql.today = true;
            true
        }
        Pred::Is(flag) => {
            let slot = match flag {
                FlagPred::Read => &mut sql.seen,
                FlagPred::Unread => &mut sql.seen,
                FlagPred::Flagged => &mut sql.flagged,
                FlagPred::Answered => &mut sql.answered,
                FlagPred::Draft => &mut sql.draft,
            };
            let value = !matches!(flag, FlagPred::Unread);
            match *slot {
                None => *slot = Some(value),
                Some(existing) if existing == value => {}
                Some(_) => sql.impossible = true,
            }
            true
        }
        Pred::FlagColor(color) => {
            match sql.flag_color {
                None => sql.flag_color = Some(*color),
                Some(existing) if existing == *color => {}
                Some(_) => sql.impossible = true,
            }
            // Every numbered flag is a flag; asserting one alongside
            // `-is:flagged` is the same contradiction the slot above sees.
            match sql.flagged {
                None => sql.flagged = Some(true),
                Some(true) => {}
                Some(false) => sql.impossible = true,
            }
            true
        }
        Pred::HasAttachment => match sql.has_attachment {
            None => {
                sql.has_attachment = Some(true);
                true
            }
            Some(true) => true,
            Some(false) => {
                sql.impossible = true;
                true
            }
        },
        Pred::InFolder(path) => match &sql.folder {
            None => {
                sql.folder = Some(path.clone());
                true
            }
            Some(existing) if existing == path => true,
            Some(_) => false,
        },
        Pred::HasTag(tag) => match &sql.tag {
            None => {
                sql.tag = Some(tag.clone());
                true
            }
            Some(existing) if existing == tag => true,
            Some(_) => false,
        },
        Pred::Account(name) => {
            // The account is its name, and the column carries that name
            // under a case-insensitive collation — the same comparison the
            // residual makes — so the slot takes the word as written.
            match &sql.account {
                None => {
                    sql.account = Some(name.clone());
                    true
                }
                Some(existing) if existing.eq_ignore_ascii_case(name) => true,
                Some(_) => {
                    sql.impossible = true;
                    true
                }
            }
        }
        Pred::ThreadId(id) => match sql.thread {
            None => {
                sql.thread = Some(*id);
                true
            }
            Some(existing) if existing == *id => true,
            // Two conversations at once is no conversation.
            Some(_) => {
                sql.impossible = true;
                true
            }
        },
        Pred::Id(id) => match &mut sql.ids {
            None => {
                sql.ids = Some(vec![*id]);
                true
            }
            Some(ids) if ids.contains(id) => {
                // Two ids at once name at most one message: the one both
                // slots agree on.
                ids.retain(|kept| kept == id);
                true
            }
            Some(_) => {
                sql.impossible = true;
                true
            }
        },
        Pred::And(parts) => {
            // Flattened by absorb_conjunction; a nested And reaching here
            // (planner reuse) is treated as one residual unit.
            let _ = parts;
            false
        }
        Pred::Not(_)
        | Pred::FieldPhrase { .. }
        | Pred::FieldExact { .. }
        | Pred::FieldRegex { .. }
        | Pred::ThreadScope(_)
        | Pred::AddressList(_)
        | Pred::SubjectList(_) => false,
    }
}

/// Computes what residual evaluation reads beyond the base streamed row.
fn needs_of(preds: &[Pred]) -> ResidualNeeds {
    let mut needs = ResidualNeeds::default();
    for pred in preds {
        needs_pred(pred, &mut needs);
    }
    needs
}

fn needs_pred(pred: &Pred, needs: &mut ResidualNeeds) {
    match pred {
        Pred::And(parts) | Pred::Or(parts) => {
            for part in parts {
                needs_pred(part, needs);
            }
        }
        Pred::Not(inner) => needs_pred(inner, needs),
        // Bare words and phrases scan from/subject/body.
        Pred::Word(_) | Pred::Phrase(_) => needs.body = true,
        Pred::FieldGlob { field, .. }
        | Pred::FieldPhrase { field, .. }
        | Pred::FieldExact { field, .. }
        | Pred::FieldRegex { field, .. } => match field.as_str() {
            "body" => needs.body = true,
            "from" | "to" | "cc" | "subject" => {}
            _ => needs.headers = true,
        },
        Pred::HasAttachment => needs.attachment = true,
        Pred::InFolder(_) => needs.state = true,
        Pred::HasTag(_) => needs.state = true,
        // The scope is answered from a thread-id table built before the
        // stream (`threads_matching`), which loads what the inner term reads;
        // the streamed row itself only needs its thread id.
        Pred::ThreadScope(_) => needs.threads = true,
        Pred::Size(..) | Pred::Age(..) | Pred::Date(..) | Pred::Today | Pred::Is(_)
        | Pred::FlagColor(_) | Pred::Account(_) | Pred::AddressList(_)
        | Pred::SubjectList(_) | Pred::ThreadId(_) | Pred::Id(_) => {}
    }
}

/// Runs a query-language string against the store, newest first.
/// An unparsable query matches nothing (typing in progress).
pub fn run_query(
    store: &EmailStore,
    query: &str,
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return store.query_rows(&SqlQuery::default(), limit, now);
    }
    let pred = match crate::rules::rules_engine::parse::parse_query(trimmed) {
        Ok(pred) => pred,
        Err(_) => return Ok(Vec::new()),
    };
    let lists = resolve_lists(&pred)?;
    run_pred(store, &pred, &lists, limit, now)
}

/// Runs what the reader typed into search, newest first. Mail in a trash or
/// an ignored folder is left out, as the message lists leave it out, unless
/// the query names a folder with `in:`.
pub fn run_search(
    store: &EmailStore,
    query: &str,
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    let trimmed = query.trim();
    let pred = if trimmed.is_empty() {
        Pred::And(Vec::new())
    } else {
        match crate::rules::rules_engine::parse::parse_query(trimmed) {
            Ok(pred) => pred,
            Err(_) => return Ok(Vec::new()),
        }
    };
    search_pred(store, &pred, None, limit, now)
}

/// [`run_search`] for a search already parsed. `among`, when given,
/// limits it to those rows: which of them the search shows.
pub fn search_pred(
    store: &EmailStore,
    pred: &Pred,
    among: Option<&[i64]>,
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    let lists = resolve_lists(pred)?;
    let skipped = if names_folder(pred) { None } else { Some(store.unsearched_folders()?) };
    run_pred_scoped(store, pred, &lists, limit, now, skipped, among)
}

/// Which of the messages `among` the predicate matches, in whatever folder
/// they are.
pub fn search_among(
    store: &EmailStore,
    pred: &Pred,
    among: &[i64],
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    let lists = resolve_lists(pred)?;
    run_pred_scoped(store, pred, &lists, limit, now, None, Some(among))
}

/// Whether the predicate asks for a folder by name, outside a negation.
fn names_folder(pred: &Pred) -> bool {
    match pred {
        Pred::InFolder(_) => true,
        Pred::And(preds) | Pred::Or(preds) => preds.iter().any(names_folder),
        Pred::ThreadScope(inner) => names_folder(inner),
        _ => false,
    }
}

/// Resolves `addresslist:`/`subjectlist:` references: address lists from
/// their own files, subject lists from the rules file, each read only when
/// the query names one.
fn resolve_lists(pred: &Pred) -> Result<Lists, Box<dyn Error>> {
    let mut lists = Lists::default();
    crate::rules::addresslists::resolve_into(pred, &mut lists)?;
    if !crate::rules::rules_engine::unknown_subject_list_refs(pred, &lists).is_empty() {
        lists.subject = crate::rules::rules_engine::load_rules_file()?.lists.subject;
    }
    // Undefined references evaluate to never-matching matchers, matching the
    // corpus evaluator's behavior for interactive queries.
    Ok(lists)
}

/// Runs a parsed predicate with the tiered engine.
pub fn run_pred(
    store: &EmailStore,
    pred: &Pred,
    lists: &Lists,
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    run_pred_scoped(store, pred, lists, limit, now, None, None)
}

/// [`run_pred`] over the mail the rules file acts on: messages in a trash,
/// hidden or ignored folder are left out ([`UnruledFolders`]), and dropped
/// before the limit counts them, so one of them never costs a match the
/// caller asked for.
///
/// Classification already gives that mail the default outcome whatever the
/// rules said, so a badge rule counting it would number messages no rules
/// view holds.
///
/// [`UnruledFolders`]: crate::store::UnruledFolders
pub fn run_pred_over_ruled_mail(
    store: &EmailStore,
    pred: &Pred,
    lists: &Lists,
    limit: u32,
    now: i64,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    run_pred_scoped(store, pred, lists, limit, now, Some(store.unruled_folders()?), None)
}

fn run_pred_scoped(
    store: &EmailStore,
    pred: &Pred,
    lists: &Lists,
    limit: u32,
    now: i64,
    unruled: Option<crate::store::UnruledFolders>,
    among: Option<&[i64]>,
) -> Result<Vec<ListedRow>, Box<dyn Error>> {
    let mut plan = plan_query(pred);
    if let Some(ids) = among {
        let (Plan::Fast(sql) | Plan::Hybrid { sql, .. }) = &mut plan;
        // An `id:` term already narrowed the slot; only what both name stays.
        sql.ids = Some(match sql.ids.take() {
            Some(named) => named.into_iter().filter(|id| ids.contains(id)).collect(),
            None => ids.to_vec(),
        });
    }
    // SQL answers it completely, so the stream needs no residual; with
    // folders to drop it still needs the per-row filter below, which an
    // empty `and` (matching everything) leaves as the only test.
    if let (Plan::Fast(sql), None) = (&plan, &unruled) {
        return store.query_rows(sql, limit, now);
    }
    let (mut sql, residual, needs) = plan_parts(plan, now);
    narrow_by_headers(store, &mut sql, residual.as_ref())?;
    narrow_by_disjunctions(store, &mut sql, residual.as_ref(), now)?;
    let residual = residual.unwrap_or_else(|| Pred::And(Vec::new()));
    let compiled = CompiledPred::compile(&residual, lists);

    // `thread:` terms need the truth of each thread predicate over every
    // message, not just the narrowed candidates. Each inner term is planned
    // as a query of its own, so `thread:body:x` is an FTS lookup rather than
    // a pass that reads every body in the store. The walk visits scopes in
    // the order `CompiledPred::compile` numbered them.
    let truth: Option<ThreadTruth> = if needs.threads {
        let mut scopes = Vec::new();
        thread_scopes_of(&residual, &mut scopes);
        let mut truth = Vec::with_capacity(scopes.len());
        for inner in scopes {
            truth.push(threads_matching(store, inner, lists, now)?);
        }
        Some(truth)
    } else {
        None
    };

    // The store's stream carries the two-phase FTS strategy, the folder
    // arms, and the exactness caps; the evaluator only filters and
    // collects. The visitor stops the stream once `limit` rows survive.
    // The limit only caps the stream (`u32::MAX` = unbounded, CLI listings);
    // don't let it pre-allocate.
    let mut out: Vec<ListedRow> = Vec::with_capacity((limit as usize).min(1024));
    store.stream_candidates(
        &sql,
        &needs,
        limit as i64,
        &mut |row| {
            if unruled
                .as_ref()
                .is_some_and(|folders| folders.holds(&row.facts.account, &row.facts.server_folder))
            {
                return Ok(false);
            }
            let facts = load_extras(store, row, &needs, DerivedState::Stored)?;
            let matched = match &truth {
                Some(table) => compiled.matches_with_threads(&facts, now, table),
                None => compiled.matches(&facts, now).is_some(),
            };
            Ok(matched)
        },
        &mut |row| {
            if out.len() < limit as usize {
                out.push(ListedRow {
                    id: row.id,
                    date: row.facts.date,
                    from_name: (!row.facts.from_name.is_empty())
                        .then(|| row.facts.from_name.clone()),
                    from_addr: row.facts.from_addr.clone(),
                    subject: row.facts.subject.clone(),
                    unread: !row.facts.seen,
                    flagged: row.facts.flagged,
                    flag_color: row.facts.flag_color,
                    thread_id: row.facts.thread_id,
                    parent_id: row.parent_id,
                    folder: row.facts.server_folder.clone(),
                    has_attachment: false,
                    note: None,
                });
            }
            Ok(out.len() < limit as usize)
        },
    )?;
    store.list_attachments(&mut out)?;
    store.list_notes(&mut out)?;
    Ok(out)
}

/// A plan taken apart for the stream: the SQL half, the residual still to
/// be verified per row (none when SQL answers it completely), and what that
/// residual reads, stamped with the `now` the run evaluates against.
fn plan_parts(plan: Plan, now: i64) -> (SqlQuery, Option<Pred>, ResidualNeeds) {
    let (sql, residual, mut needs) = match plan {
        Plan::Fast(sql) => (sql, None, ResidualNeeds::default()),
        Plan::Hybrid { sql, residual, needs } => (sql, Some(residual), needs),
    };
    needs.now = now;
    (sql, residual, needs)
}

/// Narrows `sql` to the messages each header term of the residual matches.
/// SQL has no index on header values, so without this a header term is
/// judged by loading every message's headers, a query per message, and a
/// search that matches nothing reads the whole store that way. One pass over
/// the header's rows instead finds exactly the messages the term matches;
/// the residual still judges them, so an `or` or a `-` around the term,
/// which this leaves alone, stays exact.
fn narrow_by_headers(
    store: &EmailStore,
    sql: &mut SqlQuery,
    residual: Option<&Pred>,
) -> Result<(), rusqlite::Error> {
    let conjuncts = match residual {
        None => return Ok(()),
        Some(Pred::And(parts)) => parts.as_slice(),
        Some(one) => std::slice::from_ref(one),
    };
    for term in conjuncts.iter().filter_map(HeaderTerm::of) {
        let matched = store.messages_with_header(&term.name, &mut |value| term.matches(value))?;
        sql.ids = Some(match sql.ids.take() {
            None => matched,
            Some(earlier) => {
                let matched: std::collections::HashSet<i64> = matched.into_iter().collect();
                earlier.into_iter().filter(|id| matched.contains(id)).collect()
            }
        });
    }
    sql.impossible |= sql.ids.as_ref().is_some_and(Vec::is_empty);
    Ok(())
}

/// Narrows `sql` to the messages some arm of each `or` in the residual can
/// match. An `or` that FTS cannot say whole (`from:x or in:y`) otherwise
/// leaves SQL unnarrowed, and the residual judges every message in the store,
/// loading each one's tags and folders by a query of its own. Each arm is
/// planned as a query; when every arm's SQL half narrows, the union of their
/// rows holds every message the `or` matches. The residual still judges
/// them, so the result stays exact.
fn narrow_by_disjunctions(
    store: &EmailStore,
    sql: &mut SqlQuery,
    residual: Option<&Pred>,
    now: i64,
) -> Result<(), Box<dyn Error>> {
    let conjuncts = match residual {
        None => return Ok(()),
        Some(Pred::And(parts)) => parts.as_slice(),
        Some(one) => std::slice::from_ref(one),
    };
    for term in conjuncts {
        if sql.impossible {
            return Ok(());
        }
        let Pred::Or(arms) = term else { continue };
        let Some(matched) = disjunction_candidates(store, arms, now)? else { continue };
        sql.ids = Some(match sql.ids.take() {
            None => matched.into_iter().collect(),
            Some(earlier) => earlier.into_iter().filter(|id| matched.contains(id)).collect(),
        });
        sql.impossible |= sql.ids.as_ref().is_some_and(Vec::is_empty);
    }
    Ok(())
}

/// The messages any of `arms` can match, read from each arm's SQL half, or
/// `None` when some arm's SQL would not narrow: collecting most of the store
/// costs more than the scan it would replace.
fn disjunction_candidates(
    store: &EmailStore,
    arms: &[Pred],
    now: i64,
) -> Result<Option<std::collections::HashSet<i64>>, Box<dyn Error>> {
    let mut plans = Vec::with_capacity(arms.len());
    for arm in arms {
        let (mut sql, residual, _) = plan_parts(plan_query(arm), now);
        narrow_by_headers(store, &mut sql, residual.as_ref())?;
        if !narrows(&sql) {
            return Ok(None);
        }
        plans.push(sql);
    }
    let mut ids = std::collections::HashSet::new();
    let needs = ResidualNeeds { now, list_columns: true, ..Default::default() };
    for sql in &plans {
        store.stream_candidates(sql, &needs, i64::MAX, &mut |_| Ok(true), &mut |row| {
            ids.insert(row.id);
            Ok(true)
        })?;
    }
    Ok(Some(ids))
}

/// Whether the SQL reads a narrow slice of the store: text, a folder, a tag,
/// a conversation or named messages. Flags, dates and sizes can hold most of
/// it.
fn narrows(sql: &SqlQuery) -> bool {
    sql.impossible
        || sql.fts.is_some()
        || sql.folder.is_some()
        || sql.tag.is_some()
        || sql.thread.is_some()
        || sql.ids.is_some()
}

/// Which tags and folders a residual is shown for a row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum DerivedState {
    /// What the last classification stored: an interactive query's view.
    Stored,
    /// What classification itself may read: manual tags only and no derived
    /// folder, since it is about to derive the rest afresh.
    Fresh,
}

/// Loads the per-row extras a residual reads.
fn load_extras(
    store: &EmailStore,
    row: &crate::store::StreamRow,
    needs: &ResidualNeeds,
    state: DerivedState,
) -> Result<MessageFacts, rusqlite::Error> {
    let mut facts = row.facts.clone();
    if needs.state {
        match state {
            DerivedState::Stored => {
                let (tags, folders) = store.load_row_state(row.id)?;
                facts.tags = tags;
                facts.folders = folders;
            }
            DerivedState::Fresh => {
                facts.tags = store.load_row_manual_tags(row.id)?;
                facts.folders = Default::default();
            }
        }
    }
    if needs.headers {
        facts.headers = store.load_row_headers(row.id)?;
    }
    if needs.attachment {
        facts.has_attachment = store.row_has_attachment(row.id)?;
    }
    Ok(facts)
}

/// Every `thread:` scope's inner predicate, depth-first and left to right:
/// the order `CompiledPred::compile` assigns thread predicate indices in.
fn thread_scopes_of<'a>(pred: &'a Pred, out: &mut Vec<&'a Pred>) {
    match pred {
        Pred::And(parts) | Pred::Or(parts) => {
            for part in parts {
                thread_scopes_of(part, out);
            }
        }
        Pred::Not(inner) => thread_scopes_of(inner, out),
        Pred::ThreadScope(inner) => out.push(inner),
        _ => {}
    }
}

/// The threads holding at least one message `inner` matches, over the whole
/// store. The inner term runs through the same planner as a query, so SQL
/// and FTS narrow it, and a message whose thread is already known to match
/// is never judged.
fn threads_matching(
    store: &EmailStore,
    inner: &Pred,
    lists: &Lists,
    now: i64,
) -> Result<std::collections::HashSet<i64>, Box<dyn Error>> {
    let (mut sql, residual, needs) = plan_parts(plan_query(inner), now);
    narrow_by_headers(store, &mut sql, residual.as_ref())?;
    narrow_by_disjunctions(store, &mut sql, residual.as_ref(), now)?;
    let compiled = residual.as_ref().map(|r| CompiledPred::compile(r, lists));
    let threads = std::cell::RefCell::new(std::collections::HashSet::new());
    store.stream_candidates(
        &sql,
        &needs,
        i64::MAX,
        &mut |row| {
            if threads.borrow().contains(&row.facts.thread_id) {
                return Ok(false);
            }
            match &compiled {
                None => Ok(true),
                Some(compiled) => {
                    let facts = load_extras(store, row, &needs, DerivedState::Stored)?;
                    Ok(compiled.matches(&facts, now).is_some())
                }
            }
        },
        &mut |row| {
            threads.borrow_mut().insert(row.facts.thread_id);
            Ok(true)
        },
    )?;
    Ok(threads.into_inner())
}

/// Convenience for tests: the plan a query string compiles to.
pub fn plan_of(query: &str) -> Result<Plan, Box<dyn Error>> {
    let pred = crate::rules::rules_engine::parse::parse_query(query)?;
    Ok(plan_query(&pred))
}

// ---------------------------------------------------------------------------
// SQL-narrowed classification
// ---------------------------------------------------------------------------

/// True when evaluating the predicate can read state the classification
/// overlay mutates (derived tags, placements, thread truth): its value for a
/// message may change between rounds, so it cannot pre-filter candidates.
fn overlay_dependent(pred: &Pred) -> bool {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().any(overlay_dependent),
        Pred::Not(p) => overlay_dependent(p),
        Pred::HasTag(_) | Pred::InFolder(_) | Pred::ThreadScope(_) => true,
        _ => false,
    }
}

/// Message ids that can possibly match `pred` during classification, from
/// one indexed SQL/FTS pass. Exact when the predicate reads no overlay
/// state; otherwise a sound superset (the SQL-expressible conjuncts alone
/// narrow, and the rounds re-evaluate the full predicate).
///
/// Residual verification runs with classification-visible state: manual
/// tags only, the server folder as the only placement.
fn classify_candidates(
    store: &EmailStore,
    pred: &Pred,
    lists: &Lists,
    now: i64,
) -> Result<Vec<i64>, Box<dyn Error>> {
    let plan = match plan_classify(pred) {
        // Superset mode: SQL narrowing only.
        Plan::Hybrid { sql, residual, .. } if overlay_dependent(&residual) => Plan::Fast(sql),
        plan => plan,
    };
    let (mut sql, residual, needs) = plan_parts(plan, now);
    narrow_by_headers(store, &mut sql, residual.as_ref())?;
    // `thread:` never reaches residual verification here (overlay-dependent).
    debug_assert!(!needs.threads);

    let compiled = residual.as_ref().map(|r| CompiledPred::compile(r, lists));
    let mut ids = Vec::new();
    store.stream_candidates(
        &sql,
        &needs,
        i64::MAX,
        &mut |row| match &compiled {
            None => Ok(true),
            Some(compiled) => {
                let facts = load_extras(store, row, &needs, DerivedState::Fresh)?;
                Ok(compiled.matches(&facts, now).is_some())
            }
        },
        &mut |row| {
            ids.push(row.id);
            Ok(true)
        },
    )?;
    Ok(ids)
}

/// Runs the ruleset over the store with per-rule SQL narrowing: SQLite
/// computes each rule's candidate set, facts materialize only for the union
/// of those sets, and the fixpoint evaluates each rule against its own
/// candidates. Returns outcomes for the active set only — every other
/// message's outcome is the default (server-folder placement, no derived
/// state), which [`EmailStore::apply_outcomes`] applies in SQL.
pub fn classify_store(
    store: &EmailStore,
    rules: &RuleSet,
    now: i64,
) -> Result<Vec<(i64, crate::rules::rules_engine::eval::Outcome)>, Box<dyn Error>> {
    let per_rule = rule_candidates(store, rules, now)?;
    classify_candidates_within(store, rules, now, &per_rule, None)
}

/// Per-rule candidate ids, one SQL narrowing per rule over the whole store.
/// This is the expensive half of a pass, and it does not depend on which
/// messages are being classified — a chunked pass computes it once and hands
/// the same slice to every chunk.
pub fn rule_candidates(
    store: &EmailStore,
    rules: &RuleSet,
    now: i64,
) -> Result<Vec<Vec<i64>>, Box<dyn Error>> {
    let mut per_rule: Vec<Vec<i64>> = Vec::with_capacity(rules.rules.len());
    for rule in &rules.rules {
        per_rule.push(classify_candidates(store, &rule.pred, &rules.lists, now)?);
    }
    Ok(per_rule)
}

/// The evaluating half of a pass: facts for the active set, thread truth,
/// then the fixpoint. `domain`, when given, keeps every rule's candidates
/// inside one chunk of messages; `None` is the whole store.
fn classify_candidates_within(
    store: &EmailStore,
    rules: &RuleSet,
    now: i64,
    per_rule: &[Vec<i64>],
    domain: Option<&[i64]>,
) -> Result<Vec<(i64, crate::rules::rules_engine::eval::Outcome)>, Box<dyn Error>> {
    use std::collections::{BTreeSet, HashMap, HashSet};

    let domain: Option<HashSet<i64>> = domain.map(|ids| ids.iter().copied().collect());
    let in_domain = |id: &i64| domain.as_ref().is_none_or(|set| set.contains(id));
    let active: BTreeSet<i64> =
        per_rule.iter().flatten().copied().filter(|id| in_domain(id)).collect();
    let active: Vec<i64> = active.into_iter().collect();

    // Facts for the active set only, loaded per the ruleset's needs.
    let needs = crate::rules::rules_engine::fact_needs(rules);
    let facts = store.load_facts_for_ids(&needs, &active)?;
    let index: HashMap<i64, usize> =
        facts.iter().enumerate().map(|(i, (id, _))| (*id, i)).collect();
    let candidates: Vec<Vec<usize>> = per_rule
        .iter()
        .map(|ids| ids.iter().filter_map(|id| index.get(id).copied()).collect())
        .collect();

    // Fixed thread-truth contributions: for each `thread:` scope, the
    // threads satisfied by messages *outside* the active set. Their overlay
    // never changes during the run (manual tags, server folder), so one
    // exact SQL-narrowed pass suffices; active messages re-evaluate per
    // round inside the fixpoint.
    let scopes = crate::rules::rules_engine::thread_scopes(rules);
    // Only the threads the active set belongs to can ever be asked about:
    // `classify_narrowed` looks truth up by the thread id of a message it is
    // classifying. A thread holding none of them contributes an entry no
    // round will read, so it is not worth the rows it would cost to find.
    let active_threads: HashSet<i64> =
        facts.iter().map(|(_, facts)| facts.thread_id).collect();
    let mut fixed_truth: crate::rules::rules_engine::eval::ThreadTruth =
        vec![Default::default(); scopes.len()];
    for (i, inner) in scopes.iter().enumerate() {
        let matching = thread_scope_matches_fixed(
            store,
            inner,
            &rules.lists,
            now,
            &index,
            &active_threads,
        )?;
        fixed_truth[i] = matching;
    }

    let compiled = crate::rules::rules_engine::eval::CompiledRules::compile(rules);
    Ok(compiled.classify_narrowed(&facts, &candidates, &fixed_truth, now))
}

/// The evaluating half of a pass on its own, over candidates a caller
/// already has from [`rule_candidates`].
///
/// [`classify_store`] runs both halves and reports their sum, which is the
/// right answer for a pass and the wrong one for a benchmark: the two halves
/// scale with the ruleset in different ways — narrowing is a query per rule
/// over the corpus, evaluation is a fixpoint over the candidates those
/// queries returned — and a sweep that cannot separate them cannot say which
/// one a thousand rules made expensive.
pub fn classify_with_candidates(
    store: &EmailStore,
    rules: &RuleSet,
    now: i64,
    per_rule: &[Vec<i64>],
) -> Result<Vec<(i64, crate::rules::rules_engine::eval::Outcome)>, Box<dyn Error>> {
    classify_candidates_within(store, rules, now, per_rule, None)
}

/// Outcomes and the messages they speak for — what a scoped run hands to
/// [`EmailStore::apply_outcomes_within`].
pub type ScopedOutcomes = (Vec<(i64, crate::rules::rules_engine::eval::Outcome)>, Vec<i64>);

/// Reclassifies exactly the messages whose state changed, widened to their
/// whole threads when the ruleset scopes by `thread:`. Returns the outcomes
/// and the domain they speak for — hand both to
/// [`EmailStore::apply_outcomes_within`] so the rest of the corpus keeps the
/// derived state it already has.
///
/// The changed set is small, so every rule is evaluated against it directly
/// instead of asking SQLite to narrow the corpus once per rule: the whole
/// point is that marking one message read must not cost a store-wide query.
pub fn classify_changed(
    store: &EmailStore,
    rules: &RuleSet,
    now: i64,
    changed: &[i64],
) -> Result<ScopedOutcomes, Box<dyn Error>> {
    let scopes = crate::rules::rules_engine::thread_scopes(rules);
    let domain = if scopes.is_empty() {
        let mut ids = changed.to_vec();
        ids.sort_unstable();
        ids.dedup();
        ids
    } else {
        store.thread_closure(changed)?
    };
    if domain.is_empty() {
        return Ok((Vec::new(), domain));
    }

    let needs = crate::rules::rules_engine::fact_needs(rules);
    let facts = store.load_facts_for_ids(&needs, &domain)?;
    // No SQL narrowing here: every message in the domain is a candidate for
    // every rule, and the fixpoint discards the ones that do not match.
    let all: Vec<usize> = (0..facts.len()).collect();
    let candidates: Vec<Vec<usize>> = vec![all; rules.rules.len()];

    // `domain` is a thread closure and every message in it is loaded above,
    // so a message outside the active set is one whose thread holds nothing
    // being classified — a thread no round ever asks about. There is no
    // fixed contribution to gather, and the pass that once looked for one
    // read the whole store to build a table nothing consulted.
    let fixed_truth: crate::rules::rules_engine::eval::ThreadTruth =
        vec![Default::default(); scopes.len()];

    let compiled = crate::rules::rules_engine::eval::CompiledRules::compile(rules);
    let outcomes = compiled.classify_narrowed(&facts, &candidates, &fixed_truth, now);
    // The domain the outcomes speak for: every message that was loaded, so a
    // rule that stopped matching one of them has its derived state cleared.
    Ok((outcomes, domain))
}

/// Messages per round of [`refresh_thread_keys`]: facts for this many load
/// at once, bodies included where a rule reads them.
const THREAD_KEY_CHUNK: usize = 2_000;

/// Brings the store's `thread` keys up to date with `rules`: runs the rules
/// that choose keys over every message they have not looked at, and records
/// what they chose. Run it before [`EmailStore::ensure_threads`], which
/// regroups when a key was added.
///
/// A key rule reads what a message says, plus the tags the reader applied
/// and its server folder (the parser holds it to that). A message is looked
/// at once per version of those rules, and again when a tag or a move
/// queues it for reclassification. `age` and `date:today` are judged
/// against the moment the rules first looked, so a key chosen for last
/// week's mail stays as that mail ages. New
/// mail is a handful of messages and each is evaluated directly; a changed
/// rule is the whole store, and SQL narrows each rule to its candidates
/// first.
pub fn refresh_thread_keys(
    store: &mut EmailStore,
    rules: &RuleSet,
    now: i64,
) -> Result<(), Box<dyn Error>> {
    use std::collections::{BTreeMap, HashSet};

    let keyed = crate::rules::rules_engine::thread_key_rules(rules);
    let fresh =
        store.thread_keys_pending(&crate::rules::rules_engine::thread_key_fingerprint(&keyed))?;
    // Messages grouped by the `now` the rules judge them against: new ones
    // against this moment, the rest against when the rules first looked.
    let mut rounds: BTreeMap<i64, Vec<i64>> = BTreeMap::new();
    let seen: HashSet<i64> = fresh.iter().copied().collect();
    if !fresh.is_empty() {
        rounds.insert(now, fresh);
    }
    // A key read from `tag:` or `in:` goes stale when the reader tags or
    // moves the message, and every such write queues it for the rules.
    if crate::rules::rules_engine::thread_keys_read_state(&keyed) {
        for (id, scanned_at) in store.thread_keys_queued()? {
            if !seen.contains(&id) {
                rounds.entry(scanned_at.unwrap_or(now)).or_default().push(id);
            }
        }
    }
    if rounds.is_empty() {
        return Ok(());
    }
    let needs = crate::rules::rules_engine::fact_needs(&keyed);
    let compiled = crate::rules::rules_engine::eval::CompiledRules::compile(&keyed);
    for (at, pending) in rounds {
        let narrowed: Option<HashSet<i64>> = if pending.len() > THREAD_KEY_CHUNK {
            Some(rule_candidates(store, &keyed, at)?.into_iter().flatten().collect())
        } else {
            None
        };
        for chunk in pending.chunks(THREAD_KEY_CHUNK) {
            let active: Vec<i64> = match &narrowed {
                Some(candidates) => chunk.iter().copied().filter(|id| candidates.contains(id)).collect(),
                None => chunk.to_vec(),
            };
            let facts = store.load_facts_for_ids(&needs, &active)?;
            let all: Vec<usize> = (0..facts.len()).collect();
            let candidates = vec![all; keyed.rules.len()];
            let keys: Vec<(i64, String)> = compiled
                .classify_narrowed(&facts, &candidates, &Vec::new(), at)
                .into_iter()
                .flat_map(|(id, outcome)| outcome.thread_keys.into_iter().map(move |key| (id, key)))
                .collect();
            store.record_thread_keys(chunk, &keys, at)?;
        }
    }
    Ok(())
}

/// Runs a whole-store pass in chunks, `priority` ids first, committing each
/// chunk on its own. No single transaction spans the corpus and the rows the
/// window is showing are correct before the pass has finished working
/// outward. `on_chunk(done, total)` fires after each chunk commits.
///
/// Chunks are whole threads ([`EmailStore::classification_chunks`]), so each
/// one reaches the same answer a single whole-store pass would.
pub fn classify_store_chunked(
    store: &mut EmailStore,
    rules: &RuleSet,
    now: i64,
    priority: &[i64],
    chunk_size: usize,
    on_chunk: &mut dyn FnMut(usize, usize),
) -> Result<PhysicalMoves, Box<dyn Error>> {
    let per_rule = rule_candidates(store, rules, now)?;
    let chunks = store.classification_chunks(priority, chunk_size)?;
    let total = chunks.len();
    let mut physical = PhysicalMoves::default();
    for (done, chunk) in chunks.into_iter().enumerate() {
        let outcomes = classify_candidates_within(store, rules, now, &per_rule, Some(&chunk))?;
        physical.absorb(physical_moves(&outcomes));
        store.apply_outcomes_within(&outcomes, Some(&chunk))?;
        on_chunk(done + 1, total);
    }
    // Every message has now been classified under this ruleset, so a folder
    // with no placements really is one no rule wants.
    store.prune_orphan_folders()?;
    // Ranking reads the corpus, so it runs once the chunks are all in. A
    // chunk of its own could only rank what it could see.
    store.rank_folders(&crate::rules::rules_engine::folder_rankings(rules))?;
    Ok(physical)
}

/// The server-side moves a classification pass asked for. Placements and
/// tags are the store's to rewrite from the outcomes; these two actions
/// move the message itself, so they are carried out separately once the
/// derived state is written.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct PhysicalMoves {
    /// The messages an `archive` action fired on.
    pub archive: Vec<i64>,
    /// The messages a `move` action fired on, with their target folder.
    pub moves: Vec<(i64, String)>,
    /// The messages a `delete` action fired on.
    pub delete: Vec<i64>,
}

impl PhysicalMoves {
    pub fn is_empty(&self) -> bool {
        self.archive.is_empty() && self.moves.is_empty() && self.delete.is_empty()
    }

    /// Folds another chunk's moves in.
    pub fn absorb(&mut self, other: PhysicalMoves) {
        self.archive.extend(other.archive);
        self.moves.extend(other.moves);
        self.delete.extend(other.delete);
    }
}

/// The `archive`, `move` and `delete` actions a set of outcomes fired.
pub fn physical_moves(
    outcomes: &[(i64, crate::rules::rules_engine::eval::Outcome)],
) -> PhysicalMoves {
    let mut physical = PhysicalMoves::default();
    for (id, outcome) in outcomes {
        if outcome.archive {
            physical.archive.push(*id);
        }
        // Withheld against an `archive` on the same message, so the two
        // lists never name it twice.
        if let Some(target) = &outcome.move_to {
            physical.moves.push((*id, target.clone()));
        }
        // Withheld against either of the others.
        if outcome.delete {
            physical.delete.push(*id);
        }
    }
    physical
}

/// Thread ids satisfied by a `thread:` scope's inner predicate among
/// messages outside the active set, evaluated exactly against their fixed
/// classification-visible state.
fn thread_scope_matches_fixed(
    store: &EmailStore,
    inner: &Pred,
    lists: &Lists,
    now: i64,
    active_index: &std::collections::HashMap<i64, usize>,
    active_threads: &std::collections::HashSet<i64>,
) -> Result<std::collections::HashSet<i64>, Box<dyn Error>> {
    let (mut sql, residual, needs) = plan_parts(plan_classify(inner), now);
    narrow_by_headers(store, &mut sql, residual.as_ref())?;
    let compiled = residual.as_ref().map(|r| CompiledPred::compile(r, lists));
    let mut threads = std::collections::HashSet::new();
    store.stream_candidates(
        &sql,
        &needs,
        i64::MAX,
        &mut |row| {
            // Ahead of the residual, which pays a query per row it judges: a
            // thread nothing under evaluation belongs to is never looked up,
            // so whether it satisfies the scope is not worth finding out.
            if !active_threads.contains(&row.facts.thread_id) {
                return Ok(false);
            }
            if active_index.contains_key(&row.id) {
                return Ok(false); // active: the fixpoint handles it per round
            }
            match &compiled {
                None => Ok(true),
                Some(compiled) => {
                    let facts = load_extras(store, row, &needs, DerivedState::Fresh)?;
                    Ok(compiled.matches(&facts, now).is_some())
                }
            }
        },
        &mut |row| {
            threads.insert(row.facts.thread_id);
            Ok(true)
        },
    )?;
    Ok(threads)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_plan_has_nothing_left_to_verify() {
        let (sql, residual, needs) = plan_parts(plan_of("github is:unread").unwrap(), 42);
        assert!(sql.fts.is_some());
        assert_eq!(sql.seen, Some(false));
        assert!(residual.is_none());
        assert_eq!(needs, ResidualNeeds { now: 42, ..Default::default() });
    }

    #[test]
    fn a_hybrid_plan_keeps_its_residual_and_what_it_reads() {
        let Plan::Hybrid { needs: planned, .. } = plan_of("to:bob").unwrap() else {
            panic!("`to:` is verified per row");
        };
        let (_, residual, needs) = plan_parts(plan_of("to:bob").unwrap(), 42);
        assert!(residual.is_some());
        assert_eq!(needs, ResidualNeeds { now: 42, ..planned });
    }
}
