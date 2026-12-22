//! Display rules: restyle how messages are listed — the From part and the
//! message (subject) part of a message list row — without touching stored
//! messages. The reading pane's header lines are left alone; only `show`
//! and `safe` below reach the shown message. One rule per line:
//!
//! ```text
//! <query> -> <action>[, <action>]...
//! ```
//!
//! The query is the normal message matcher — the same language as search
//! and the rules file (dev/rule-language.md): `nintendo and tag:store`,
//! `from:billing@ or is:flagged`, … Only `thread:` is rejected; a display
//! rule must be answerable from one message's facts.
//!
//! One term is this file's own: `view:<name>` restricts the rule to the
//! view the message list is showing. Each kind of view names itself:
//! `view:folder:Work/GitHub`, `view:account:Fastmail`, `view:tag:meta`,
//! `view:query:...`, `view:recent`, and `view:*` for any of them. A
//! pattern with no kind is a folder name, matched on the whole path or
//! any run of trailing segments, so `view:GitHub` is the GitHub folder
//! wherever it is.
//! It selects the view, so it stands beside the message conditions
//! (`view:GitHub, s:"Run failed"`) and cannot be written under `or` or
//! `not`. Several of them in one rule
//! read as a list: the rule applies in any of those views.
//!
//! A view answers to every name it has: a search for
//! `folder:GitHub failed` is the query it reads and the `folder:GitHub`
//! it names, so a rule written for that folder holds while the search is
//! on screen.
//!
//! Actions are display-only and written like rule actions (`<name> <value>`,
//! comma-separated). Each self.rules action takes an optional target —
//! `:from`, `:msg` — and applies to both parts without one:
//!
//! - `color[:from|:msg] <name|#rrggbb>` — text color
//! - `background[:from|:msg] <name|#rrggbb>` — fill behind the text
//! - `prefix[:from|:msg] <text>` / `suffix[:from|:msg] <text>`
//! - `rsuffix[:from|:msg] <text>`: a word pinned to the right edge of
//!   the part's column.
//!   Several on one part stack in file order with a space between them.
//!   The run keeps its place when the column scrolls sideways: the text
//!   moves under it, and an `align`/`ralign` on the same part measures
//!   to the run's left edge
//! - `match[:from|:msg] /regexp/ <modifier>...` — restyles just the text
//!   the regexp matches (case-insensitive, `\/` for a literal slash, `\,`
//!   for a comma — bare commas separate actions). The modifiers are
//!   `color <color>`, `background <color>`, `prefix <text>`, `suffix <text>`,
//!   `replace <text>` (`$1`/`${name}` expand the regexp's capture groups),
//!   `uppercase` and `lowercase`. Each `match` reads the text the ones
//!   before it produced, so a rule can match what an earlier `replace`
//!   left behind; where two of them cover the same text the earlier one's
//!   color is the one drawn
//! - `align[:from|:msg] /before/ /after/` — the whitespace between the two
//!   matches is stretched so the `after` text starts on one column across
//!   every row the action matched
//! - `ralign[:from|:msg] /before/ /after/` — the same gap, stretched so
//!   the `after` text ends at the pane's right edge instead
//! - `column :<name> <text>`: the text a custom message-list column
//!   holds for this message. The column is the one the configuration's
//!   `message_list_format` lists as `:<name>`; a name no column carries
//!   draws nothing (no target, last matching rule wins)
//!
//! Every `<text>` is one token — double-quoted when it holds spaces — and
//! may be followed by `color <color>` and `background <color>`, in either
//! order, each at most once: `prefix:from "Hello world" color red`. A
//! `<color>` is a palette name or `#rrggbb`.
//! - `show <text|html>` — which body version a matching message opens in
//!   (no target; the pane's toggle still switches afterwards)
//! - `safe` — a matching message loads its images without the "load
//!   images" button, even with `block_images` on (no target, no value)
//!   Images the message sizes one pixel square stay blocked; see
//!   `block_1px` in the configuration.
//! - `code` — a matching message is read for a verification code as it
//!   arrives, and one found is handed to the system for a browser to
//!   offer (no target, no value; see `crate::content::code_detect`)
//!
//! Rules are evaluated over the rows the GUI has loaded, never the whole
//! corpus; every matching rule applies, prefixes/suffixes accumulate in
//! file order and the last matching color/background wins per part.
//!
//! That is also why the badge actions are not here: `dot` and `count`
//! answer the whole store — the icon and the folder tree report mail no
//! window is showing — so they belong to the rules file, which is the file
//! that runs over the store (see [`crate::rules::badge`]).

use std::borrow::Cow;
use std::collections::HashMap;
use std::error::Error;
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

pub use crate::color::Rgb;
use crate::color::parse_color;

use crate::rules::rules_engine::eval::CompiledPred;
use crate::rules::rules_engine::{
    contains_thread_scope, fact_needs, reads_state, FactNeeds, Lists, Pred, Rule, RuleSet,
};
use crate::store::EmailStore;

/// Which of a message's body alternatives the pane shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BodyFormat {
    Text,
    Html,
}

/// A stylable part of a message row: the sender or the message (subject)
/// text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Part {
    From,
    Msg,
}

/// What an action applies to; no explicit target means both parts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Target {
    Both,
    From,
    Msg,
}

impl Target {
    fn includes(self, part: Part) -> bool {
        match self {
            Target::Both => true,
            Target::From => part == Part::From,
            Target::Msg => part == Part::Msg,
        }
    }
}

/// The case a `match` span is drawn in, when it is not the message's own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Case {
    Upper,
    Lower,
}

/// A `match /regexp/ <modifier>...` highlight: the spans the regexp matches
/// are restyled and may be rewritten, the rest of the part keeps its own.
#[derive(Debug, Clone)]
struct SpanHighlight {
    /// The regexp as written, for identity.
    pattern: String,
    regex: Regex,
    color: Option<Rgb>,
    background: Option<Rgb>,
    /// Text drawn just before a matching span, no separator added.
    prefix: String,
    /// Text drawn just after a matching span, no separator added.
    suffix: String,
    case: Option<Case>,
    /// What the matched text is drawn as instead of itself, with `$1` /
    /// `${name}` expanded from the regexp's capture groups.
    replace: Option<String>,
}

impl SpanHighlight {
    /// Whether the highlight changes the text and not only its colors.
    fn rewrites_text(&self) -> bool {
        !self.prefix.is_empty()
            || !self.suffix.is_empty()
            || self.case.is_some()
            || self.replace.is_some()
    }

    /// The matched text as the highlight draws it: prefix, the match (or
    /// the expanded `replace` text) in the case the rule asked for, suffix.
    fn rewrite(&self, matched: &str) -> String {
        let cased = match self.case {
            Some(Case::Upper) => matched.to_uppercase(),
            Some(Case::Lower) => matched.to_lowercase(),
            None => matched.to_string(),
        };
        format!("{}{cased}{}", self.prefix, self.suffix)
    }
}

// Regex is not PartialEq; compare by pattern text.
impl PartialEq for SpanHighlight {
    fn eq(&self, other: &Self) -> bool {
        self.pattern == other.pattern
            && self.color == other.color
            && self.background == other.background
            && self.prefix == other.prefix
            && self.suffix == other.suffix
            && self.case == other.case
            && self.replace == other.replace
    }
}

/// One drawn `match` span: a byte range of the display text and how it is
/// painted. A `None` keeps what the part around it uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MatchSpan {
    pub start: usize,
    pub end: usize,
    pub color: Option<Rgb>,
    pub background: Option<Rgb>,
}

/// One match a `match` action takes over the text as it stands, with its
/// `replace` already expanded from the captures.
struct Claim {
    start: usize,
    end: usize,
    replaced: Option<String>,
    /// Whether an earlier rule already colors the whole match, in which
    /// case the text still changes but the color stays that rule's.
    colored: bool,
}

/// Whether a match over `[start, end)` may be taken, and if so whether an
/// earlier rule's span already colors it: `None` where the match crosses
/// such a span's edge, which no single color can be drawn over.
fn span_over(spans: &[MatchSpan], start: usize, end: usize) -> Option<bool> {
    let mut colored = false;
    for span in spans {
        if start >= span.end || end <= span.start {
            continue;
        }
        if start < span.start || end > span.end {
            return None;
        }
        colored = true;
    }
    Some(colored)
}

/// `pos` moved by the edits that end at or before it.
fn shifted(shifts: &[(usize, isize)], pos: usize) -> usize {
    let shift = shifts
        .iter()
        .rev()
        .find(|(end, _)| *end <= pos)
        .map_or(0, |(_, shift)| *shift);
    (pos as isize + shift).max(0) as usize
}

/// Where an `align` action puts the text that follows the gap it stretches.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AlignEdge {
    /// `align`: on one column, shared by every row the action matched.
    Column,
    /// `ralign`: against the right edge of the part's column.
    Right,
}

/// An `align`/`ralign` action: two regexps with whitespace between them,
/// and that whitespace is what stretches.
#[derive(Debug, Clone)]
pub struct Alignment {
    /// Which align action in the file this is. Rows stretched by the same
    /// one line up together, so the drawing side groups by this number.
    id: usize,
    /// The two regexps as written, for identity.
    before: String,
    after: String,
    edge: AlignEdge,
    /// `before(gap)after`, so one search locates the gap.
    regex: Regex,
}

// Regex is not PartialEq; compare by the patterns it was built from.
impl PartialEq for Alignment {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
            && self.before == other.before
            && self.after == other.after
            && self.edge == other.edge
    }
}

impl Alignment {
    /// Rows an align action stretches share its column; this numbers the
    /// action, so the drawing side can tell one from another.
    pub fn id(&self) -> usize {
        self.id
    }

    pub fn edge(&self) -> AlignEdge {
        self.edge
    }

    /// Byte offset where the text after the gap starts, when both regexps
    /// match in order.
    fn gap_end(&self, text: &str) -> Option<usize> {
        Some(self.regex.captures(text)?.name(GAP_GROUP)?.end())
    }
}

/// The capture that holds the stretched whitespace. Named, because the
/// user's own regexps may bring capture groups of their own along.
const GAP_GROUP: &str = "inboxctl_align_gap";

#[derive(Debug, Clone, PartialEq)]
enum DisplayAction {
    Color(Target, Rgb),
    Background(Target, Rgb),
    Prefix(Target, Styled),
    Suffix(Target, Styled),
    /// `rsuffix`: a word pinned to the right edge of the column.
    RSuffix(Target, Styled),
    Match(Target, SpanHighlight),
    /// `align`/`ralign`: the gap between two matches stretches.
    Align(Target, Alignment),
    /// `column :<name> <text>`: what a custom message-list column holds.
    Column(String, Styled),
    /// `show <text|html>`: the body version a matching message opens in.
    Show(BodyFormat),
    /// `safe`: a matching message's images load without the button.
    Safe,
    /// `code`: a matching message is read for a verification code.
    Code,
    /// `action <name>`: the program asked what buttons this message gets.
    /// Unlike every other action here, this one changes nothing about how
    /// a row is drawn, so it takes no target and never reaches a
    /// [`Rewrite`].
    Action(String),
}


#[derive(Debug, Clone, PartialEq)]
struct DisplayRule {
    pred: Pred,
    /// `view:` terms; empty means the rule applies in every view.
    views: Vec<String>,
    actions: Vec<DisplayAction>,
}

impl DisplayRule {
    /// Whether the rule applies to the view on screen. A view answers to
    /// more than one name where it has more than one: a search for
    /// `folder:GitHub failed` is that query and that folder both.
    fn applies_in(&self, views: &[String]) -> bool {
        self.views.is_empty()
            || self
                .views
                .iter()
                .any(|pattern| views.iter().any(|view| view_matches(pattern, view)))
    }
}

/// What a folder view's name starts with. The other kinds carry their
/// own word; this one is also the kind a bare pattern is read as.
const FOLDER_VIEW: &str = "folder:";

/// Whether `pattern` covers `view`. Both name a kind of view
/// (`folder:Work/Clients`, `account:Fastmail`, `tag:meta`, `query:...`,
/// `recent`), so a folder and an account of the same name stay apart. A
/// pattern with no kind is a folder name, matched on the whole path or
/// any run of trailing segments, so `view:GitHub` is the GitHub folder
/// wherever it is in the tree. The one overlap is the word `recent`: it
/// names the unscoped view, and a folder called that needs
/// `view:folder:recent` to be told from it.
fn view_matches(pattern: &str, view: &str) -> bool {
    if view.is_empty() {
        return false;
    }
    if glob_matches(pattern, view) {
        return true;
    }
    let Some(path) = strip_kind(view, FOLDER_VIEW) else { return false };
    let pattern = strip_kind(pattern, FOLDER_VIEW).unwrap_or(pattern);
    glob_matches(pattern, path)
        || path.match_indices('/').any(|(at, _)| glob_matches(pattern, &path[at + 1..]))
}

/// The rest of `name` after `kind`, where it carries that kind.
fn strip_kind<'a>(name: &'a str, kind: &str) -> Option<&'a str> {
    (name.len() >= kind.len() && name[..kind.len()].eq_ignore_ascii_case(kind))
        .then(|| &name[kind.len()..])
}

/// Case-insensitive glob over the whole value: `*` covers any run of
/// characters, `?` covers one.
fn glob_matches(pattern: &str, value: &str) -> bool {
    let pattern: Vec<char> = pattern.to_lowercase().chars().collect();
    let value: Vec<char> = value.to_lowercase().chars().collect();
    // The usual two-cursor walk: on a mismatch the scan resumes one
    // character past where the last `*` was allowed to start.
    let (mut p, mut v) = (0, 0);
    let (mut star, mut resume) = (None, 0);
    while v < value.len() {
        if p < pattern.len() && (pattern[p] == '?' || pattern[p] == value[v]) {
            p += 1;
            v += 1;
        } else if p < pattern.len() && pattern[p] == '*' {
            star = Some(p);
            resume = v;
            p += 1;
        } else if let Some(at) = star {
            p = at + 1;
            resume += 1;
            v = resume;
        } else {
            return false;
        }
    }
    pattern[p..].iter().all(|c| *c == '*')
}

/// A parsed display-rules file, in file order.
#[derive(Debug, Clone, Default)]
pub struct DisplayRules {
    rules: Vec<DisplayRule>,
    /// Built on the first evaluation and reused by every later one. Not
    /// part of the value: two `DisplayRules` are equal when their rules
    /// are, whether or not either has been evaluated yet.
    prepared: OnceLock<Prepared>,
}

/// The half of an evaluation that depends only on the rules file.
///
/// [`DisplayRules::evaluate`] runs on every folder switch and on every
/// debounced keystroke in the search box, and the rows underneath it are
/// different each time — but the lists, the fact analysis and the compiled
/// predicates are not. Rebuilding them per call meant cloning and
/// recompiling every rule for every keystroke, which is the whole file's
/// worth of work to restyle five hundred rows.
#[derive(Debug, Clone)]
struct Prepared {
    /// What `load_facts_for_ids` has to load, from the same analysis
    /// classification uses.
    needs: FactNeeds,
    /// Whether any rule reads `tag:`/`in:`, which the fact loader leaves
    /// empty and the store has to be asked for separately.
    reads_state: bool,
    compiled: Vec<CompiledPred>,
    /// Where each compiled predicate sits in `DisplayRules::rules`. The
    /// two halves each hold a subset, so a compiled predicate no longer
    /// lines up with the full list by position.
    index: Vec<usize>,
}

impl Prepared {
    fn build(rules: &[DisplayRule], lists: &Lists) -> Prepared {
        let (index, chosen): (Vec<usize>, Vec<&DisplayRule>) =
            rules.iter().enumerate().unzip();
        let ruleset = RuleSet {
            rules: chosen
                .iter()
                .map(|rule| Rule {
                    id: 0,
                    text: String::new(),
                    pred: rule.pred.clone(),
                    actions: Vec::new(),
                    priority: 0,
                })
                .collect(),
            lists: lists.clone(),
        };
        Prepared {
            // fact_needs drives selective loading, exactly as classification.
            needs: fact_needs(&ruleset),
            reads_state: chosen.iter().any(|rule| reads_state(&rule.pred)),
            compiled: chosen
                .iter()
                .map(|rule| CompiledPred::compile(&rule.pred, lists))
                .collect(),
            index,
        }
    }
}

/// Equality is over the rules, so the cache never makes two identical files
/// compare unequal.
impl PartialEq for DisplayRules {
    fn eq(&self, other: &Self) -> bool {
        self.rules == other.rules
    }
}

/// The accumulated self.rules of one part of one message.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PartRewrite {
    /// Text to draw before the part, trailing separator included.
    pub prefix: String,
    /// Text to draw after the part, leading separator included.
    pub suffix: String,
    /// The pieces of `prefix` that carry colors of their own, as byte
    /// ranges over it, in order. A piece without any is not listed.
    pub prefix_spans: Vec<MatchSpan>,
    /// The same over `suffix`.
    pub suffix_spans: Vec<MatchSpan>,
    /// Words pinned to the right edge of the part's column, in file
    /// order, each in its own colors where the action gave them. Drawn
    /// with one space between them.
    pub rsuffix: Vec<Styled>,
    pub color: Option<Rgb>,
    pub background: Option<Rgb>,
}

impl PartRewrite {
    fn absorb_prefix(&mut self, prefix: &Styled) {
        let start = self.prefix.len();
        self.prefix.push_str(&prefix.text);
        if let Some(span) = prefix.span(start) {
            self.prefix_spans.push(span);
        }
        if !prefix.text.ends_with(char::is_whitespace) {
            self.prefix.push(' ');
        }
    }

    fn absorb_suffix(&mut self, suffix: &Styled) {
        if !suffix.text.starts_with(char::is_whitespace) {
            self.suffix.push(' ');
        }
        let start = self.suffix.len();
        self.suffix.push_str(&suffix.text);
        if let Some(span) = suffix.span(start) {
            self.suffix_spans.push(span);
        }
    }

    /// Stacks another pinned word behind the ones already there.
    fn absorb_rsuffix(&mut self, rsuffix: &Styled) {
        self.rsuffix.push(rsuffix.clone());
    }
}

/// A text an action draws: as written (quotes stripped), with the color
/// and background its `color`/`background` attributes gave it. A `None`
/// keeps the part's own.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Styled {
    pub text: String,
    pub color: Option<Rgb>,
    pub background: Option<Rgb>,
}

impl Styled {
    /// The text's colors as a span over a string it sits in at `start`;
    /// `None` when it has none of its own.
    fn span(&self, start: usize) -> Option<MatchSpan> {
        (self.color.is_some() || self.background.is_some()).then(|| MatchSpan {
            start,
            end: start + self.text.len(),
            color: self.color,
            background: self.background,
        })
    }
}

/// The combined effect of every rule matching one message.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Rewrite {
    pub from: PartRewrite,
    pub msg: PartRewrite,
    /// The body version a `show` action picked; the last matching rule
    /// wins, like colors.
    pub show: Option<BodyFormat>,
    /// Whether a `safe` action claimed the message, so its images load
    /// without the button.
    pub safe: bool,
    /// Whether a `code` action asked for the message to be read for a
    /// verification code.
    pub code: bool,
    /// Text a `column` action put in a custom message-list column, by
    /// lowercased column name. The last matching rule wins, as colors do.
    columns: HashMap<String, Styled>,
    /// `match` highlights, in rule order.
    matches: Vec<(Target, SpanHighlight)>,
    /// `align`/`ralign` actions, in rule order.
    aligns: Vec<(Target, Alignment)>,
    /// The programs `action` clauses named, in rule order, each once. The
    /// row carries them so the window knows what a message gets before it
    /// opens it, without asking a second time.
    actions: Vec<String>,
}

impl Rewrite {
    /// The programs this message's rules named, in file order.
    pub fn actions(&self) -> &[String] {
        &self.actions
    }

    fn absorb(&mut self, rule: &DisplayRule) {
        for action in &rule.actions {
            match action {
                DisplayAction::Color(target, color) => {
                    self.each_part(*target, |part| part.color = Some(*color));
                }
                DisplayAction::Background(target, color) => {
                    self.each_part(*target, |part| part.background = Some(*color));
                }
                DisplayAction::Prefix(target, text) => {
                    self.each_part(*target, |part| part.absorb_prefix(text));
                }
                DisplayAction::Suffix(target, text) => {
                    self.each_part(*target, |part| part.absorb_suffix(text));
                }
                DisplayAction::RSuffix(target, text) => {
                    self.each_part(*target, |part| part.absorb_rsuffix(text));
                }
                DisplayAction::Match(target, highlight) => {
                    self.matches.push((*target, highlight.clone()));
                }
                DisplayAction::Align(target, alignment) => {
                    self.aligns.push((*target, alignment.clone()));
                }
                DisplayAction::Column(name, text) => {
                    self.columns.insert(name.clone(), text.clone());
                }
                DisplayAction::Show(format) => {
                    self.show = Some(*format);
                }
                DisplayAction::Safe => self.safe = true,
                DisplayAction::Code => self.code = true,
                DisplayAction::Action(name) => {
                    if !self.actions.iter().any(|kept| kept == name) {
                        self.actions.push(name.clone());
                    }
                }
            }
        }
    }

    fn each_part(&mut self, target: Target, mut apply: impl FnMut(&mut PartRewrite)) {
        if target.includes(Part::From) {
            apply(&mut self.from);
        }
        if target.includes(Part::Msg) {
            apply(&mut self.msg);
        }
    }

    /// What a custom column holds for this message, if a rule filled it.
    pub fn column(&self, name: &str) -> Option<&Styled> {
        self.columns.get(name)
    }

    /// The self.rules of one part.
    pub fn part(&self, part: Part) -> &PartRewrite {
        match part {
            Part::From => &self.from,
            Part::Msg => &self.msg,
        }
    }

    /// The part's text as the `match` actions draw it — a span can carry a
    /// replacement, a prefix, a suffix and a case of its own — with the
    /// spans over the result as byte ranges shifted by `offset` (the drawn
    /// prefix length), sorted and non-overlapping.
    ///
    /// Each action reads the text the actions before it produced, so a
    /// rule may match what an earlier `replace` left behind. Colors are
    /// the earlier rule's: a match inside a span already colored rewrites
    /// its text and keeps that color, and one that crosses a colored
    /// span's edge is dropped.
    pub fn apply_matches<'a>(
        &self,
        part: Part,
        text: &'a str,
        offset: usize,
    ) -> (Cow<'a, str>, Vec<MatchSpan>) {
        let mut drawn: Cow<'a, str> = Cow::Borrowed(text);
        let mut spans: Vec<MatchSpan> = Vec::new();
        for (target, highlight) in &self.matches {
            if !target.includes(part) {
                continue;
            }
            // A `replace` expands the capture groups of the match it
            // stands for, so the expansion is done here, where the
            // captures are. The matches are collected before the text is
            // rebuilt, which the borrow on `drawn` asks for anyway.
            let mut claimed: Vec<Claim> = Vec::new();
            for captures in highlight.regex.captures_iter(&drawn) {
                let m = captures.get(0).expect(crate::labels::display_rules::WHOLE_MATCH);
                if m.start() == m.end() {
                    continue;
                }
                let Some(colored) = span_over(&spans, m.start(), m.end()) else {
                    continue;
                };
                let replaced = highlight.replace.as_ref().map(|template| {
                    let mut out = String::new();
                    captures.expand(template, &mut out);
                    out
                });
                claimed.push(Claim { start: m.start(), end: m.end(), replaced, colored });
            }
            if claimed.is_empty() {
                continue;
            }
            // Highlights that only recolor leave the text alone, which is
            // what most rules do and what keeps a row's string borrowed.
            let ranges: Vec<(usize, usize)> = if highlight.rewrites_text() {
                let mut out = String::with_capacity(drawn.len());
                let mut ranges = Vec::with_capacity(claimed.len());
                // Each edit's byte shift, against the text it ends in, so
                // the spans the earlier rules drew can be moved with it.
                let mut shifts: Vec<(usize, isize)> = Vec::with_capacity(claimed.len());
                let mut pos = 0;
                for claim in &claimed {
                    out.push_str(&drawn[pos..claim.start]);
                    let start = out.len();
                    let matched = claim.replaced.as_deref().unwrap_or(&drawn[claim.start..claim.end]);
                    out.push_str(&highlight.rewrite(matched));
                    ranges.push((start, out.len()));
                    shifts.push((claim.end, out.len() as isize - claim.end as isize));
                    pos = claim.end;
                }
                out.push_str(&drawn[pos..]);
                for span in &mut spans {
                    span.start = shifted(&shifts, span.start);
                    span.end = shifted(&shifts, span.end);
                }
                spans.retain(|span| span.start < span.end);
                drawn = Cow::Owned(out);
                ranges
            } else {
                claimed.iter().map(|claim| (claim.start, claim.end)).collect()
            };
            if highlight.color.is_none() && highlight.background.is_none() {
                continue;
            }
            for (claim, &(start, end)) in claimed.iter().zip(&ranges) {
                if claim.colored || start == end {
                    continue;
                }
                spans.push(MatchSpan {
                    start,
                    end,
                    color: highlight.color,
                    background: highlight.background,
                });
            }
        }
        spans.sort_unstable_by_key(|span| span.start);
        for span in &mut spans {
            span.start += offset;
            span.end += offset;
        }
        (drawn, spans)
    }

    /// The `align` action that stretches `text`, and the byte offset the
    /// text after the gap starts at. A part stretches once: the first
    /// action in rule order whose pair of regexps matches wins.
    pub fn alignment(&self, part: Part, text: &str) -> Option<(&Alignment, usize)> {
        self.aligns
            .iter()
            .filter(|(target, _)| target.includes(part))
            .find_map(|(_, alignment)| Some((alignment, alignment.gap_end(text)?)))
    }
}

impl DisplayRules {
    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    /// How many rules the file parsed to. Unlike the rules file, a repeated
    /// line here is kept: two identical display rules are two rules, and
    /// each is compiled and run.
    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Every `addresslist:<NAME>` the rules name, added to `out` in file
    /// order, each name once.
    pub fn referenced_addresslists(&self, out: &mut Vec<String>) {
        for rule in &self.rules {
            crate::rules::addresslists::referenced_names(&rule.pred, out);
        }
    }

    /// Evaluates the rules against the given messages (the rows the GUI has
    /// loaded), returning a rewrite per matching message id. Facts load
    /// restricted to `ids` and to what the rule queries can actually read.
    /// `views` is what the message list is showing, by every name it
    /// answers to: `folder:<path>`, `account:<name>`, `tag:<name>`,
    /// `query:<text>`, `recent`. Rules with a `view:` term are skipped
    /// where none of the names match.
    pub fn evaluate(
        &self,
        store: &EmailStore,
        ids: &[i64],
        now: i64,
        views: &[String],
    ) -> Result<HashMap<i64, Rewrite>, Box<dyn Error>> {
        if self.rules.is_empty() || ids.is_empty() {
            return Ok(HashMap::new());
        }
        let prepared = self.prepared()?;
        let mut facts = store.load_facts_for_ids(&prepared.needs, ids)?;
        // `tag:`/`in:` read stored derived state (query semantics), which
        // the fact loader leaves empty.
        if prepared.reads_state {
            let mut state = store.load_row_states(ids)?;
            for (id, facts) in &mut facts {
                if let Some((tags, folders)) = state.remove(id) {
                    facts.tags = tags;
                    facts.folders = folders;
                }
            }
        }
        let mut out = HashMap::new();
        for (id, facts) in &facts {
            for (position, compiled) in prepared.index.iter().zip(&prepared.compiled) {
                let rule = &self.rules[*position];
                if rule.applies_in(views) && compiled.matches(facts, now).is_some() {
                    out.entry(*id).or_insert_with(Rewrite::default).absorb(rule);
                }
            }
        }
        Ok(out)
    }


    /// The rules that apply to the view on screen, as their place in the
    /// file. Evaluation uses it per message; on its own it answers what a
    /// view would restyle at all.
    pub fn applying_in(&self, views: &[String]) -> Vec<usize> {
        self.rules
            .iter()
            .enumerate()
            .filter(|(_, rule)| rule.applies_in(views))
            .map(|(index, _)| index)
            .collect()
    }

    /// Every rule's actions in one rewrite, as though all of them matched.
    /// Tests that only care what an action does skip the store this way.
    #[cfg(test)]
    pub(crate) fn rewrite_of_every_rule(&self) -> Rewrite {
        let mut rewrite = Rewrite::default();
        for rule in &self.rules {
            rewrite.absorb(rule);
        }
        rewrite
    }

    /// The per-file half of an evaluation, built once. A failure to resolve
    /// the lists is not cached, so a run that could not read the rules file
    /// is retried rather than remembered.
    fn prepared(&self) -> Result<&Prepared, Box<dyn Error>> {
        if let Some(prepared) = self.prepared.get() {
            return Ok(prepared);
        }
        let built = Prepared::build(&self.rules, &self.resolve_lists()?);
        // Two threads racing here both build the same thing and one is
        // dropped; the winner is what every later call reads.
        Ok(self.prepared.get_or_init(|| built))
    }

    /// Named references resolve the way interactive queries do: address
    /// lists from their own files, subject lists from the rules file. A
    /// name nothing backs never matches.
    fn resolve_lists(&self) -> Result<Lists, Box<dyn Error>> {
        crate::rules::rules_engine::resolve_lists(self.rules.iter().map(|rule| &rule.pred))
    }
}

/// Parses a display-rules file. Blank lines and lines starting with `#`
/// are skipped; all errors are reported at once, one per line, and a file
/// with any error yields no rules.
pub fn parse_display_rules(text: &str) -> Result<DisplayRules, String> {
    let (rules, errors) = parse_display_rules_lenient(text);
    if errors.is_empty() { Ok(rules) } else { Err(errors) }
}

/// Every rule of a display-rules file that parses, and the report on the
/// lines that do not (empty when there are none). A bad line costs that
/// rule alone.
pub fn parse_display_rules_lenient(text: &str) -> (DisplayRules, String) {
    let mut rules = Vec::new();
    let mut errors = Vec::new();
    for line in crate::rules::rules_engine::lines::logical_lines(text, false).0 {
        match parse_rule(line.text.trim()) {
            Ok(rule) => rules.push(rule),
            Err(message) => errors.push(format!("line {}: {message}", line.number)),
        }
    }
    // Rows lined up by the same align action share a column, so each
    // action is numbered once the whole file has parsed.
    let mut aligns = 0;
    for action in rules.iter_mut().flat_map(|rule| rule.actions.iter_mut()) {
        if let DisplayAction::Align(_, alignment) = action {
            alignment.id = aligns;
            aligns += 1;
        }
    }
    (DisplayRules { rules, prepared: OnceLock::new() }, errors.join("\n"))
}

fn parse_rule(line: &str) -> Result<DisplayRule, String> {
    let (query, actions) =
        split_arrow(line).ok_or(crate::labels::display_rules::EXPECTED_QUERY_ACTION_ACTION)?;
    let query = query.trim();
    if query.is_empty() {
        return Err(crate::labels::display_rules::EMPTY_QUERY_BEFORE.to_string());
    }
    let pred = crate::rules::rules_engine::parse::parse_query_without_passphrases(query)
        .map_err(|error| crate::labels::display_rules::invalid_query(query, &error))?;
    if contains_thread_scope(&pred) {
        return Err(crate::labels::display_rules::THREAD_NOT_SUPPORTED_DISPLAY_RULES.to_string());
    }
    let (pred, views) = take_views(pred)?;
    let mut rule = DisplayRule { pred, views, actions: Vec::new() };
    for action in split_actions(actions) {
        let action = action.trim();
        if action.is_empty() {
            continue;
        }
        rule.actions.push(parse_action(action)?);
    }
    if rule.actions.is_empty() {
        return Err(crate::labels::display_rules::EXPECTED_AT_LEAST_ONE_ACTION_AFTER.to_string());
    }
    Ok(rule)
}

/// Splits the `view:` terms off a parsed query. They guard the whole
/// rule, so they are read out of the conditions and kept beside them; a
/// query left with nothing else applies to every message the view holds.
fn take_views(pred: Pred) -> Result<(Pred, Vec<String>), String> {
    let mut views = Vec::new();
    let kept = match pred {
        Pred::And(parts) => {
            let mut kept = Vec::new();
            for part in parts {
                match view_term(&part) {
                    Some(pattern) => views.push(pattern),
                    None => {
                        reject_nested_view(&part)?;
                        kept.push(part);
                    }
                }
            }
            if kept.len() == 1 { kept.pop().expect(crate::labels::display_rules::ONE_CONDITION) } else { Pred::And(kept) }
        }
        other => match view_term(&other) {
            Some(pattern) => {
                views.push(pattern);
                // Nothing left to ask of the message: every one the view
                // holds matches.
                Pred::And(Vec::new())
            }
            None => {
                reject_nested_view(&other)?;
                other
            }
        },
    };
    Ok((kept, views))
}

/// The name a `view:` term carries, for a term that is one.
fn view_term(pred: &Pred) -> Option<String> {
    match pred {
        Pred::FieldGlob { field, pattern } if field == "view" => Some(pattern.clone()),
        Pred::FieldPhrase { field, value } | Pred::FieldExact { field, value }
            if field == "view" =>
        {
            Some(value.clone())
        }
        _ => None,
    }
}

/// Rejects a `view:` term the rule cannot honour: one under `or`, `not`
/// or parentheses, where it would have to be answered per message, and
/// the regexp form, which the view name is not read with.
fn reject_nested_view(pred: &Pred) -> Result<(), String> {
    if matches!(pred, Pred::FieldRegex { field, .. } if field == "view") {
        return Err(crate::labels::display_rules::VIEW_TAKES_NAME_OR_GLOB_VIEW.to_string());
    }
    let nested = match pred {
        Pred::And(parts) | Pred::Or(parts) => parts.iter().any(mentions_view),
        Pred::Not(part) => mentions_view(part),
        _ => false,
    };
    if nested {
        return Err("`view:` selects the view a rule applies in, so it stands beside the \
                    message conditions and cannot be written under `or`, `not` or \
                    parentheses"
            .to_string());
    }
    Ok(())
}

fn mentions_view(pred: &Pred) -> bool {
    match pred {
        Pred::And(parts) | Pred::Or(parts) => parts.iter().any(mentions_view),
        Pred::Not(part) => mentions_view(part),
        Pred::FieldGlob { field, .. }
        | Pred::FieldPhrase { field, .. }
        | Pred::FieldExact { field, .. }
        | Pred::FieldRegex { field, .. } => field == "view",
        _ => false,
    }
}

fn parse_action(action: &str) -> Result<DisplayAction, String> {
    // `safe` carries no value, so it is recognized before the name/value
    // split a self.rules action needs.
    match action.to_lowercase().as_str() {
        "safe" => return Ok(DisplayAction::Safe),
        "code" => return Ok(DisplayAction::Code),
        "safe:" | "code:" => {
            return Err(crate::labels::display_rules::unknown_action(action));
        }
        // Written here by habit, or moved here from the rules file: the
        // badge answers the whole store, which this file never sees.
        "dot" | "count" => {
            return Err(format!(
                "`{action}` is a rules-file action, not a display rule — display rules \
                 only restyle the rows the window has loaded"
            ));
        }
        _ => {}
    }
    // Same shape as rule actions: `<name> <value>`, whitespace-separated.
    let (name, value) = action
        .split_once(char::is_whitespace)
        .ok_or_else(|| crate::labels::display_rules::action_missing_value(action))?;
    let value = value.trim();
    if value.is_empty() {
        return Err(crate::labels::display_rules::action_missing_value(name));
    }
    // `<name>[:from|:msg]`; no target means both parts.
    let (base, target) = match name.split_once(':') {
        None => (name, Target::Both),
        Some((base, "from")) => (base, Target::From),
        Some((base, "msg")) => (base, Target::Msg),
        Some((base, other)) => {
            return Err(format!(
                "unknown target `{other}` on `{base}` (expected `{base}`, `{base}:from` \
                 or `{base}:msg`)"
            ));
        }
    };
    match base.to_lowercase().as_str() {
        "color" => Ok(DisplayAction::Color(target, parse_color(value)?)),
        "background" | "bg" => Ok(DisplayAction::Background(target, parse_color(value)?)),
        "prefix" => Ok(DisplayAction::Prefix(target, parse_styled(value, "prefix")?)),
        "suffix" => Ok(DisplayAction::Suffix(target, parse_styled(value, "suffix")?)),
        "rsuffix" => Ok(DisplayAction::RSuffix(target, parse_styled(value, "rsuffix")?)),
        "match" => Ok(DisplayAction::Match(target, parse_span_highlight(value)?)),
        name @ ("align" | "ralign") => {
            let edge = if name == "ralign" { AlignEdge::Right } else { AlignEdge::Column };
            Ok(DisplayAction::Align(target, parse_alignment(value, name, edge)?))
        }
        // `column` names the column it fills in its value, so a
        // `:from`/`:msg` target is not one of its own.
        "column" if target != Target::Both => {
            Err(crate::labels::display_rules::COLUMN_TAKES_NO_TARGET_EXPECTED_COLUMN.to_string())
        }
        "column" => {
            let (name, text) = value
                .split_once(char::is_whitespace)
                .ok_or_else(|| crate::labels::display_rules::column_missing_text_put_there(value))?;
            let text = text.trim();
            if unquote(text).is_empty() {
                return Err(crate::labels::display_rules::column_missing_text_put_there(name));
            }
            let name = crate::settings::config::custom_column_name(name).ok_or_else(|| {
                format!(
                    "`{name}` is not a column name (expected `:name`, the way \
                     `message_list_format` writes a custom column)"
                )
            })?;
            Ok(DisplayAction::Column(name, parse_styled(text, "column")?))
        }
        // `show` picks the whole body's version; a part target is
        // meaningless on it.
        "action" if target != Target::Both => Err(
            crate::labels::display_rules::ACTION_TAKES_NO_TARGET_EXPECTED_ACTION
                .to_string(),
        ),
        "action" => {
            let name = value.trim();
            // A name stands for a file in the actions directory, so a
            // relative path with a separator in it would be read against a
            // directory the writer is not thinking of.
            if !Path::new(name).is_absolute() && name.contains(std::path::is_separator) {
                return Err(format!(
                    "`action {name}` must name a program in the actions directory \
                     or give an absolute path"
                ));
            }
            Ok(DisplayAction::Action(name.to_string()))
        }
        "show" if target != Target::Both => {
            Err(crate::labels::display_rules::SHOW_TAKES_NO_TARGET_EXPECTED_SHOW.to_string())
        }
        "show" => match value.to_lowercase().as_str() {
            "text" => Ok(DisplayAction::Show(BodyFormat::Text)),
            "html" => Ok(DisplayAction::Show(BodyFormat::Html)),
            other => Err(crate::labels::display_rules::unknown_format_expected_show_text_or(other)),
        },
        // Reached when the badge action carried style modifiers, so the
        // bare-word arm above did not see it.
        "dot" | "count" => Err(format!(
            "`{base}` is a rules-file action, not a display rule — display rules only \
             restyle the rows the window has loaded"
        )),
        // Reached only when something followed the bare word.
        "safe" => Err(crate::labels::display_rules::safe_takes_no_target_no_value(value)),
        "code" => Err(crate::labels::display_rules::code_takes_no_target_no_value(value)),
        other => Err(format!(
            "unknown action `{other}` (expected color, background, prefix, suffix, \
             rsuffix, match, align, ralign, column, show, safe, code or action)"
        )),
    }
}

/// Reads one `/regexp/` off the front of `value` with the rule language's
/// own reader, so `\/` is a literal slash here as it is there. Returns
/// the pattern and what follows the closing slash; `usage` spells the
/// whole action out when the literal is missing.
fn parse_regex_literal<'a>(
    value: &'a str,
    name: &str,
    usage: &str,
) -> Result<(String, &'a str), String> {
    use crate::rules::rules_engine::scan::{RegexLiteralError, read_regex};
    read_regex(value).map_err(|error| match error {
        RegexLiteralError::Missing => format!("expected `{usage}`"),
        RegexLiteralError::Unterminated => crate::labels::display_rules::unterminated_regex(name),
    })
}

/// What may follow the regexp of a `match`, for the error messages.
const MATCH_MODIFIERS: &str = "expected `color <color>`, `background <color>`, `prefix <text>`, \
                              `suffix <text>`, `replace <text>`, `uppercase` or `lowercase`";

/// Parses `/regexp/ <modifier>...`, compiling the regex case-insensitively.
fn parse_span_highlight(value: &str) -> Result<SpanHighlight, String> {
    let (pattern, after) =
        parse_regex_literal(value, "match", crate::labels::display_rules::MATCH_REGEXP_MODIFIER)?;
    let regex = Regex::new(&format!("(?i){pattern}"))
        .map_err(|error| crate::labels::display_rules::invalid_regex_match(&error))?;
    let mut highlight = SpanHighlight {
        pattern,
        regex,
        color: None,
        background: None,
        prefix: String::new(),
        suffix: String::new(),
        case: None,
        replace: None,
    };
    let modifiers = split_modifiers(after);
    if modifiers.is_empty() {
        return Err(crate::labels::display_rules::match_regexp_missing_modifier(MATCH_MODIFIERS));
    }
    let mut modifiers = modifiers.into_iter();
    while let Some(word) = modifiers.next() {
        let name = word.to_lowercase();
        match name.as_str() {
            "uppercase" => highlight.case = Some(Case::Upper),
            "lowercase" => highlight.case = Some(Case::Lower),
            "color" | "background" | "bg" | "prefix" | "suffix" | "replace" => {
                let value = modifiers
                    .next()
                    .ok_or_else(|| crate::labels::display_rules::match_missing_value(word))?;
                match name.as_str() {
                    "prefix" => highlight.prefix = unquote(value).to_string(),
                    "suffix" => highlight.suffix = unquote(value).to_string(),
                    "replace" => highlight.replace = Some(unquote(value).to_string()),
                    "color" => highlight.color = Some(parse_color(value)?),
                    _ => highlight.background = Some(parse_color(value)?),
                }
            }
            _ => {
                return Err(crate::labels::display_rules::unknown_modifier_match(
                    word,
                    MATCH_MODIFIERS,
                ));
            }
        }
    }
    Ok(highlight)
}

/// Parses `<text> [color <color>] [background <color>]`: the first token
/// is the text, double-quoted when it holds spaces, and what follows are
/// its attributes, in either order and each at most once. `action` names
/// the action for the error messages.
fn parse_styled(value: &str, action: &str) -> Result<Styled, String> {
    let mut tokens = split_modifiers(value).into_iter();
    let text = tokens
        .next()
        .ok_or_else(|| crate::labels::display_rules::action_missing_value(action))?;
    let mut styled = Styled { text: unquote(text).to_string(), color: None, background: None };
    while let Some(word) = tokens.next() {
        let slot = match word.to_lowercase().as_str() {
            "color" => &mut styled.color,
            "background" | "bg" => &mut styled.background,
            _ => {
                return Err(crate::labels::display_rules::unexpected_after(
                    word,
                    format!("{action} {text}"),
                ));
            }
        };
        if slot.is_some() {
            return Err(crate::labels::display_rules::attribute_given_twice(word, action));
        }
        let value = tokens
            .next()
            .ok_or_else(|| crate::labels::display_rules::attribute_missing_color(word, action))?;
        *slot = Some(parse_color(value)?);
    }
    Ok(styled)
}

/// Splits a `match`'s modifiers on whitespace, keeping a double-quoted run
/// in one piece so a prefix or suffix can carry spaces.
fn split_modifiers(modifiers: &str) -> Vec<&str> {
    let bytes = modifiers.as_bytes();
    let mut out = Vec::new();
    let mut start = None;
    let mut in_quotes = false;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' => {
                in_quotes = !in_quotes;
                start.get_or_insert(i);
            }
            c if c.is_ascii_whitespace() && !in_quotes => {
                if let Some(from) = start.take() {
                    out.push(&modifiers[from..i]);
                }
            }
            _ => {
                start.get_or_insert(i);
            }
        }
    }
    if let Some(from) = start {
        out.push(&modifiers[from..]);
    }
    out
}

/// Parses `/before/ /after/` into the one regex that finds the gap: the
/// two patterns with the stretched whitespace captured between them. Both
/// are wrapped, so an alternation in either stays on its own side.
fn parse_alignment(value: &str, name: &str, edge: AlignEdge) -> Result<Alignment, String> {
    let usage = crate::labels::display_rules::before_after(name);
    let (before, rest) = parse_regex_literal(value, name, &usage)?;
    let rest = rest.trim_start();
    if rest.is_empty() {
        return Err(crate::labels::display_rules::missing_second_regexp(name, &before));
    }
    let (after, rest) = parse_regex_literal(rest, name, &usage)?;
    let rest = rest.trim();
    if !rest.is_empty() {
        return Err(crate::labels::display_rules::unexpected_after(rest, &usage));
    }
    let regex = Regex::new(&format!("(?i)(?:{before})(?<{GAP_GROUP}>\\s*)(?:{after})"))
        .map_err(|error| crate::labels::display_rules::invalid_regex(name, &error))?;
    Ok(Alignment { id: 0, before, after, edge, regex })
}

/// Splits at the first `->` outside double quotes, so a quoted phrase in
/// the query can contain a literal arrow.
fn split_arrow(line: &str) -> Option<(&str, &str)> {
    let bytes = line.as_bytes();
    let mut in_quotes = false;
    for i in 0..bytes.len() {
        match bytes[i] {
            b'"' => in_quotes = !in_quotes,
            b'-' if !in_quotes && bytes.get(i + 1) == Some(&b'>') => {
                return Some((&line[..i], &line[i + 2..]));
            }
            _ => {}
        }
    }
    None
}

/// Splits the action list on commas outside double quotes; a backslash
/// escapes the next character (so `\,` inside a `match` regex stays put).
fn split_actions(actions: &str) -> Vec<&str> {
    let bytes = actions.as_bytes();
    let mut out = Vec::new();
    let mut start = 0;
    let mut in_quotes = false;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\\' => i += 1,
            b'"' => in_quotes = !in_quotes,
            b',' if !in_quotes => {
                out.push(&actions[start..i]);
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out.push(&actions[start..]);
    out
}

/// Strips one pair of surrounding double quotes, letting prefixes and
/// suffixes carry leading/trailing spaces or literal commas.
fn unquote(s: &str) -> &str {
    s.strip_prefix('"')
        .and_then(|s| s.strip_suffix('"'))
        .unwrap_or(s)
}

/// Path of the user's display-rules file
/// (`$XDG_CONFIG_HOME/inboxctl/display-rules`).
pub fn display_rules_file_path() -> Result<std::path::PathBuf, Box<dyn std::error::Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("display-rules"))
}

/// Loads the rules from the user's display-rules file. A missing file is
/// an empty ruleset.
pub fn load_display_rules_file() -> Result<DisplayRules, Box<dyn std::error::Error>> {
    let path = display_rules_file_path()?;
    let Some(text) = crate::shared::config_file::read_optional(&path)? else {
        return Ok(DisplayRules::default());
    };
    let (rules, errors) = parse_display_rules_lenient(&text);
    if !errors.is_empty() {
        crate::debug_log!(
            "{}",
            crate::labels::display_rules::invalid_display_rules_file_n(path.display(), &errors)
        );
    }
    Ok(rules)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parsed(text: &str) -> DisplayRules {
        parse_display_rules(text).expect("rules parse")
    }

    #[test]
    fn a_line_that_does_not_parse_costs_that_rule_alone() {
        let text = "x -> color red\nx -> sparkle bright\ny -> suffix !\n";
        let (rules, errors) = parse_display_rules_lenient(text);
        assert_eq!(rules.len(), 2);
        assert!(errors.starts_with("line 2:"), "{errors}");
        assert_eq!(errors.lines().count(), 1, "{errors}");
        assert!(parse_display_rules(text).is_err());
    }

    fn query(text: &str) -> Pred {
        crate::rules::rules_engine::parse::parse_query(text).expect("query parses")
    }

    fn rewrite_of(rules: &DisplayRules) -> Rewrite {
        rules.rewrite_of_every_rule()
    }

    const RED: Rgb = (0xe0, 0x6c, 0x75);
    const BLUE: Rgb = (0x61, 0xaf, 0xef);
    const GREEN: Rgb = (0x98, 0xc3, 0x79);

    /// The `match` spans over an untouched text, as `(start, end, color)`.
    fn spans_in(
        rewrite: &Rewrite,
        part: Part,
        text: &str,
        offset: usize,
    ) -> Vec<(usize, usize, Rgb)> {
        let (drawn, spans) = rewrite.apply_matches(part, text, offset);
        assert_eq!(drawn, text, "the highlights rewrote the text");
        spans
            .into_iter()
            .map(|span| (span.start, span.end, span.color.expect("a span color")))
            .collect()
    }

    #[test]
    fn referenced_addresslists_walks_every_rule_once_per_name() {
        let rules = parsed(
            "addresslist:Team -> prefix T\n\
             not (addresslist:VIP or addresslist:Team) -> suffix x\n",
        );
        let mut names = vec!["VIP".to_string()];
        rules.referenced_addresslists(&mut names);
        assert_eq!(names, ["VIP", "Team"]);
    }

    #[test]
    fn the_pattern_is_the_normal_message_matcher() {
        let rules = parsed("Nintendo and tag:store -> suffix 💸");
        assert_eq!(rules.rules.len(), 1);
        assert_eq!(rules.rules[0].pred, query("Nintendo and tag:store"));
    }

    #[test]
    fn untargeted_actions_style_both_parts() {
        let rewrite = rewrite_of(&parsed("x -> color red, prefix 🐸"));
        assert_eq!(rewrite.from.color, Some(RED));
        assert_eq!(rewrite.msg.color, Some(RED));
        assert_eq!(rewrite.from.prefix, "🐸 ");
        assert_eq!(rewrite.msg.prefix, "🐸 ");
    }

    #[test]
    fn targeted_actions_style_one_part() {
        let rewrite = rewrite_of(&parsed(
            "x -> color:from red, background:msg white, prefix:from 🐸, suffix:msg 💸",
        ));
        assert_eq!(rewrite.from.color, Some(RED));
        assert_eq!(rewrite.msg.color, None);
        assert_eq!(rewrite.msg.background, Some((0xff, 0xff, 0xff)));
        assert_eq!(rewrite.from.background, None);
        assert_eq!(rewrite.from.prefix, "🐸 ");
        assert_eq!(rewrite.msg.prefix, "");
        assert_eq!(rewrite.msg.suffix, " 💸");
        assert_eq!(rewrite.from.suffix, "");
    }

    #[test]
    fn rsuffixes_stack_behind_each_other_in_file_order() {
        let rewrite = rewrite_of(&parsed(
            "x -> suffix:msg 💸\nx -> rsuffix:msg PR-1\nx -> rsuffix:msg \"3 files\"",
        ));
        // The first word is the text, so a two-word text needs quotes.
        let words: Vec<&str> = rewrite.msg.rsuffix.iter().map(|r| r.text.as_str()).collect();
        assert_eq!(words, ["PR-1", "3 files"]);
        assert_eq!(rewrite.msg.suffix, " 💸");
        assert!(rewrite.from.rsuffix.is_empty());
    }

    #[test]
    fn a_quoted_rsuffix_keeps_the_spacing_it_was_written_with() {
        let rewrite = rewrite_of(&parsed("x -> rsuffix:from \"  PR-1\""));
        assert_eq!(rewrite.from.rsuffix[0].text, "  PR-1");
        assert_eq!(rewrite.from.rsuffix[0].color, None);
    }

    #[test]
    fn a_text_takes_color_and_background_attributes_in_either_order() {
        let rewrite = rewrite_of(&parsed(
            "x -> rsuffix:msg PR-1 color #ff0000, \
             rsuffix:msg \"3 files\" background #000000 color green, \
             prefix:from Hello bg #111111, suffix:from World color blue",
        ));
        assert_eq!(rewrite.msg.rsuffix[0].color, Some((255, 0, 0)));
        assert_eq!(rewrite.msg.rsuffix[0].background, None);
        assert_eq!(rewrite.msg.rsuffix[1].text, "3 files");
        assert_eq!(rewrite.msg.rsuffix[1].background, Some((0, 0, 0)));
        assert!(rewrite.msg.rsuffix[1].color.is_some());
        assert_eq!(rewrite.from.prefix_spans[0].background, Some((0x11, 0x11, 0x11)));
        assert_eq!(rewrite.from.prefix_spans[0].color, None);
        assert!(rewrite.from.suffix_spans[0].color.is_some());
    }

    #[test]
    fn the_first_word_is_always_the_text() {
        let rewrite = rewrite_of(&parsed("x -> prefix:from color color red"));
        assert_eq!(rewrite.from.prefix, "color ");
        assert_eq!(rewrite.from.prefix_spans[0].color, Some(RED));
    }

    #[test]
    fn prefix_and_suffix_spans_cover_their_own_piece_and_not_the_separator() {
        let rewrite = rewrite_of(&parsed(
            "x -> prefix:msg A, prefix:msg BB color red, suffix:msg Z color blue, suffix:msg YY",
        ));
        assert_eq!(rewrite.msg.prefix, "A BB ");
        assert_eq!(rewrite.msg.suffix, " Z YY");
        let ranges: Vec<(usize, usize)> =
            rewrite.msg.prefix_spans.iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(ranges, [(2, 4)]);
        let ranges: Vec<(usize, usize)> =
            rewrite.msg.suffix_spans.iter().map(|s| (s.start, s.end)).collect();
        assert_eq!(ranges, [(1, 2)]);
        // A piece without attributes adds no span.
        assert_eq!(rewrite.msg.prefix_spans.len(), 1);
    }

    #[test]
    fn a_text_refuses_a_bare_second_word_a_repeat_and_a_missing_color() {
        for (rule, expected) in [
            ("x -> rsuffix:msg 3 files", "files"),
            ("x -> rsuffix:msg PR-1 red", "red"),
            ("x -> prefix:from Hi color red color blue", "given twice"),
            ("x -> suffix:from Hi bg #000 background red", "given twice"),
            ("x -> prefix:from Hi color", "missing a color"),
            ("x -> prefix:from Hi color nosuch", "unknown color"),
        ] {
            let error = parse_display_rules(rule).unwrap_err();
            assert!(error.contains(expected), "{rule}: {error}");
        }
    }

    #[test]
    fn a_column_action_fills_the_column_it_names() {
        let rules = parse_display_rules(
            "x -> column :GitHub \u{2713}\nx -> column :github \u{2717}\nx -> column :ci ok",
        )
        .expect("rules");
        let rewrite = rules.rewrite_of_every_rule();
        // One column, named in either capitals; the last rule to write it wins.
        assert_eq!(rewrite.column("github").map(|c| c.text.as_str()), Some("\u{2717}"));
        assert_eq!(rewrite.column("ci").map(|c| c.text.as_str()), Some("ok"));
        assert!(rewrite.column("build").is_none());
    }

    #[test]
    fn a_column_text_takes_colors_of_its_own() {
        let rules = parse_display_rules("x -> column :ci \"not ok\" color red background #000000")
            .expect("rules");
        let rewrite = rules.rewrite_of_every_rule();
        let cell = rewrite.column("ci").expect("filled");
        assert_eq!(cell.text, "not ok");
        assert_eq!(cell.color, Some(RED));
        assert_eq!(cell.background, Some((0, 0, 0)));
    }

    #[test]
    fn a_column_action_needs_a_name_and_text() {
        for (rule, expected) in [
            ("x -> column github ok", "is not a column name"),
            ("x -> column :git hub", ""),
            ("x -> column :github", "missing the text"),
            ("x -> column:msg :github ok", "`column` takes no target"),
        ] {
            let parsed = parse_display_rules(rule);
            if expected.is_empty() {
                parsed.expect("a name and text is all it takes");
            } else {
                let errors = parsed.expect_err(rule);
                assert!(errors.contains(expected), "{rule}: {errors}");
            }
        }
    }

    /// One view name, the way a view with a single name is passed in.
    fn one(view: &str) -> Vec<String> {
        vec![view.to_string()]
    }

    #[test]
    fn a_view_term_holds_a_rule_to_the_view_it_names() {
        let rules =
            parse_display_rules("view:GitHub, s:\"Run failed\" -> column :github x").expect("rules");
        let rule = &rules.rules[0];
        assert!(rule.applies_in(&one("folder:GitHub")));
        // A folder is the same folder wherever it hangs in the tree.
        assert!(rule.applies_in(&one("folder:Work/GitHub")));
        assert!(!rule.applies_in(&one("folder:GitHubby")));
        assert!(!rule.applies_in(&one("folder:Archive")));
        // A bare name is a folder, so the account and the tag of that
        // name are other views.
        assert!(!rule.applies_in(&one("account:GitHub")));
        assert!(!rule.applies_in(&one("tag:GitHub")));
        assert!(!rule.applies_in(&one("recent")));
        assert!(!rule.applies_in(&one("")));
        // The view term is not asked of the message; the rest of the query is.
        assert!(!mentions_view(&rule.pred));
    }

    #[test]
    fn each_kind_of_view_is_named_by_its_own_word() {
        let rules = parse_display_rules(
            "view:account:Fastmail -> color red\n\
             view:tag:meta -> color blue\n\
             view:folder:Work/GitHub -> color green\n\
             view:recent -> color cyan\n\
             view:query:* -> color pink",
        )
        .expect("rules");
        let holds = |rule: usize, view: &str| rules.rules[rule].applies_in(&one(view));
        assert!(holds(0, "account:Fastmail"));
        assert!(!holds(0, "folder:Fastmail"));
        assert!(holds(1, "tag:meta"));
        assert!(!holds(1, "folder:meta"));
        // A folder written out with its kind still matches down the tree.
        assert!(holds(2, "folder:Work/GitHub"));
        assert!(holds(2, "folder:Personal/Work/GitHub"));
        assert!(!holds(2, "account:Work/GitHub"));
        assert!(holds(3, "recent"));
        // The one overlap the shorthand leaves: a folder named `recent`
        // answers to the bare word too, and is told apart by its kind.
        assert!(holds(3, "folder:recent"));
        assert!(!parse_display_rules("view:folder:recent -> color red")
            .expect("rules")
            .rules[0]
            .applies_in(&one("recent")));
        assert!(holds(4, "query:is:unread from:Ann"));
        assert!(!holds(4, "folder:Inbox"));
    }

    #[test]
    fn a_rule_holds_over_any_name_the_view_answers_to() {
        let rules = parse_display_rules("view:GitHub -> color red").expect("rules");
        // A search that narrows the GitHub folder is that folder as well
        // as the query it reads.
        let search = vec!["query:folder:GitHub failed".to_string(), "folder:GitHub".to_string()];
        assert!(rules.rules[0].applies_in(&search));
        assert_eq!(rules.applying_in(&search), vec![0]);
        // The query name alone is not the folder.
        assert!(!rules.rules[0].applies_in(&one("query:folder:GitHub failed")));
    }

    #[test]
    fn a_view_glob_and_several_view_terms_widen_the_rule() {
        let rules = parse_display_rules(
            "view:Work/* -> color red\nview:Inbox view:tag:CI -> color blue\ns:x -> color green",
        )
        .expect("rules");
        assert!(rules.rules[0].applies_in(&one("folder:Work/Clients")));
        assert!(!rules.rules[0].applies_in(&one("folder:Personal")));
        assert!(rules.rules[1].applies_in(&one("folder:Inbox")));
        assert!(rules.rules[1].applies_in(&one("tag:CI")));
        assert!(!rules.rules[1].applies_in(&one("folder:Archive")));
        // No view term at all: every view.
        assert!(rules.rules[2].applies_in(&one("recent")));
        assert!(rules.rules[2].applies_in(&one("folder:Archive")));
    }

    #[test]
    fn a_view_only_rule_matches_every_message_the_view_holds() {
        let rules = parse_display_rules("view:Inbox -> color red").expect("rules");
        assert!(rules.rules[0].applies_in(&one("folder:Inbox")));
        // Nothing is left to ask of the message, and an empty `and` is
        // what the engine reads as "yes".
        assert_eq!(rules.rules[0].pred, Pred::And(Vec::new()));
    }

    #[test]
    fn a_view_term_cannot_be_answered_per_message() {
        for rule in [
            "view:Inbox or s:x -> color red",
            "-view:Inbox -> color red",
            "s:x and (view:Inbox and s:y) -> color red",
        ] {
            let errors = parse_display_rules(rule).expect_err(rule);
            assert!(errors.contains("cannot be written under"), "{rule}: {errors}");
        }
        let errors = parse_display_rules("view:/inbox/ -> color red").expect_err("regexp view");
        assert!(errors.contains("takes a name or a glob"), "{errors}");
    }

    #[test]
    fn unknown_targets_are_rejected() {
        let errors = parse_display_rules("x -> color:subject red").expect_err("bad target");
        assert!(errors.contains("unknown target `subject`"), "{errors}");
        assert!(errors.contains("`color:msg`"), "{errors}");
    }

    #[test]
    fn match_colors_the_matching_spans_only() {
        let rewrite = rewrite_of(&parsed(r"x -> match /\d+/ color green"));
        assert_eq!(
            spans_in(&rewrite, Part::Msg, "order 12 of 345", 0),
            vec![(6, 8, GREEN), (12, 15, GREEN)],
        );
        assert_eq!(
            spans_in(&rewrite, Part::From, "no digits", 0),
            Vec::<(usize, usize, Rgb)>::new(),
        );
    }

    #[test]
    fn match_targets_offset_and_overlaps() {
        let rewrite = rewrite_of(&parsed(
            "x -> match:msg /invoice/ color green, match /invoice \\d+/ color red\n",
        ));
        // The msg-targeted green rule skips From; the untargeted red one
        // still applies there.
        assert_eq!(spans_in(&rewrite, Part::From, "invoice 7", 0), vec![(0, 9, RED)]);
        // Earlier rule wins the overlap; offset shifts for a drawn prefix.
        assert_eq!(
            spans_in(&rewrite, Part::Msg, "Invoice 7", 3),
            vec![(3, 10, GREEN)],
        );
    }

    #[test]
    fn match_regex_conventions_mirror_the_rule_language() {
        // `\/` is a literal slash; case-insensitive by default.
        let rewrite = rewrite_of(&parsed(r"x -> match /a\/b/ color blue"));
        assert_eq!(spans_in(&rewrite, Part::Msg, "see A/B here", 0), vec![(4, 7, BLUE)]);

        // `\,` survives the action splitter as a literal comma.
        let rewrite = rewrite_of(&parsed(r"x -> match /a\,b/ color blue, color red"));
        assert_eq!(spans_in(&rewrite, Part::Msg, "a,b", 0), vec![(0, 3, BLUE)]);
        assert_eq!(rewrite.msg.color, Some(RED));

        let errors = parse_display_rules("x -> match /unterminated red").expect_err("regex");
        assert!(errors.contains("unterminated regex"), "{errors}");
        let errors = parse_display_rules("x -> match /re/").expect_err("missing modifier");
        assert!(errors.contains("missing a modifier"), "{errors}");
        let errors = parse_display_rules("x -> match /re/ color red extra").expect_err("unknown");
        assert!(errors.contains("unknown modifier `extra`"), "{errors}");
    }

    #[test]
    fn match_modifiers_restyle_and_rewrite_the_span() {
        // Every modifier is named.
        let rewrite = rewrite_of(&parsed(
            r#"x -> match /\d+[a-z]*/ color green bg black uppercase prefix "<" suffix ">""#,
        ));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "order 12ab of 3", 0);
        assert_eq!(drawn, "order <12AB> of <3>");
        assert_eq!(
            spans,
            vec![
                MatchSpan {
                    start: 6,
                    end: 12,
                    color: Some(GREEN),
                    background: Some((0x00, 0x00, 0x00)),
                },
                MatchSpan {
                    start: 16,
                    end: 19,
                    color: Some(GREEN),
                    background: Some((0x00, 0x00, 0x00)),
                },
            ],
        );

        // A span may carry no color of its own, and lowercase is the other
        // case; the offset still shifts a drawn prefix.
        let rewrite = rewrite_of(&parsed("x -> match /INV/ lowercase bg blue"));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "INV 7", 2);
        assert_eq!(drawn, "inv 7");
        assert_eq!(
            spans,
            vec![MatchSpan { start: 2, end: 5, color: None, background: Some(BLUE) }],
        );
    }

    #[test]
    fn match_prefix_and_suffix_keep_the_text_as_written() {
        // No separating space, unlike the part-wide prefix action, and a
        // quoted one may carry its own.
        let rewrite = rewrite_of(&parsed(r#"x -> match /due/ prefix "! " suffix ! color red"#));
        let (drawn, _) = rewrite.apply_matches(Part::Msg, "rent due today", 0);
        assert_eq!(drawn, "rent ! due! today");
    }

    #[test]
    fn a_match_reads_what_the_matches_before_it_produced() {
        // The first action strips the reply marker; the second one anchors
        // at the start, which only the stripped text gives it.
        let rewrite = rewrite_of(&parsed(
            r#"x -> match /Re: / replace "", match:msg /^(Re: )?\[[^ ]+/ color blue"#,
        ));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "Re: [org/repo] Run ok", 0);
        assert_eq!(drawn, "[org/repo] Run ok");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end, spans[0].color), (0, 10, Some(BLUE)));
    }

    #[test]
    fn a_match_inside_a_colored_span_rewrites_it_and_keeps_the_color() {
        // The bracket is colored first, then the owner inside it is
        // dropped: the span shrinks with the text and stays blue, and the
        // action after it colors what falls outside.
        let rewrite = rewrite_of(&parsed(
            "x -> match /\\[[^ ]+/ color blue, match /org\\// replace \"\", match /run ok/ color green uppercase",
        ));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "[org/repo] Run ok", 0);
        assert_eq!(drawn, "[repo] RUN OK");
        assert_eq!(
            spans
                .iter()
                .map(|span| (span.start, span.end, span.color))
                .collect::<Vec<_>>(),
            vec![(0, 6, Some(BLUE)), (7, 13, Some(GREEN))],
        );
    }

    #[test]
    fn a_match_crossing_a_colored_span_is_dropped() {
        // The second action reaches past the first one's span, and no one
        // color can be drawn over it, so the earlier rule keeps the text.
        let rewrite = rewrite_of(&parsed(
            r#"x -> match /invoice/ color green, match /invoice \d+/ color red replace "paid""#,
        ));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "invoice 7", 0);
        assert_eq!(drawn, "invoice 7");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end, spans[0].color), (0, 7, Some(GREEN)));
    }

    #[test]
    fn a_span_a_replacement_empties_is_not_drawn() {
        let rewrite = rewrite_of(&parsed(r#"x -> match /\[draft\] / replace "" color red"#));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "[draft] rent due", 0);
        assert_eq!(drawn, "rent due");
        assert_eq!(spans, Vec::new());
    }

    #[test]
    fn replace_expands_the_capture_groups_of_its_own_match() {
        // `$1` and `${name}` are the regexp's groups; the rest of the
        // replacement is literal, and the text around the match is left be.
        let rewrite = rewrite_of(&parsed(
            r#"x -> match /(\d+)\.(\d+)\.\d+/ replace "v$1.$2" color cyan"#,
        ));
        let (drawn, spans) = rewrite.apply_matches(Part::Msg, "build 4.12.9 ok", 0);
        assert_eq!(drawn, "build v4.12 ok");
        assert_eq!(spans.len(), 1);
        assert_eq!((spans[0].start, spans[0].end), (6, 11));

        // Named groups, and `${…}` where a bare `$1` would run into the
        // text after it.
        let rewrite =
            rewrite_of(&parsed(r#"x -> match /(?<who>\w+)@\S+/ replace "${who}42" color red"#));
        let (drawn, _) = rewrite.apply_matches(Part::From, "ana@corp.example", 0);
        assert_eq!(drawn, "ana42");

        // A replacement applies before the case and inside the prefix and
        // suffix, and every match is expanded from its own captures.
        let rewrite = rewrite_of(&parsed(
            r#"x -> match /pr-(\d+)/ replace "pull $1" uppercase prefix "[" suffix "]""#,
        ));
        let (drawn, _) = rewrite.apply_matches(Part::Msg, "pr-7 and pr-89", 0);
        assert_eq!(drawn, "[PULL 7] and [PULL 89]");
    }

    #[test]
    fn a_replacement_naming_no_group_stands_for_nothing() {
        // The regex crate's own convention: an unknown group expands empty
        // rather than failing the rule.
        let rewrite = rewrite_of(&parsed(r#"x -> match /due/ replace "<$9>" color red"#));
        let (drawn, _) = rewrite.apply_matches(Part::Msg, "rent due", 0);
        assert_eq!(drawn, "rent <>");
    }

    #[test]
    fn match_modifier_errors_name_what_was_expected() {
        let errors = parse_display_rules("x -> match /re/ bg").expect_err("no color");
        assert!(errors.contains("`bg` in `match` is missing a value"), "{errors}");
        let errors = parse_display_rules("x -> match /re/ prefix").expect_err("no text");
        assert!(errors.contains("`prefix` in `match` is missing a value"), "{errors}");
        let errors = parse_display_rules("x -> match /re/ replace").expect_err("no text");
        assert!(errors.contains("`replace` in `match` is missing a value"), "{errors}");
        let errors = parse_display_rules("x -> match /re/ bg nope").expect_err("bad color");
        assert!(errors.contains("unknown color `nope`"), "{errors}");
        let errors = parse_display_rules("x -> match /re/ titlecase").expect_err("unknown");
        assert!(errors.contains("unknown modifier `titlecase`"), "{errors}");
        assert!(errors.contains("`uppercase` or `lowercase`"), "{errors}");
    }

    #[test]
    fn align_finds_the_gap_between_the_two_regexps() {
        let rules = parsed("x -> align /HELLO/ /WORLD/");
        let rewrite = rewrite_of(&rules);
        // The offset is where the text after the gap starts, so the drawing
        // side can open the gap right in front of it.
        let (alignment, at) = rewrite.alignment(Part::Msg, "say HELLO   WORLD").expect("gap");
        assert_eq!(at, "say HELLO   ".len());
        assert_eq!(alignment.edge(), AlignEdge::Column);
        // Case-insensitive, like the rest of the language, and the gap may
        // be empty.
        assert_eq!(rewrite.alignment(Part::Msg, "helloworld").map(|(_, at)| at), Some(5));
        assert!(rewrite.alignment(Part::Msg, "WORLD HELLO").is_none());
        assert!(rewrite.alignment(Part::Msg, "hello there").is_none());
    }

    #[test]
    fn ralign_carries_the_right_edge_and_targets_work() {
        let rewrite = rewrite_of(&parsed(r"x -> ralign:msg /\[/ /\]/"));
        let (alignment, at) = rewrite.alignment(Part::Msg, "[ ]").expect("gap");
        assert_eq!((alignment.edge(), at), (AlignEdge::Right, 2));
        assert!(rewrite.alignment(Part::From, "[ ]").is_none());
    }

    #[test]
    fn one_part_stretches_once_and_each_action_keeps_its_own_column() {
        let rules = parsed(
            "a -> align /A/ /1/\n\
             b -> align /B/ /2/\n",
        );
        let ids: Vec<usize> = rules
            .rules
            .iter()
            .flat_map(|rule| &rule.actions)
            .filter_map(|action| match action {
                DisplayAction::Align(_, alignment) => Some(alignment.id()),
                _ => None,
            })
            .collect();
        assert_eq!(ids, vec![0, 1]);
        // Both match; the first one in rule order is the one that stretches.
        let rewrite = rewrite_of(&rules);
        let (alignment, _) = rewrite.alignment(Part::Msg, "A 1 B 2").expect("gap");
        assert_eq!(alignment.id(), 0);
    }

    #[test]
    fn align_regexes_are_wrapped_so_alternations_stay_on_their_own_side() {
        let rewrite = rewrite_of(&parsed("x -> align /a|b/ /c|d/"));
        assert_eq!(rewrite.alignment(Part::Msg, "b  d").map(|(_, at)| at), Some(3));
        // A capture group of the caller's own does not disturb the gap.
        let rewrite = rewrite_of(&parsed("x -> align /(a)(b)/ /(c)/"));
        assert_eq!(rewrite.alignment(Part::Msg, "ab c").map(|(_, at)| at), Some(3));
    }

    #[test]
    fn align_reports_what_is_wrong_with_its_regexps() {
        let errors = parse_display_rules("x -> align /a/").expect_err("one regexp");
        assert!(errors.contains("missing the second regexp"), "{errors}");
        let errors = parse_display_rules("x -> ralign a b").expect_err("no slashes");
        assert!(errors.contains("expected `ralign /before/ /after/`"), "{errors}");
        let errors = parse_display_rules("x -> align /a/ /b").expect_err("unterminated");
        assert!(errors.contains("unterminated regex in `align`"), "{errors}");
        let errors = parse_display_rules("x -> align /a/ /b/ c").expect_err("trailing");
        assert!(errors.contains("unexpected `c`"), "{errors}");
        let errors = parse_display_rules("x -> align /a/ /(/").expect_err("bad regex");
        assert!(errors.contains("invalid regex in `align`"), "{errors}");
    }

    #[test]
    fn show_picks_the_body_version_and_the_last_matching_rule_wins() {
        assert_eq!(rewrite_of(&parsed("x -> show html")).show, Some(BodyFormat::Html));
        assert_eq!(
            rewrite_of(&parsed("a -> show html\nb -> color red, show text\n")).show,
            Some(BodyFormat::Text),
        );
        assert_eq!(rewrite_of(&parsed("x -> color red")).show, None);
        let errors = parse_display_rules("x -> show pdf").expect_err("bad format");
        assert!(errors.contains("unknown format `pdf`"), "{errors}");
        let errors = parse_display_rules("x -> show:msg html").expect_err("targeted");
        assert!(errors.contains("expected `show text` or `show html`"), "{errors}");
    }

    #[test]
    fn code_asks_for_the_message_to_be_read_for_a_verification_code() {
        assert!(rewrite_of(&parsed("subject:code -> code")).code);
        assert!(rewrite_of(&parsed("x -> color red, code")).code);
        assert!(!rewrite_of(&parsed("x -> color red")).code);
        let errors = parse_display_rules(r"x -> code /\d+/").expect_err("valued");
        assert!(errors.contains("`code` takes nothing"), "{errors}");
        let errors = parse_display_rules("x -> code:").expect_err("colon form");
        assert!(errors.contains("unknown action `code:`"), "{errors}");
    }

    #[test]
    fn safe_marks_the_message_whose_images_load_without_the_button() {
        assert!(rewrite_of(&parsed("from:@github.com -> safe")).safe);
        assert!(rewrite_of(&parsed("x -> color red, safe")).safe);
        assert!(!rewrite_of(&parsed("x -> color red")).safe);
        let errors = parse_display_rules("x -> safe:msg").expect_err("targeted");
        assert!(errors.contains("action `safe:msg` is missing a value"), "{errors}");
        let errors = parse_display_rules("x -> safe images").expect_err("valued");
        assert!(errors.contains("`safe` takes nothing"), "{errors}");
    }

    #[test]
    fn rewrites_accumulate_in_rule_order_and_the_last_color_wins() {
        let rules = parsed(
            "a -> prefix A, color red\n\
             b -> suffix Z, color blue, background black\n",
        );
        let rewrite = rewrite_of(&rules);
        assert_eq!(rewrite.from.prefix, "A ");
        assert_eq!(rewrite.from.suffix, " Z");
        assert_eq!(rewrite.from.color, Some(BLUE));
        assert_eq!(rewrite.msg.background, Some((0x00, 0x00, 0x00)));
    }

    #[test]
    fn quoted_phrases_may_contain_a_literal_arrow() {
        let rules = parsed(r#"subject:"a -> b" -> prefix "→ ""#);
        assert_eq!(rules.rules[0].pred, query(r#"subject:"a -> b""#));
    }

    #[test]
    fn a_colon_form_action_name_is_rejected_with_a_hint() {
        let errors = parse_display_rules("x -> color: red").expect_err("colon form");
        assert!(errors.contains("unknown target ``"), "{errors}");

        let errors = parse_display_rules("x -> safe:").expect_err("colon form");
        assert!(errors.contains("unknown action `safe:`"), "{errors}");
    }

    #[test]
    fn the_badge_actions_are_rejected_and_named_as_the_rules_files() {
        for text in ["x -> dot", "x -> count", "x -> count folder", "x -> dot blue topleft"] {
            let errors = parse_display_rules(text).expect_err("a rules-file action");
            assert!(errors.contains("is a rules-file action"), "{text}: {errors}");
            assert!(errors.contains("the rows the window has loaded"), "{text}: {errors}");
        }
    }

    #[test]
    fn errors_carry_line_numbers_and_all_report_at_once() {
        let errors = parse_display_rules(
            "good -> color red\n\
             no arrow here\n\
             x -> color nope\n\
             y -> sparkle on\n\
             z ->\n\
             -> color red\n\
             from:((( -> color red\n\
             thread:from:foo -> color red\n",
        )
        .expect_err("invalid lines");
        assert!(errors.contains("line 2:"), "{errors}");
        assert!(errors.contains("line 3: unknown color `nope`"), "{errors}");
        assert!(errors.contains("line 4: unknown action `sparkle`"), "{errors}");
        assert!(errors.contains("line 5: expected an action"), "{errors}");
        assert!(errors.contains("line 6: empty query"), "{errors}");
        assert!(errors.contains("line 7: invalid query"), "{errors}");
        assert!(errors.contains("line 8: `thread:` is not supported"), "{errors}");
    }

    #[test]
    fn hex_colors_parse_and_bad_hex_is_rejected() {
        let rewrite = rewrite_of(&parsed("x -> color #1a2B3c"));
        assert_eq!(rewrite.from.color, Some((0x1a, 0x2b, 0x3c)));
        assert!(parse_display_rules("x -> color #12345").is_err());
        assert!(parse_display_rules("x -> color #12345g").is_err());
    }
}



#[cfg(test)]
mod action_clause_tests {
    use super::*;
    

    fn parsed(text: &str) -> DisplayRules {
        parse_display_rules(text).expect("rules parse")
    }

    fn actions_of(rules: &DisplayRules) -> Vec<String> {
        rules
            .rules
            .iter()
            .flat_map(|rule| rule.actions.iter())
            .filter_map(|action| match action {
                DisplayAction::Action(name) => Some(name.clone()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn a_rule_names_a_program_by_name_or_by_path() {
        let rules = parsed("from:github.com -> action github-ci\nfrom:x.se -> action /opt/bin/triage");
        assert_eq!(actions_of(&rules), vec!["github-ci", "/opt/bin/triage"]);
    }

    #[test]
    fn one_rule_may_restyle_and_name_a_program() {
        let rules = parsed("from:github.com -> color red, action github-ci");
        assert_eq!(actions_of(&rules), vec!["github-ci"]);
        let styled = rules.rules[0]
            .actions
            .iter()
            .any(|action| !matches!(action, DisplayAction::Action(_)));
        assert!(styled, "the color survives beside the action");
    }

    #[test]
    fn an_action_takes_no_target_and_needs_a_name() {
        let target = parse_display_rules("from:x -> action:from ci").expect_err("target refused");
        assert!(target.contains("takes no target"), "{target}");

        let empty = parse_display_rules("from:x -> action").expect_err("bare action refused");
        assert!(empty.contains("action"), "{empty}");
    }

    #[test]
    fn a_relative_path_is_refused_because_it_names_no_directory() {
        let error =
            parse_display_rules("from:x -> action ../bin/ci").expect_err("relative path refused");
        assert!(error.contains("absolute path"), "{error}");
    }

    #[test]
    fn the_unknown_action_error_offers_action_among_the_rest() {
        let error = parse_display_rules("from:x -> sparkle bright").expect_err("unknown refused");
        assert!(error.contains("action"), "{error}");
    }

    #[test]
    fn a_program_named_twice_is_asked_once() {
        // Two rules can match one message and name the same program; the
        // reader wants one set of buttons, not the same set twice.
        let rules = parsed("from:github.com -> action ci\nsubject:failed -> action ci");
        assert_eq!(actions_of(&rules).len(), 2, "both rules keep their clause");
        let deduped: Vec<&String> = {
            let mut kept: Vec<&String> = Vec::new();
            for name in rules
                .rules
                .iter()
                .flat_map(|rule| rule.actions.iter())
                .filter_map(|action| match action {
                    DisplayAction::Action(name) => Some(name),
                    _ => None,
                })
            {
                if !kept.contains(&name) {
                    kept.push(name);
                }
            }
            kept
        };
        assert_eq!(deduped.len(), 1, "actions_for hands back one name");
    }

    #[test]
    fn the_row_carries_the_programs_its_rules_named() {
        // The window reads them off the row, so it knows what a message
        // gets before it opens it.
        let rules = parsed("from:github.com -> color red, action ci\nsubject:failed -> action ci");
        let rewrite = rules.rewrite_of_every_rule();
        assert_eq!(rewrite.actions(), ["ci"], "a program named twice is asked once");

        let quiet = parsed("from:github.com -> color red");
        assert!(quiet.rewrite_of_every_rule().actions().is_empty());
    }

    #[test]
    fn the_programs_come_back_in_the_order_the_file_names_them() {
        let rules = parsed("from:x -> action first\nfrom:x -> action second");
        assert_eq!(rules.rewrite_of_every_rule().actions(), ["first", "second"]);
    }
}
