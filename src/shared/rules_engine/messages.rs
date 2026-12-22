//! What the parser says when a rules file cannot be read. Kept with the
//! parser so the language travels as one piece.

pub fn line_duplicate_subjectlist(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
    format!("line {p0}: duplicate subjectlist `{p1}`")
}

pub fn line_dangling_continuation(p0: impl std::fmt::Display) -> String {
    format!("line {p0}: dangling `\\` continuation")
}

pub fn line_references_undefined_list(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
    format!("line {p0}: `{p1}` references an undefined list")
}

pub fn line_move_names_no_folder_any(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
    format!("line {p0}: `move {p1}` names no folder any account has; `{p2}` differs only in case")
}

pub fn line_move_names_no_folder_any_2(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
    format!("line {p0}: `move {p1}` names no folder any account has")
}

pub fn invalid_regex(p0: impl std::fmt::Display) -> String {
    format!("invalid regex: {p0}")
}

pub fn template_references_but_no_regex_capture(p0: impl std::fmt::Display) -> String {
    format!("template references `${{{p0}}}` but no regex capture or field defines it")
}

pub fn expected_condition_after(p0: impl std::fmt::Display) -> String {
    format!("expected a condition after `{p0}`")
}

pub fn comparison_only_valid_size_age_date(p0: impl std::fmt::Display) -> String {
    format!("comparison is only valid for size/age/date, not `{p0}`")
}

pub fn unknown_flag(p0: impl std::fmt::Display) -> String {
    format!("unknown flag `is:{p0}`")
}

pub fn unknown_only_attachment(p0: impl std::fmt::Display) -> String {
    format!("unknown `has:{p0}` (only has:attachment)")
}

pub fn unknown_flag_flag(p0: impl std::fmt::Display) -> String {
    format!("unknown flag `flag:{p0}`")
}

pub fn thread_id_takes_number_not(p0: impl std::fmt::Display) -> String {
    format!("`thread_id:` takes a number, not `{p0}`")
}

pub fn id_takes_number_not(p0: impl std::fmt::Display) -> String {
    format!("`id:` takes a number, not `{p0}`")
}

pub fn invalid_size_expected_e_g_k(p0: impl std::fmt::Display) -> String {
    format!("invalid size `{p0}` (expected e.g. 500k, 5M)")
}

pub fn invalid_age_expected_e_g_m(p0: impl std::fmt::Display) -> String {
    format!("invalid age `{p0}` (expected e.g. 30m, 12h, 7d, 2w)")
}

pub fn invalid_age(p0: impl std::fmt::Display) -> String {
    format!("invalid age `{p0}`")
}

pub fn invalid_date_expected_yyyy_mm_dd(p0: impl std::fmt::Display) -> String {
    format!("invalid date `{p0}` (expected YYYY-MM-DD)")
}

pub fn unknown_flag_2(p0: impl std::fmt::Display) -> String {
    format!("unknown flag `{p0}`")
}

pub fn expected_mark_read_unread_got(p0: impl std::fmt::Display) -> String {
    format!("expected `mark read|unread`, got `{p0}`")
}

pub fn priority_takes_whole_number_not(p0: impl std::fmt::Display) -> String {
    format!("`priority` takes a whole number, not `{p0}`")
}

pub const PRIORITY_GIVEN_TWICE: &str = "`priority` is given twice; keep one";

pub const PRIORITY_NEEDS_AN_ACTION: &str = "`priority` needs an action beside it, such as `move Trash, priority 10`";

pub fn unknown_action(p0: impl std::fmt::Display) -> String {
    format!("unknown action `{p0}`")
}

pub fn missing_value(p0: impl std::fmt::Display) -> String {
    format!("`{p0}` is missing its value")
}

pub const LIMIT_TAKES_COUNT: &str = "`limit` takes a count of one or more";

pub fn unknown_file_modifier(p0: impl std::fmt::Display) -> String {
    format!("unknown `file` modifier `{p0}`")
}

pub fn unclosed(p0: impl std::fmt::Display) -> String {
    format!("unclosed `${{` in `{p0}`")
}

pub const EXPECTED_ACTIONS_RULE_NEEDS_ACTIONS_BARE: &str = "expected `->` and actions (a bare expression is a query)";

pub const UNEXPECTED_TRAILING_INPUT: &str = "unexpected trailing input";

pub const NOT_ALLOWED_QUERY: &str = "`->` is not allowed in a query";

pub const EXPECTED_LIST_NAME: &str = "expected a list name";

pub const EXPECTED_AFTER_LIST_NAME: &str = "expected `=` after the list name";

pub const EXPECTED_LIST_ENTRY: &str = "expected a list entry";

pub const THREAD_CANNOT_NEST_INSIDE_THREAD: &str = "`thread:` cannot nest inside `thread:`";

pub const EXPECTED_WORD_OR_FIELD_NAME: &str = "expected a word or field name";

pub const EXPECTED_VALUE: &str = "expected a value";

pub const UNTERMINATED_STRING: &str = "unterminated string";

pub const EXPECTED_REGEX_AFTER: &str = "expected `/regex/` after `~`";

pub const UNTERMINATED_REGEX: &str = "unterminated regex";

pub const EXPECTED_ARGUMENT: &str = "expected an argument";

pub const TAG_NEEDS_AT_LEAST_ONE_TAG: &str = "`tag` needs a tag";

pub const FILE_TAKES_ONE_SORT: &str = "`file` takes one `sort`";

pub const FILE_TAKES_ONE_LIMIT: &str = "`file` takes one `limit`";

pub const FILE_TAKES_ONE_COLOR: &str = "`file` takes one `color`";

pub const FILE_TAKES_ONE_BACKGROUND: &str = "`file` takes one `background`";

pub fn empty_template_in(raw: impl std::fmt::Display) -> String {
    format!("empty `${{}}` in `{raw}`")
}

pub const EMPTY_TEMPLATE: &str = "empty template";

pub const PASSPHRASE_ONLY_IN_SEARCH: &str =
    "`mcp:` names a passphrase, which only the search box expands";

pub fn passphrase_query_does_not_parse(p0: impl std::fmt::Display) -> String {
    format!("the search behind this passphrase does not parse: {p0}")
}

pub fn thread_key_cannot_read(term: impl std::fmt::Display) -> String {
    format!("a rule with `thread` can't use `{term}`; match on the sender, subject, body or headers instead")
}
