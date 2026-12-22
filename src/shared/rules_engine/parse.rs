//! Parser for the one-line rule/query language.
//!
//! Hand-rolled recursive descent; no dynamic anything. Grammar in
//! dev/rule-language.md. `parse_rule` parses `expr -> actions`;
//! `parse_query` parses a bare expression (search box / query folders).

use std::collections::BTreeSet;
use std::fmt;

use regex::Regex;

use super::{
    Action, CmpOp, FileModifiers, FlagPred, FolderSort, ListPattern, Lists, Pred, Rule,
    RuleSet, SortKey, SubjectList, TagOp, Template, TplPart, rule_hash,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseError {
    /// 1-based character column in the rule line.
    pub col: usize,
    pub msg: String,
}

impl fmt::Display for ParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "col {}: {}", self.col, self.msg)
    }
}

impl std::error::Error for ParseError {}

/// Promoted fields usable in templates and shorthand expansion.
const PROMOTED_FIELDS: &[&str] = &["from", "to", "cc", "subject", "body"];

fn expand_shorthand(field: &str) -> &str {
    match field {
        "f" => "from",
        "t" => "to",
        "c" => "cc",
        "s" => "subject",
        "b" => "body",
        other => other,
    }
}

/// The field a term names. Header names are case-insensitive and the store
/// keeps them lowercased, so `Message-ID:` and `message-id:` are one field.
fn field_name(atom: &str) -> String {
    expand_shorthand(&atom.to_lowercase()).to_string()
}

pub fn parse_rule(line: &str) -> Result<Rule, ParseError> {
    let mut p = Parser::new(line);
    let pred = p.parse_expr()?;
    p.skip_ws();
    if !p.eat_arrow() {
        return Err(p.err(super::messages::EXPECTED_ACTIONS_RULE_NEEDS_ACTIONS_BARE));
    }
    let (actions, priority) = p.parse_actions()?;
    p.skip_ws();
    if !p.at_end() {
        return Err(p.err(super::messages::UNEXPECTED_TRAILING_INPUT));
    }
    validate_templates(&pred, &actions).map_err(|msg| ParseError { col: 1, msg })?;
    if actions.iter().any(|action| matches!(action, Action::Thread(_)))
        && let Some(term) = super::thread_key_blocker(&pred)
    {
        return Err(ParseError { col: 1, msg: super::messages::thread_key_cannot_read(term) });
    }
    let text = line.trim().to_string();
    Ok(Rule { id: rule_hash(&text), text, pred, actions, priority })
}

/// Parses what the reader typed into search. `mcp:<passphrase>` expands
/// to the search the passphrase stands for, through the lookup installed
/// with [`install_passphrase_lookup`].
pub fn parse_query(line: &str) -> Result<Pred, ParseError> {
    let mut p = Parser::new(line);
    p.passphrases = true;
    parse_whole_query(p)
}

/// [`parse_query`] that refuses `mcp:`: for a search a passphrase stands
/// for, which must not reach through another one, and for a search an
/// agent sends, which must not learn which passphrases exist.
pub fn parse_query_without_passphrases(line: &str) -> Result<Pred, ParseError> {
    parse_whole_query(Parser::new(line))
}

/// What a passphrase stands for, or `None` for one that stands for nothing.
pub type PassphraseLookup = fn(&str) -> Option<String>;

static PASSPHRASES: std::sync::OnceLock<PassphraseLookup> = std::sync::OnceLock::new();

/// Installs what `mcp:` reads. The program keeps the passphrases; the
/// language only knows the term. Without a lookup, `mcp:` matches nothing.
pub fn install_passphrase_lookup(lookup: PassphraseLookup) {
    let _ = PASSPHRASES.set(lookup);
}

fn parse_whole_query(mut p: Parser) -> Result<Pred, ParseError> {
    let pred = p.parse_expr()?;
    p.skip_ws();
    if p.eat_arrow() {
        return Err(p.err(super::messages::NOT_ALLOWED_QUERY));
    }
    if !p.at_end() {
        return Err(p.err(super::messages::UNEXPECTED_TRAILING_INPUT));
    }
    Ok(pred)
}

/// Parses a whole rules file: one rule or named-list definition per line,
/// `#` comments, blank lines, trailing `\` continuation. Duplicate rules
/// (same content hash) dedupe; duplicate list names are an error, as are
/// `addresslist:`/`subjectlist:` references to undefined lists (definitions
/// may appear anywhere in the file).
/// All line errors are aggregated — a file with any error yields none.
/// [`parse_rules_lenient`] keeps the lines that parse instead.
pub fn parse_rules_str(input: &str) -> Result<RuleSet, String> {
    parse_rules_str_checked(input, &KnownFolders::unchecked())
}

/// The mailboxes the accounts have, for checking the `move` targets of a
/// rules file against something. `file` invents its folders, so the only
/// target that can be wrong belongs to `move`, which hands the message to
/// the server.
#[derive(Debug, Clone, Default)]
pub struct KnownFolders {
    /// `None` knows nothing and checks nothing: a parse with no store
    /// behind it, or an account whose folders have not been listed yet.
    paths: Option<BTreeSet<String>>,
}

/// What [`KnownFolders`] makes of one target.
pub enum FolderCheck<'a> {
    /// A folder some account has, or nothing to check it against.
    Known,
    /// No account has it. `similar` is the folder differing only in case,
    /// which is the way a target is usually wrong.
    Missing { similar: Option<&'a str> },
}

impl KnownFolders {
    /// Knows no folders, so every target passes.
    pub fn unchecked() -> KnownFolders {
        KnownFolders { paths: None }
    }

    /// The union of every account's mailboxes. An empty set is taken for
    /// nothing-known, so a first run that has not synced yet keeps its
    /// rules file.
    pub fn from_paths<I: IntoIterator<Item = String>>(paths: I) -> KnownFolders {
        let paths: BTreeSet<String> = paths.into_iter().collect();
        if paths.is_empty() {
            return KnownFolders::unchecked();
        }
        KnownFolders { paths: Some(paths) }
    }

    pub fn check(&self, path: &str) -> FolderCheck<'_> {
        let Some(paths) = &self.paths else { return FolderCheck::Known };
        if paths.contains(path) {
            return FolderCheck::Known;
        }
        // IMAP mailbox names are case-sensitive apart from INBOX, so
        // `Github` against a `GitHub` is a miss worth naming.
        let similar = paths
            .iter()
            .find(|known| known.eq_ignore_ascii_case(path))
            .map(|known| known.as_str());
        FolderCheck::Missing { similar }
    }
}

/// [`parse_rules_str`] with the accounts' mailboxes to hand: a `move` whose
/// target no account has is a file error, reported on its line like any
/// other, so the editor underlines it instead of the rule quietly moving
/// nothing.
pub fn parse_rules_str_checked(
    input: &str,
    known: &KnownFolders,
) -> Result<RuleSet, String> {
    let (set, errors) = parse_rules_lenient(input, known);
    if errors.is_empty() { Ok(set) } else { Err(errors) }
}

/// Every rule of the file that stands on its own, and the report on the
/// lines that do not (empty when there are none). A line that does not
/// parse, a rule naming a list nobody defined or a `move` to a folder no
/// account has costs that rule alone; the rest of the file still applies.
pub fn parse_rules_lenient(input: &str, known: &KnownFolders) -> (RuleSet, String) {
    let mut rules: Vec<(usize, Rule)> = Vec::new();
    let mut lists = Lists::default();
    let mut seen = BTreeSet::new();
    let mut errors = Vec::new();

    let (lines, dangling) = super::lines::logical_lines(input, true);
    for super::lines::LogicalLine { number: start_line, text: line } in lines {
        if let Some(def) = parse_list_def(&line) {
            match def {
                // An address list is a file of its own now; the rules file
                // only names it.
                Ok(ListDef { kind: ListKind::Address, name, .. }) => errors.push(format!(
                    "line {start_line}: address lists are files now; put `{name}`'s entries in \
                     {ADDRESS_LIST_DIR_HINT}/{name} and delete this line"
                )),
                Ok(ListDef { kind: ListKind::Subject, name, patterns }) => {
                    let duplicate = lists
                        .subject
                        .insert(name.clone(), SubjectList { name: name.clone(), patterns })
                        .is_some();
                    if duplicate {
                        errors.push(super::messages::line_duplicate_subjectlist(start_line, &name));
                    }
                }
                Err(err) => errors.push(format!("line {start_line}, {err}")),
            }
            continue;
        }
        match parse_rule(&line) {
            Ok(rule) => {
                if seen.insert(rule.id) {
                    rules.push((start_line, rule));
                }
            }
            Err(err) => errors.push(format!("line {start_line}, {err}")),
        }
    }
    if let Some(start_line) = dangling {
        errors.push(super::messages::line_dangling_continuation(start_line));
    }
    let mut kept = Vec::with_capacity(rules.len());
    for (line, rule) in rules {
        let before = errors.len();
        for missing in super::unknown_subject_list_refs(&rule.pred, &lists) {
            errors.push(super::messages::line_references_undefined_list(line, &missing));
        }
        for target in super::literal_move_targets(&rule) {
            match known.check(&target) {
                FolderCheck::Known => {}
                FolderCheck::Missing { similar: Some(known) } => errors.push(super::messages::line_move_names_no_folder_any(line, &target, known)),
                FolderCheck::Missing { similar: None } => errors.push(super::messages::line_move_names_no_folder_any_2(line, &target)),
            }
        }
        if errors.len() == before {
            kept.push(rule);
        }
    }
    (RuleSet { rules: kept, lists }, errors.join("\n"))
}

/// Where a rules file is told its address lists went. The real path comes
/// from the program's address-list directory; the parser has no
/// business reading the environment, so the message names the default.
const ADDRESS_LIST_DIR_HINT: &str = concat!("$XDG_CONFIG_HOME/", env!("CARGO_PKG_NAME"), "/addresslists");

/// Splits `addresslist NAME = a, b` definitions out of rules text: the
/// definitions found, and the text with those lines (continuations
/// included) removed. Only the migration calls this; the language has no
/// such definition any more.
pub fn split_address_list_defs(input: &str) -> (Vec<(String, Vec<ListPattern>)>, String) {
    let mut defs = Vec::new();
    let mut kept = String::new();
    let mut pending = String::new();
    let mut pending_raw = String::new();
    for raw in input.lines() {
        if let Some(stripped) = raw.strip_suffix('\\') {
            pending.push_str(stripped);
            pending.push(' ');
            pending_raw.push_str(raw);
            pending_raw.push('\n');
            continue;
        }
        pending.push_str(raw);
        let line = std::mem::take(&mut pending);
        let raw_lines = std::mem::take(&mut pending_raw) + raw + "\n";
        match parse_list_def(&line) {
            Some(Ok(ListDef { kind: ListKind::Address, name, patterns })) => {
                defs.push((name, patterns));
            }
            _ => kept.push_str(&raw_lines),
        }
    }
    // A dangling continuation is a file error the parser reports; keep the
    // text as it stands so the reader sees the same line it wrote.
    kept.push_str(&pending_raw);
    kept.push_str(&pending);
    (defs, kept)
}

#[derive(Clone, Copy)]
enum ListKind {
    Address,
    Subject,
}

struct ListDef {
    kind: ListKind,
    name: String,
    patterns: Vec<ListPattern>,
}

/// Recognizes a named-list definition line: `subjectlist NAME = entry,
/// entry, ...`, and the retired `addresslist` spelling of it, which the
/// file reports and the migration reads. Entries are bare partials (globs
/// when they contain `*`/`?`), quoted literal partials, or `/regex/`.
/// Returns `None` for anything else, `addresslist:NAME` terms included:
/// those have no space before the `:`.
fn parse_list_def(line: &str) -> Option<Result<ListDef, ParseError>> {
    let mut p = Parser::new(line);
    p.skip_ws();
    let kind = match p.parse_atom() {
        Ok(kw) if kw == "addresslist" => ListKind::Address,
        Ok(kw) if kw == "subjectlist" => ListKind::Subject,
        _ => return None,
    };
    if p.peek() == Some(':') {
        return None;
    }
    Some(parse_list_def_rest(&mut p, kind))
}

fn parse_list_def_rest(p: &mut Parser, kind: ListKind) -> Result<ListDef, ParseError> {
    p.skip_ws();
    let name = p.parse_atom().map_err(|_| p.err(super::messages::EXPECTED_LIST_NAME))?;
    p.skip_ws();
    if p.peek() != Some('=') {
        return Err(p.err(super::messages::EXPECTED_AFTER_LIST_NAME));
    }
    p.pos += 1;
    let mut patterns = Vec::new();
    loop {
        p.skip_ws();
        let pattern = match p.peek() {
            None => return Err(p.err(super::messages::EXPECTED_LIST_ENTRY)),
            Some('"') => ListPattern::Partial(p.parse_quoted()?),
            Some('/') => {
                let re = p.parse_regex()?;
                Regex::new(&format!("(?i){re}"))
                    .map_err(|e| p.err(super::messages::invalid_regex(&e)))?;
                ListPattern::Regex(re)
            }
            _ => {
                let raw = p.parse_until_comma()?;
                if raw.contains('*') || raw.contains('?') {
                    ListPattern::Glob(raw)
                } else {
                    ListPattern::Partial(raw)
                }
            }
        };
        patterns.push(pattern);
        p.skip_ws();
        if p.peek() == Some(',') {
            p.pos += 1;
            continue;
        }
        break;
    }
    if !p.at_end() {
        return Err(p.err(super::messages::UNEXPECTED_TRAILING_INPUT));
    }
    Ok(ListDef { kind, name, patterns })
}

/// Ensures every `${ref}` resolves to a regex capture or promoted field.
fn validate_templates(pred: &Pred, actions: &[Action]) -> Result<(), String> {
    let mut names: BTreeSet<String> = PROMOTED_FIELDS.iter().map(|s| s.to_string()).collect();
    collect_captures(pred, &mut names);
    for action in actions {
        let template = match action {
            Action::File(t, _) | Action::Move(t) | Action::Thread(t) => Some(t),
            Action::Notify(Some(t)) => Some(t),
            _ => None,
        };
        if let Some(t) = template {
            for r in t.references() {
                if !names.contains(r) {
                    return Err(super::messages::template_references_but_no_regex_capture(r));
                }
            }
        }
    }
    Ok(())
}

fn collect_captures(pred: &Pred, out: &mut BTreeSet<String>) {
    match pred {
        Pred::And(ps) | Pred::Or(ps) => ps.iter().for_each(|p| collect_captures(p, out)),
        Pred::Not(p) => collect_captures(p, out),
        Pred::FieldRegex { regex, .. } => {
            for (i, name) in regex.capture_names().enumerate() {
                if i > 0 {
                    out.insert(i.to_string());
                }
                if let Some(name) = name {
                    out.insert(name.to_string());
                }
            }
        }
        _ => {}
    }
}

struct Parser {
    chars: Vec<char>,
    pos: usize,
    /// Whether `mcp:<passphrase>` expands here. Only the search box's
    /// own line does.
    passphrases: bool,
}

impl Parser {
    fn new(s: &str) -> Self {
        Parser { chars: s.chars().collect(), pos: 0, passphrases: false }
    }

    fn peek(&self) -> Option<char> {
        self.chars.get(self.pos).copied()
    }

    fn peek_at(&self, offset: usize) -> Option<char> {
        self.chars.get(self.pos + offset).copied()
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek();
        if c.is_some() {
            self.pos += 1;
        }
        c
    }

    fn err(&self, msg: impl Into<String>) -> ParseError {
        ParseError { col: self.pos + 1, msg: msg.into() }
    }

    fn skip_ws(&mut self) {
        loop {
            match self.peek() {
                Some(c) if c.is_whitespace() => {
                    self.pos += 1;
                }
                // Comment: rest of line.
                Some('#') => self.pos = self.chars.len(),
                _ => break,
            }
        }
    }

    fn at_end(&mut self) -> bool {
        self.skip_ws();
        self.pos >= self.chars.len()
    }

    fn at_arrow(&self) -> bool {
        self.peek() == Some('-') && self.peek_at(1) == Some('>')
    }

    fn eat_arrow(&mut self) -> bool {
        if self.at_arrow() {
            self.pos += 2;
            true
        } else {
            false
        }
    }

    // ---- expressions ----

    fn parse_expr(&mut self) -> Result<Pred, ParseError> {
        let first = self.parse_and()?;
        let mut arms = vec![first];
        loop {
            self.skip_ws();
            if self.peek_keyword("or") {
                self.eat_keyword("or");
                arms.push(self.parse_and()?);
            } else {
                break;
            }
        }
        Ok(if arms.len() == 1 { arms.pop().unwrap() } else { Pred::Or(arms) })
    }

    fn parse_and(&mut self) -> Result<Pred, ParseError> {
        let mut parts = vec![self.parse_unary()?];
        loop {
            self.skip_ws();
            if self.pos >= self.chars.len()
                || self.at_arrow()
                || self.peek() == Some(')')
                || self.peek_keyword("or")
            {
                break;
            }
            // `and` may be written out, left implicit, or written as a
            // comma: `in:GitHub, s:"Run failed"` reads the way a list of
            // conditions is written elsewhere.
            let joiner = if self.peek_keyword("and") {
                self.eat_keyword("and");
                Some("and")
            } else if self.peek() == Some(',') {
                self.pos += 1;
                Some(",")
            } else {
                None
            };
            if let Some(joiner) = joiner {
                self.skip_ws();
                if self.pos >= self.chars.len()
                    || self.at_arrow()
                    || self.peek() == Some(')')
                    || self.peek() == Some(',')
                    || self.peek_keyword("and")
                    || self.peek_keyword("or")
                {
                    return Err(self.err(super::messages::expected_condition_after(joiner)));
                }
            }
            parts.push(self.parse_unary()?);
        }
        Ok(if parts.len() == 1 { parts.pop().unwrap() } else { Pred::And(parts) })
    }

    fn parse_unary(&mut self) -> Result<Pred, ParseError> {
        self.skip_ws();
        if self.peek() == Some('-') && !self.at_arrow() {
            self.pos += 1;
            return Ok(Pred::Not(Box::new(self.parse_unary()?)));
        }
        if self.peek_keyword("not") {
            self.eat_keyword("not");
            return Ok(Pred::Not(Box::new(self.parse_unary()?)));
        }
        if self.peek() == Some('(') {
            self.pos += 1;
            let inner = self.parse_expr()?;
            self.skip_ws();
            if self.peek() != Some(')') {
                return Err(self.err("expected `)`"));
            }
            self.pos += 1;
            return Ok(inner);
        }
        self.parse_term()
    }

    fn parse_term(&mut self) -> Result<Pred, ParseError> {
        if self.peek() == Some('"') {
            return Ok(Pred::Phrase(self.parse_quoted()?));
        }
        let atom = self.parse_atom()?;
        match self.peek() {
            Some(':') => {
                self.pos += 1;
                self.parse_colon_term(&atom)
            }
            Some('=') => {
                self.pos += 1;
                let value = self.parse_value()?;
                let field = field_name(&atom);
                Ok(Pred::FieldExact { field, value })
            }
            // `field~/re/`: the regex sigil before `field:/re/` replaced it.
            // Rules files and saved searches written then still read.
            Some('~') => {
                self.pos += 1;
                self.parse_field_regex(field_name(&atom))
            }
            Some('>') | Some('<') => {
                let op = self.parse_cmp_op();
                match atom.as_str() {
                    "size" => {
                        let bytes = self.parse_size()?;
                        Ok(Pred::Size(op, bytes))
                    }
                    "age" => {
                        let seconds = self.parse_age()?;
                        Ok(Pred::Age(op, seconds))
                    }
                    "date" => {
                        let epoch = self.parse_date()?;
                        Ok(Pred::Date(op, epoch))
                    }
                    other => Err(self.err(super::messages::comparison_only_valid_size_age_date(other))),
                }
            }
            _ => Ok(Pred::Word(atom)),
        }
    }

    fn parse_colon_term(&mut self, field: &str) -> Result<Pred, ParseError> {
        match field {
            "is" => {
                let value = self.parse_value()?;
                let flag = match value.as_str() {
                    "read" => FlagPred::Read,
                    "unread" => FlagPred::Unread,
                    "flagged" => FlagPred::Flagged,
                    "answered" => FlagPred::Answered,
                    "draft" => FlagPred::Draft,
                    other => return Err(self.err(super::messages::unknown_flag(other))),
                };
                Ok(Pred::Is(flag))
            }
            "has" => {
                let value = self.parse_value()?;
                if value == "attachment" {
                    Ok(Pred::HasAttachment)
                } else {
                    Err(self.err(super::messages::unknown_only_attachment(&value)))
                }
            }
            "flag" => {
                let value = self.parse_value()?;
                match super::super::flags::by_name(&value) {
                    Some(color) => Ok(Pred::FlagColor(color)),
                    None => Err(self.err(super::messages::unknown_flag_flag(&value))),
                }
            }
            "in" | "folder" => Ok(Pred::InFolder(self.parse_value()?)),
            "tag" => Ok(Pred::HasTag(self.parse_value()?)),
            "account" => Ok(Pred::Account(self.parse_value()?)),
            "thread" => self.parse_thread_scope(),
            "thread_id" => {
                let value = self.parse_value()?;
                let id = value.parse::<i64>().map_err(|_| {
                    self.err(super::messages::thread_id_takes_number_not(&value))
                })?;
                Ok(Pred::ThreadId(id))
            }
            "id" => {
                let value = self.parse_value()?;
                let id = value
                    .parse::<i64>()
                    .map_err(|_| self.err(super::messages::id_takes_number_not(&value)))?;
                Ok(Pred::Id(id))
            }
            "addresslist" => Ok(Pred::AddressList(self.parse_value()?)),
            "subjectlist" => Ok(Pred::SubjectList(self.parse_value()?)),
            "mcp" => self.parse_passphrase(),
            // Any other `date:` value stays a search of the Date header.
            "date" if self.peek_keyword("today") => {
                self.pos += "today".len();
                Ok(Pred::Today)
            }
            _ => self.parse_field_value(field_name(field)),
        }
    }

    /// A field's value after its `:`: `"phrase"`, `/regex/`, or a word
    /// or glob.
    fn parse_field_value(&mut self, field: String) -> Result<Pred, ParseError> {
        match self.peek() {
            Some('"') => {
                let value = self.parse_quoted()?;
                Ok(Pred::FieldPhrase { field, value })
            }
            Some('/') => self.parse_field_regex(field),
            _ => {
                let pattern = self.parse_value()?;
                Ok(Pred::FieldGlob { field, pattern })
            }
        }
    }

    fn parse_field_regex(&mut self, field: String) -> Result<Pred, ParseError> {
        let pattern = self.parse_regex()?;
        let regex = Regex::new(&format!("(?i){pattern}"))
            .map_err(|e| self.err(super::messages::invalid_regex(&e)))?;
        Ok(Pred::FieldRegex { field, pattern, regex })
    }

    /// After `mcp:` — the mail a passphrase of the MCP server shows. A
    /// passphrase nobody set matches nothing, as it does for the agent; one
    /// that stands for an empty search matches everything.
    fn parse_passphrase(&mut self) -> Result<Pred, ParseError> {
        let at = self.pos;
        let phrase = self.parse_value()?;
        if !self.passphrases {
            return Err(ParseError { col: at + 1, msg: super::messages::PASSPHRASE_ONLY_IN_SEARCH.into() });
        }
        let Some(query) = PASSPHRASES.get().and_then(|lookup| lookup(&phrase)) else {
            return Ok(Pred::Or(Vec::new()));
        };
        // A passphrase that stands for no search shows everything.
        if query.trim().is_empty() {
            return Ok(Pred::And(Vec::new()));
        }
        parse_query_without_passphrases(&query).map_err(|error| ParseError {
            col: at + 1,
            msg: super::messages::passphrase_query_does_not_parse(&error),
        })
    }

    /// After `thread:` — a nested term (`thread:tag:x`, `thread:is:read`,
    /// `thread:size>5M`) scopes over the whole thread; a plain value with no
    /// further sigil (`thread:foo`) falls through to a `Thread:` header
    /// search like any unknown field name.
    fn parse_thread_scope(&mut self) -> Result<Pred, ParseError> {
        if matches!(self.peek(), Some('"' | '/')) {
            return self.parse_field_value("thread".into());
        }
        let save = self.pos;
        let _atom = self.parse_atom()?;
        let nested = matches!(self.peek(), Some(':' | '~' | '=' | '<' | '>'));
        self.pos = save;
        if !nested {
            return self.parse_field_value("thread".into());
        }
        let inner = self.parse_term()?;
        if matches!(inner, Pred::ThreadScope(_)) {
            return Err(self.err(super::messages::THREAD_CANNOT_NEST_INSIDE_THREAD));
        }
        Ok(Pred::ThreadScope(Box::new(inner)))
    }

    // ---- lexical pieces ----

    /// A field name or bare word: chars up to whitespace, a paren, a quote,
    /// or a sigil (`:`, `=`, `~`, `<`, `>`).
    fn parse_atom(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || "(),\":=~<>".contains(c) {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.err(super::messages::EXPECTED_WORD_OR_FIELD_NAME));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    /// A term value: quoted string, or bare chars up to whitespace or `)`.
    fn parse_value(&mut self) -> Result<String, ParseError> {
        if self.peek() == Some('"') {
            return self.parse_quoted();
        }
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c.is_whitespace() || c == ')' || c == '(' || c == ',' {
                break;
            }
            self.pos += 1;
        }
        if self.pos == start {
            return Err(self.err(super::messages::EXPECTED_VALUE));
        }
        Ok(self.chars[start..self.pos].iter().collect())
    }

    fn parse_quoted(&mut self) -> Result<String, ParseError> {
        debug_assert_eq!(self.peek(), Some('"'));
        self.pos += 1;
        let mut out = String::new();
        loop {
            match self.bump() {
                Some('"') => return Ok(out),
                Some('\\') => match self.bump() {
                    Some(c @ ('"' | '\\')) => out.push(c),
                    Some(c) => {
                        out.push('\\');
                        out.push(c);
                    }
                    None => return Err(self.err(super::messages::UNTERMINATED_STRING)),
                },
                Some(c) => out.push(c),
                None => return Err(self.err(super::messages::UNTERMINATED_STRING)),
            }
        }
    }

    fn parse_regex(&mut self) -> Result<String, ParseError> {
        if self.peek() != Some('/') {
            return Err(self.err(super::messages::EXPECTED_REGEX_AFTER));
        }
        self.pos += 1;
        match super::scan::regex_body(self.chars[self.pos..].iter().copied()) {
            Some((pattern, taken)) => {
                self.pos += taken;
                Ok(pattern)
            }
            None => {
                self.pos = self.chars.len();
                Err(self.err(super::messages::UNTERMINATED_REGEX))
            }
        }
    }

    fn parse_cmp_op(&mut self) -> CmpOp {
        let lt = self.bump() == Some('<');
        let eq = self.peek() == Some('=');
        if eq {
            self.pos += 1;
        }
        match (lt, eq) {
            (true, true) => CmpOp::Le,
            (true, false) => CmpOp::Lt,
            (false, true) => CmpOp::Ge,
            (false, false) => CmpOp::Gt,
        }
    }

    fn parse_size(&mut self) -> Result<u64, ParseError> {
        let value = self.parse_value()?;
        let (digits, mult) = match value.chars().last() {
            Some('k') | Some('K') => (&value[..value.len() - 1], 1024u64),
            Some('m') | Some('M') => (&value[..value.len() - 1], 1024 * 1024),
            _ => (value.as_str(), 1),
        };
        digits
            .parse::<u64>()
            .map(|n| n * mult)
            .map_err(|_| self.err(super::messages::invalid_size_expected_e_g_k(&value)))
    }

    fn parse_age(&mut self) -> Result<i64, ParseError> {
        let value = self.parse_value()?;
        let (digits, mult) = match value.chars().last() {
            Some('m') => (&value[..value.len() - 1], 60i64),
            Some('h') => (&value[..value.len() - 1], 3600),
            Some('d') => (&value[..value.len() - 1], 86_400),
            Some('w') => (&value[..value.len() - 1], 7 * 86_400),
            _ => {
                return Err(self.err(super::messages::invalid_age_expected_e_g_m(&value)));
            }
        };
        digits
            .parse::<i64>()
            .map(|n| n * mult)
            .map_err(|_| self.err(super::messages::invalid_age(&value)))
    }

    fn parse_date(&mut self) -> Result<i64, ParseError> {
        let value = self.parse_value()?;
        let date = chrono::NaiveDate::parse_from_str(&value, "%Y-%m-%d")
            .map_err(|_| self.err(super::messages::invalid_date_expected_yyyy_mm_dd(&value)))?;
        Ok(date.and_hms_opt(0, 0, 0).expect("midnight is valid").and_utc().timestamp())
    }

    fn peek_keyword(&mut self, kw: &str) -> bool {
        let end = self.pos + kw.len();
        if end > self.chars.len() {
            return false;
        }
        let slice: String = self.chars[self.pos..end].iter().collect();
        if slice != kw {
            return false;
        }
        match self.chars.get(end) {
            None => true,
            Some(c) => c.is_whitespace() || *c == '(' || *c == ')',
        }
    }

    fn eat_keyword(&mut self, kw: &str) {
        self.pos += kw.len();
    }

    /// The optional number after `flag`: `flag 4` picks that numbered flag
    /// and a bare `flag` the plain one. Actions are comma-separated, so a
    /// word sitting here can only be this argument — one naming no flag is
    /// an error rather than a silently mis-read next action.
    fn parse_flag_color_arg(&mut self) -> Result<u8, ParseError> {
        let mut ahead = self.pos;
        while matches!(self.chars.get(ahead), Some(' ') | Some('\t')) {
            ahead += 1;
        }
        match self.chars.get(ahead) {
            Some(c) if !c.is_whitespace() && !"(),\":=~<>#".contains(*c) => {
                self.pos = ahead;
                let value = self.parse_atom()?;
                super::super::flags::by_name(&value)
                    .ok_or_else(|| self.err(super::messages::unknown_flag_2(&value)))
            }
            _ => Ok(0),
        }
    }

    // ---- actions ----

    /// The actions after `->`, and the rule's `priority` (0 when unnamed).
    /// `priority` is written among the actions but is not one.
    fn parse_actions(&mut self) -> Result<(Vec<Action>, i32), ParseError> {
        let mut actions = Vec::new();
        let mut priority = None;
        loop {
            self.skip_ws();
            let start = self.pos;
            let name = self.parse_atom()?;
            let action = match name.as_str() {
                "priority" => {
                    self.skip_ws();
                    let raw = self.parse_atom()?;
                    let Ok(n) = raw.parse::<i32>() else {
                        return Err(self.err(super::messages::priority_takes_whole_number_not(raw)));
                    };
                    if priority.replace(n).is_some() {
                        self.pos = start;
                        return Err(self.err(super::messages::PRIORITY_GIVEN_TWICE));
                    }
                    self.skip_ws();
                    if self.peek() == Some(',') {
                        self.pos += 1;
                        continue;
                    }
                    break;
                }
                "file" => {
                    let (template, order) = self.parse_file_arg()?;
                    Action::File(template, order)
                }
                "move" => Action::Move(self.parse_template_arg()?),
                "thread" => Action::Thread(self.parse_template_arg()?),
                "tag" => Action::Tag(self.parse_tag_ops()?),
                "mark" => {
                    self.skip_ws();
                    match self.parse_atom()?.as_str() {
                        "read" => Action::Mark(true),
                        "unread" => Action::Mark(false),
                        other => {
                            return Err(self.err(super::messages::expected_mark_read_unread_got(other)));
                        }
                    }
                }
                "flag" => Action::Flag(Some(self.parse_flag_color_arg()?)),
                "unflag" => Action::Flag(None),
                "drop" => Action::Drop,
                "archive" => Action::Archive,
                "delete" => Action::Delete,
                // Badge actions; both take the same optional style
                // modifiers (`dot blue topleft`, `count large`), and
                // `count` additionally takes the surfaces it marks
                // (`count folder`).
                "dot" => {
                    let words = self.parse_mark_words()?;
                    Action::Dot(
                        super::marks::MarkStyle::from_modifiers(words.iter().map(String::as_str))
                            .map_err(|message| self.err(message))?,
                    )
                }
                "count" => {
                    let words = self.parse_mark_words()?;
                    Action::Count(
                        super::marks::CountStyle::from_modifiers(words.iter().map(String::as_str))
                            .map_err(|message| self.err(message))?,
                    )
                }
                "forward" => {
                    self.skip_ws();
                    Action::Forward(self.parse_value()?)
                }
                "notify" => {
                    self.skip_ws();
                    if self.peek() == Some('"') {
                        let raw = self.parse_quoted()?;
                        Action::Notify(Some(parse_template(&raw).map_err(|m| self.err(m))?))
                    } else {
                        Action::Notify(None)
                    }
                }
                "sound" => {
                    self.skip_ws();
                    Action::Sound(self.parse_value()?)
                }
                "script" => {
                    self.skip_ws();
                    if self.peek() == Some('"') {
                        Action::Script(self.parse_quoted()?)
                    } else {
                        Action::Script(self.parse_until_comma()?)
                    }
                }
                other => {
                    return Err(self.err(super::messages::unknown_action(other)));
                }
            };
            actions.push(action);
            self.skip_ws();
            if self.peek() == Some(',') {
                self.pos += 1;
                continue;
            }
            break;
        }
        if actions.is_empty() {
            return Err(self.err(super::messages::PRIORITY_NEEDS_AN_ACTION));
        }
        Ok((actions, priority.unwrap_or(0)))
    }

    /// A badge action's modifiers: bare words up to the next action or the
    /// end of the rule. `#` here is a color when it reads as `#rrggbb` and
    /// a comment otherwise, so neither has to be quoted.
    fn parse_mark_words(&mut self) -> Result<Vec<String>, ParseError> {
        let mut words = Vec::new();
        loop {
            // Whitespace only: `skip_ws` would swallow a `#rrggbb` color as
            // a comment before it could be read.
            while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                self.pos += 1;
            }
            match self.peek() {
                None | Some(',') => break,
                Some('"') => words.push(self.parse_quoted()?),
                Some('#') => match self.hex_color_len() {
                    // Not a color, so it opens a comment: the action ends
                    // here and `skip_ws` drops the rest of the line.
                    None => break,
                    Some(len) => {
                        words.push(self.chars[self.pos..self.pos + len].iter().collect());
                        self.pos += len;
                    }
                },
                _ => {
                    let mut word = self.parse_atom()?;
                    // `folder:INBOX`, `folder:"Work/CI runs"` — the path
                    // rides along on the word that named the surface, so
                    // the badge reader sees one modifier.
                    if self.peek() == Some(':') {
                        self.pos += 1;
                        word.push(':');
                        match self.peek() {
                            Some('"') => word.push_str(&self.parse_quoted()?),
                            // Nothing after the colon: the word travels as
                            // it was written, and the action that wanted a
                            // value says what is missing.
                            None | Some(',') => {}
                            Some(c) if c.is_whitespace() => {}
                            _ => word.push_str(&self.parse_value()?),
                        }
                    }
                    words.push(word);
                }
            }
        }
        Ok(words)
    }

    /// Length of the `#rrggbb` color starting at the cursor, if that is
    /// what it is: six hex digits, then the end of a word.
    fn hex_color_len(&self) -> Option<usize> {
        const LEN: usize = 7;
        if self.peek() != Some('#') {
            return None;
        }
        let digits = self.chars.get(self.pos + 1..self.pos + LEN)?;
        if !digits.iter().all(char::is_ascii_hexdigit) {
            return None;
        }
        match self.chars.get(self.pos + LEN) {
            None => Some(LEN),
            Some(c) if c.is_whitespace() || *c == ',' => Some(LEN),
            Some(_) => None,
        }
    }

    /// A path/template argument: quoted, or bare up to a top-level comma
    /// (bare paths may contain spaces, per the doc).
    /// `file <path> [sort <key>] [limit <n>] [color <color>] [background
    /// <color>]`. A quoted path ends at its closing quote and the modifiers
    /// follow it; an unquoted one runs to the comma, so the modifiers are
    /// taken off its tail: `file Reports sort count` files into `Reports`,
    /// and a folder of that name is written in quotes.
    fn parse_file_arg(&mut self) -> Result<(Template, FileModifiers), ParseError> {
        self.skip_ws();
        let (raw, quoted) = if self.peek() == Some('"') {
            (self.parse_quoted()?, true)
        } else {
            (self.parse_file_path()?, false)
        };
        let (raw, modifiers) = if quoted {
            (raw, self.parse_file_modifiers()?)
        } else {
            self.split_file_modifiers(&raw)?
        };
        Ok((parse_template(&raw).map_err(|m| self.err(m))?, modifiers))
    }

    /// An unquoted `file` path with its modifiers still on its tail: up to
    /// the comma or a comment, like any argument, except that a `#` reading
    /// as `#rrggbb` is a color one of those modifiers takes and stays in.
    fn parse_file_path(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            if c == '\\' {
                self.pos += 1;
                if self.peek().is_some() {
                    self.pos += 1;
                }
                continue;
            }
            if c == ',' {
                break;
            }
            if c == '#' {
                match self.hex_color_len() {
                    None => break,
                    Some(len) => {
                        self.pos += len;
                        continue;
                    }
                }
            }
            self.pos += 1;
        }
        let raw: String = self.chars[start..self.pos].iter().collect();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return Err(self.err(super::messages::EXPECTED_ARGUMENT));
        }
        Ok(trimmed)
    }

    /// The modifiers standing on their own after a quoted path.
    fn parse_file_modifiers(&mut self) -> Result<FileModifiers, ParseError> {
        let mut words = Vec::new();
        loop {
            while matches!(self.peek(), Some(c) if c.is_whitespace()) {
                self.pos += 1;
            }
            match self.peek() {
                None | Some(',') => break,
                // A color, or a comment ending the action.
                Some('#') => match self.hex_color_len() {
                    None => break,
                    Some(len) => {
                        words.push(self.chars[self.pos..self.pos + len].iter().collect());
                        self.pos += len;
                    }
                },
                _ => words.push(self.parse_atom()?),
            }
        }
        if words.is_empty() {
            return Ok(FileModifiers::default());
        }
        let (modifiers, left) = read_file_modifiers(&words).map_err(|m| self.err(m))?;
        if !left.is_empty() {
            return Err(self.err(format!(
                "expected `sort <key>`, `limit <n>`, `color <color>` or `background <color>` \
                 after the path, got `{}`",
                left.join(" ")
            )));
        }
        Ok(modifiers)
    }

    /// The modifiers hiding at the end of an unquoted path: as many
    /// trailing `<keyword> <value>` pairs as leave a path behind.
    fn split_file_modifiers(&mut self, raw: &str) -> Result<(String, FileModifiers), ParseError> {
        let words: Vec<(usize, &str)> = raw
            .char_indices()
            .filter(|(at, c)| {
                !c.is_whitespace()
                    && (*at == 0 || raw[..*at].chars().next_back().is_some_and(char::is_whitespace))
            })
            .map(|(at, _)| (at, raw[at..].split_whitespace().next().unwrap_or_default()))
            .collect();
        let mut end = words.len();
        let mut modifiers = FileModifiers::default();
        // Two words are a modifier and its value; a third has to be left
        // over or the action names no folder.
        while end > 2 {
            let (keyword, value) = (words[end - 2].1, words[end - 1].1);
            if !FILE_MODIFIERS.contains(&keyword) {
                break;
            }
            read_file_modifier(&mut modifiers, keyword, value).map_err(|m| self.err(m))?;
            end -= 2;
        }
        let path = match words.get(end) {
            Some((at, _)) => raw[..*at].trim_end().to_string(),
            None => raw.to_string(),
        };
        Ok((path, modifiers))
    }

    fn parse_template_arg(&mut self) -> Result<Template, ParseError> {
        self.skip_ws();
        let raw = if self.peek() == Some('"') {
            self.parse_quoted()?
        } else {
            self.parse_until_comma()?
        };
        parse_template(&raw).map_err(|m| self.err(m))
    }

    fn parse_until_comma(&mut self) -> Result<String, ParseError> {
        let start = self.pos;
        while let Some(c) = self.peek() {
            // A backslash escapes the next character, so `\,` and `\#` are
            // part of the argument rather than separators.
            if c == '\\' {
                self.pos += 1;
                if self.peek().is_some() {
                    self.pos += 1;
                }
                continue;
            }
            if c == ',' || c == '#' {
                break;
            }
            self.pos += 1;
        }
        let raw: String = self.chars[start..self.pos].iter().collect();
        let trimmed = raw.trim().to_string();
        if trimmed.is_empty() {
            return Err(self.err(super::messages::EXPECTED_ARGUMENT));
        }
        Ok(trimmed)
    }

    fn parse_tag_ops(&mut self) -> Result<Vec<TagOp>, ParseError> {
        let mut ops = Vec::new();
        loop {
            self.skip_ws();
            match self.peek() {
                Some(',') | None => break,
                _ => {}
            }
            let add = match self.peek() {
                Some('+') => {
                    self.pos += 1;
                    true
                }
                Some('-') => {
                    self.pos += 1;
                    false
                }
                _ => true,
            };
            let name = self.parse_atom()?;
            ops.push(TagOp { add, name });
        }
        if ops.is_empty() {
            return Err(self.err(super::messages::TAG_NEEDS_AT_LEAST_ONE_TAG));
        }
        Ok(ops)
    }
}

/// The words that open a `file` modifier; each takes the word after it.
const FILE_MODIFIERS: [&str; 4] = ["sort", "limit", "color", "background"];

/// `<keyword> <value>` pairs read off a list of words, with whatever the
/// reading did not account for handed back.
fn read_file_modifiers(words: &[String]) -> Result<(FileModifiers, Vec<String>), String> {
    let mut modifiers = FileModifiers::default();
    let mut left = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let keyword = words[i].as_str();
        match (FILE_MODIFIERS.contains(&keyword), words.get(i + 1)) {
            (true, Some(value)) => {
                read_file_modifier(&mut modifiers, keyword, value)?;
                i += 2;
            }
            (true, None) => return Err(super::messages::missing_value(keyword)),
            (false, _) => {
                left.push(words[i].clone());
                i += 1;
            }
        }
    }
    Ok((modifiers, left))
}

/// One `<keyword> <value>` pair of a `file` action. Each may be given
/// once.
fn read_file_modifier(
    modifiers: &mut FileModifiers,
    keyword: &str,
    value: &str,
) -> Result<(), String> {
    match keyword {
        "sort" => {
            let Some((key, reverse)) = SortKey::parse(value) else {
                return Err(format!(
                    "unknown sort key `{value}` — one of name, date, count, \
                     each reversible with a leading `-`"
                ));
            };
            if modifiers.sort.is_some() {
                return Err(super::messages::FILE_TAKES_ONE_SORT.to_string());
            }
            modifiers.sort = Some(FolderSort { key, reverse });
        }
        "limit" => {
            let Some(n) = parse_limit(value) else {
                return Err(super::messages::LIMIT_TAKES_COUNT.to_string());
            };
            if modifiers.limit.is_some() {
                return Err(super::messages::FILE_TAKES_ONE_LIMIT.to_string());
            }
            modifiers.limit = Some(n);
        }
        "color" => {
            if modifiers.color.is_some() {
                return Err(super::messages::FILE_TAKES_ONE_COLOR.to_string());
            }
            modifiers.color = Some(super::super::color::parse_color(value)?);
        }
        "background" => {
            if modifiers.background.is_some() {
                return Err(super::messages::FILE_TAKES_ONE_BACKGROUND.to_string());
            }
            modifiers.background = Some(super::super::color::parse_color(value)?);
        }
        other => return Err(super::messages::unknown_file_modifier(other)),
    }
    Ok(())
}

/// `limit 0` keeps no folder at all, which is a rule that files nowhere —
/// so a limit is a count of at least one.
fn parse_limit(word: &str) -> Option<u32> {
    match word.parse::<u32>() {
        Ok(n) if n > 0 => Some(n),
        _ => None,
    }
}

fn parse_template(raw: &str) -> Result<Template, String> {
    let mut parts = Vec::new();
    let mut lit = String::new();
    let chars: Vec<char> = raw.chars().collect();
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '$' && chars.get(i + 1) == Some(&'{') {
            let close = chars[i + 2..]
                .iter()
                .position(|c| *c == '}')
                .ok_or_else(|| super::messages::unclosed(raw))?;
            let name: String = chars[i + 2..i + 2 + close].iter().collect();
            if name.is_empty() {
                return Err(super::messages::empty_template_in(raw));
            }
            if !lit.is_empty() {
                parts.push(TplPart::Lit(std::mem::take(&mut lit)));
            }
            parts.push(TplPart::Ref(name));
            i += close + 3;
        } else if chars[i] == '\\' && chars.get(i + 1).is_some() {
            // Template escapes: `\/` yields a plain separator (writing `\/`
            // out of regex habit does what it looks like), `\\` a literal
            // backslash, `\,`/`\#` survive the argument-level separators,
            // `\$` a literal dollar. Unknown escapes keep the backslash,
            // like quoted strings do.
            match chars[i + 1] {
                '/' | '\\' | ',' | '#' | '$' => lit.push(chars[i + 1]),
                other => {
                    lit.push('\\');
                    lit.push(other);
                }
            }
            i += 2;
        } else {
            lit.push(chars[i]);
            i += 1;
        }
    }
    if !lit.is_empty() {
        parts.push(TplPart::Lit(lit));
    }
    if parts.is_empty() {
        return Err(super::messages::EMPTY_TEMPLATE.to_string());
    }
    Ok(Template { parts })
}
