//! What the message pane is showing, and the queries that fill it.

use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SidebarFocus {
    Folders,
    Tags,
}

/// Submitted queries, oldest first. `/` opens an empty input; Up/Ctrl-P and
/// Down/Ctrl-N walk this list, keeping any in-progress text as a draft.
#[derive(Debug, Default)]
pub(crate) struct QueryHistory {
    pub(crate) entries: Vec<String>,
    /// Index into `entries` while recalling; `None` means editing the draft.
    pub(crate) position: Option<usize>,
    /// Text stashed when recall first leaves the draft.
    pub(crate) draft: String,
}

impl QueryHistory {
    pub(crate) fn push(&mut self, query: &str) {
        self.reset();
        if query.trim().is_empty() {
            return;
        }
        self.entries.retain(|entry| entry != query);
        self.entries.push(query.to_string());
    }

    /// Leaves recall mode; the next Up starts again from the newest entry.
    pub(crate) fn reset(&mut self) {
        self.position = None;
        self.draft.clear();
    }

    /// The query to show after Up/Ctrl-P, or `None` at the oldest entry.
    pub(crate) fn previous(&mut self, current: &str) -> Option<String> {
        let position = match self.position {
            None if self.entries.is_empty() => return None,
            None => {
                self.draft = current.to_string();
                self.entries.len() - 1
            }
            Some(0) => return None,
            Some(position) => position - 1,
        };
        self.position = Some(position);
        Some(self.entries[position].clone())
    }

    /// The query to show after Down/Ctrl-N; walks forward back to the draft.
    pub(crate) fn next(&mut self) -> Option<String> {
        let position = self.position?;
        if position + 1 < self.entries.len() {
            self.position = Some(position + 1);
            Some(self.entries[position + 1].clone())
        } else {
            self.position = None;
            Some(std::mem::take(&mut self.draft))
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum HistoryStep {
    Previous,
    Next,
}

/// Up/Ctrl-P and Down/Ctrl-N while the search input is open. Resolved
/// before the input sees the press, which would otherwise treat these as
/// cursor motion.
pub(crate) fn history_step(press: &KeyPress) -> Option<HistoryStep> {
    if press.with_ctrl('p') || press.plain() && press.named() == Some(NamedKey::ArrowUp) {
        Some(HistoryStep::Previous)
    } else if press.with_ctrl('n')
        || press.plain() && press.named() == Some(NamedKey::ArrowDown)
    {
        Some(HistoryStep::Next)
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum MessageScope {
    Recent,
    Account { name: String },
    /// A folder view. `account` is the account whose server folder this is;
    /// a folder rules filed mail into names none, and lists what every
    /// account filed there.
    Folder { account: Option<String>, path: String },
    Tag(String),
    Query(String),
}

/// The views a query names, added to `names`: the folders, tags and
/// accounts it asks for. A negated term names nothing, and neither does
/// one inside a `thread:` scope, which asks about other messages.
pub(crate) fn named_views(pred: &crate::rules::rules_engine::Pred, names: &mut Vec<String>) {
    use crate::rules::rules_engine::Pred;
    match pred {
        Pred::And(parts) | Pred::Or(parts) => {
            for part in parts {
                named_views(part, names);
            }
        }
        Pred::InFolder(path) => names.push(format!("folder:{path}")),
        Pred::HasTag(tag) => names.push(format!("tag:{tag}")),
        Pred::Account(account) => names.push(format!("account:{account}")),
        _ => {}
    }
}

/// A folder path, an account name or a line of a message as a query
/// term's value: quoted whenever it holds something that would otherwise
/// end the term or read as a pattern.
pub(crate) fn query_term_value(value: &str) -> String {
    // Quoting is what keeps a value the parser would otherwise read as
    // punctuation (a parenthesis, a comma, a glob, a leading `/` that opens
    // a regex) inside its own term.
    if !value.is_empty()
        && !value.starts_with('/')
        && !value.chars().any(|c| {
            c.is_whitespace() || matches!(c, '"' | '(' | ')' | '\\' | ',' | '*' | '?')
        })
    {
        return value.to_string();
    }
    let escaped = value.replace('\\', r"\\").replace('"', r#"\""#);
    format!(r#""{escaped}""#)
}

/// The query a search key runs: the term on its own, or the term added to
/// what the list is already showing. `seed` is the text `/` would put in
/// the bar for the current view, which is empty for the views that have
/// no query to add to.
pub(crate) fn joined_search_query(mode: SearchMode, seed: &str, term: &str) -> String {
    let seed = seed.trim();
    match mode {
        SearchMode::Narrow if !seed.is_empty() => format!("{seed} {term}"),
        SearchMode::Narrow | SearchMode::Replace => term.to_string(),
    }
}

/// The query one `s` key builds from the message under the cursor, or
/// `None` when the message carries nothing to search for: an empty
/// subject, or an account the store no longer knows.
pub(crate) fn message_search_query(action: SearchAction, row: &ListedRow) -> Option<String> {
    match action {
        SearchAction::Subject => {
            let subject = row.subject.trim();
            (!subject.is_empty()).then(|| format!("subject:{}", query_term_value(subject)))
        }
        // The conversation the store put the message in, so a reply that
        // renamed the subject answers this too, and another message
        // repeating the subject does not.
        SearchAction::Thread => Some(format!("thread_id:{}", row.thread_id)),
        SearchAction::From => {
            let sender = row.from_addr.trim();
            (!sender.is_empty()).then(|| format!("from:{}", query_term_value(sender)))
        }
        SearchAction::Contact => {
            let sender = row.from_addr.trim();
            (!sender.is_empty()).then(|| {
                let value = query_term_value(sender);
                format!("(from:{value} or to:{value})")
            })
        }
        // The calendar day the list draws the message under, which is the
        // reader's day rather than UTC's.
        SearchAction::Date => {
            let day = chrono::DateTime::from_timestamp(row.date, 0)?
                .with_timezone(&chrono::Local)
                .date_naive();
            let next = day.succ_opt()?;
            Some(format!(
                "date>={} date<{}",
                day.format("%Y-%m-%d"),
                next.format("%Y-%m-%d")
            ))
        }
    }
}

/// Marks a `g` entry as a tag. Folder tree keys are `account:`/`folder:`, so
/// this keeps a tag named like one of them from opening a folder.
pub(crate) const GOTO_TAG_PREFIX: &str = "tag:";

pub(crate) fn goto_tag_key(tag: &str) -> String {
    format!("{GOTO_TAG_PREFIX}{tag}")
}

pub(crate) fn sidebar_focus_for_scope(current: SidebarFocus, scope: &MessageScope) -> SidebarFocus {
    match scope {
        MessageScope::Account { .. } | MessageScope::Folder { .. } => SidebarFocus::Folders,
        MessageScope::Tag(_) => SidebarFocus::Tags,
        MessageScope::Recent | MessageScope::Query(_) => current,
    }
}

/// What the message list calls the unscoped view — every message there
/// is, newest first, which no folder or query name fits.
pub(crate) const RECENT_TITLE: &str = lb::RECENT_TITLE;

impl MessageScope {
    /// `accounts` is how many accounts are configured. With one, a folder
    /// is named by its path alone; with more, the account goes in front so
    /// two accounts' INBOX read as two views.
    pub(crate) fn title(&self, accounts: usize) -> String {
        match self {
            Self::Recent => RECENT_TITLE.to_string(),
            Self::Account { name } => name.clone(),
            Self::Folder { account: Some(account), path } if accounts > 1 => format!("{account}/{path}"),
            Self::Folder { path, .. } => format!("/{path}"),
            Self::Tag(tag) => format!("#{tag}"),
            Self::Query(query) if query.trim().is_empty() => RECENT_TITLE.to_string(),
            Self::Query(query) => query.clone(),
        }
    }

    /// The names a display rule's `view:` term is matched against. Each
    /// kind of view names itself, so a folder and an account of the same
    /// name are two views and a rule can say which one it meant.
    ///
    /// A search has more than one name. `/` in a folder seeds the query
    /// with that folder, and the reader who narrows a folder that way is
    /// still looking at the folder, so a query names every folder, tag
    /// and account it asks for as well as itself. A term under `not` is
    /// left out: the query is about everything but that.
    pub(crate) fn view_names(&self) -> Vec<String> {
        match self {
            Self::Recent => vec!["recent".to_string()],
            Self::Account { name } => vec![format!("account:{name}")],
            Self::Folder { path, .. } => vec![format!("folder:{path}")],
            Self::Tag(tag) => vec![format!("tag:{tag}")],
            Self::Query(query) => {
                let query = query.trim();
                let mut names = vec![format!("query:{query}")];
                if let Ok(pred) = crate::rules::rules_engine::parse::parse_query(query) {
                    named_views(&pred, &mut names);
                }
                names
            }
        }
    }

    /// Whether the list shows the folder `path`, whole or narrowed by a
    /// search. Asked on every frame, so a query is parsed only where its
    /// text names the folder.
    pub(crate) fn shows_folder(&self, folder: &str) -> bool {
        match self {
            Self::Folder { path, .. } => path == folder,
            Self::Query(query) if query.contains(folder) => {
                self.view_names().iter().any(|name| name.strip_prefix("folder:") == Some(folder))
            }
            _ => false,
        }
    }

    /// Whether the title keeps its case. A query is written into the bar
    /// the way it was entered, and a folder path is the server's name for
    /// the folder. A tag keeps the name it was given behind a `#`. An
    /// account is named by the window and set in capitals.
    pub(crate) fn title_as_written(&self) -> bool {
        match self {
            Self::Query(query) => !query.trim().is_empty(),
            Self::Folder { .. } | Self::Tag(_) => true,
            _ => false,
        }
    }

    /// The text `/` starts from: a folder view seeds its own `folder:`
    /// term, a tag view its `tag:` term, and an active query stays put, so
    /// typing narrows within the current view; the rest start empty.
    ///
    /// A `folder:` term names the folder in every account that has one, so
    /// an account's folder seeds its account as well and the search opens
    /// on the mail the view was showing.
    pub(crate) fn prefill_query(&self) -> String {
        match self {
            Self::Folder { account, path } => {
                let scope = account
                    .as_deref()
                    .map(|name| format!("account:{} ", query_term_value(name)))
                    .unwrap_or_default();
                format!("{scope}folder:{} ", query_term_value(path))
            }
            Self::Tag(tag) => format!("tag:{} ", query_term_value(tag)),
            Self::Query(query) if query.is_empty() || query.ends_with(char::is_whitespace) => {
                query.clone()
            }
            Self::Query(query) => format!("{query} "),
            _ => String::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A listed row carrying what the `s` keys read.
    fn searchable_row(subject: &str, from_addr: &str, date: i64) -> ListedRow {
        ListedRow {
            folder: "Inbox".to_string(),
            has_attachment: false,
            note: None,
            id: 1,
            date,
            from_name: Some("Anna Berg".to_string()),
            from_addr: from_addr.to_string(),
            subject: subject.to_string(),
            unread: false,
            flagged: false,
            flag_color: 0,
            thread_id: 74,
            parent_id: 0,
        }
    }

    /// Noon on a given local day, so the day the query names does not
    /// depend on where the test runs.
    fn local_noon(year: i32, month: u32, day: u32) -> i64 {
        let date = chrono::NaiveDate::from_ymd_opt(year, month, day).expect("a real date");
        let noon = date.and_hms_opt(12, 0, 0).expect("noon");
        noon.and_local_timezone(chrono::Local).single().expect("one local noon").timestamp()
    }

    #[test]
    fn the_search_keys_build_the_query_the_row_carries() {
        let row = searchable_row("Quarterly report", "anna@example.com", 0);
        assert_eq!(
            message_search_query(SearchAction::Subject, &row).as_deref(),
            Some(r#"subject:"Quarterly report""#)
        );
        assert_eq!(
            message_search_query(SearchAction::From, &row).as_deref(),
            Some("from:anna@example.com")
        );
        assert_eq!(
            message_search_query(SearchAction::Contact, &row).as_deref(),
            Some("(from:anna@example.com or to:anna@example.com)")
        );
    }

    /// The thread key asks for the conversation by its id, so a subject
    /// the reply renamed makes no difference to it.
    #[test]
    fn the_thread_key_asks_for_the_conversation_by_id() {
        let row = searchable_row("Re: Quarterly report", "anna@example.com", 0);
        let query = message_search_query(SearchAction::Thread, &row).expect("a query");
        assert_eq!(query, format!("thread_id:{}", row.thread_id));
        let pred = crate::rules::rules_engine::parse::parse_query(&query).expect("the query parses");
        match pred {
            crate::rules::rules_engine::Pred::ThreadId(id) => assert_eq!(id, row.thread_id),
            other => panic!("expected a thread term, got {other:?}"),
        }
    }

    /// The day is the one the list draws the message under, and the bounds
    /// are the calendar day around it.
    #[test]
    fn the_date_key_asks_for_the_day_the_message_is_dated() {
        let row = searchable_row("Quarterly report", "anna@example.com", local_noon(2026, 3, 31));
        assert_eq!(
            message_search_query(SearchAction::Date, &row).as_deref(),
            Some("date>=2026-03-31 date<2026-04-01")
        );
    }

    /// Nothing to search for is no search: the view stays where it is.
    #[test]
    fn a_row_with_nothing_to_search_for_builds_no_query() {
        let row = searchable_row("   ", "", 0);
        for action in [SearchAction::Subject, SearchAction::From, SearchAction::Contact] {
            assert_eq!(message_search_query(action, &row), None, "{action:?}");
        }
        // The thread is a number the row always carries, so that key has
        // something to ask for even when the message says nothing.
        assert!(message_search_query(SearchAction::Thread, &row).is_some());
    }

    /// The shifted keys keep what the list is showing and add their term
    /// to it; the unshifted ones replace it.
    #[test]
    fn the_shifted_search_keys_add_to_what_the_list_shows() {
        let query = MessageScope::Query("is:unread".to_string());
        let term = "from:anna@example.com";
        assert_eq!(
            joined_search_query(SearchMode::Narrow, &query.prefill_query(), term),
            format!("is:unread {term}")
        );
        assert_eq!(joined_search_query(SearchMode::Replace, &query.prefill_query(), term), term);

        // A folder view narrows over the terms the bar would be seeded
        // with, so the folder is still the scope.
        let folder =
            MessageScope::Folder { account: Some("Work".to_string()), path: "Clients".to_string() };
        let narrowed = joined_search_query(SearchMode::Narrow, &folder.prefill_query(), term);
        assert_eq!(narrowed, format!("{} {term}", folder.prefill_query().trim()));
        assert!(narrowed.starts_with("account:Work folder:Clients"), "{narrowed}");

        // With no search to add to, both keys do the same thing.
        let recent = MessageScope::Recent.prefill_query();
        assert_eq!(joined_search_query(SearchMode::Narrow, &recent, term), term);
    }

    /// A subject the parser would read as punctuation travels inside a
    /// quoted term, so the query it builds still parses to a subject match.
    #[test]
    fn a_subject_holding_punctuation_stays_one_term() {
        for subject in [r#"Report (draft), "final""#, "/etc/hosts/"] {
            let row = searchable_row(subject, "anna@example.com", 0);
            let query = message_search_query(SearchAction::Subject, &row).expect("a query");
            let pred =
                crate::rules::rules_engine::parse::parse_query(&query).expect("the query parses");
            match pred {
                crate::rules::rules_engine::Pred::FieldPhrase { field, value } => {
                    assert_eq!(field, "subject");
                    assert_eq!(value, row.subject);
                }
                other => panic!("expected one subject term, got {other:?}"),
            }
        }
    }

    /// With one account, a folder view is titled by its path alone. An
    /// account view names its account.
    #[test]
    fn a_folder_view_of_the_only_account_is_titled_by_its_path() {
        let folder = MessageScope::Folder {
            account: Some("Fastmail".to_string()),
            path: "Lists/Rust".to_string(),
        };
        assert_eq!(folder.title(1), "/Lists/Rust");
        let account = MessageScope::Account { name: "Fastmail".to_string() };
        assert_eq!(account.title(1), "Fastmail");
        assert_eq!(account.title(2), "Fastmail");
    }

    /// With several accounts, two accounts' INBOX get two titles.
    #[test]
    fn a_folder_view_among_several_accounts_names_its_account() {
        let fastmail = MessageScope::Folder {
            account: Some("Fastmail".to_string()),
            path: "INBOX".to_string(),
        };
        let work = MessageScope::Folder {
            account: Some("Work".to_string()),
            path: "INBOX".to_string(),
        };
        assert_eq!(fastmail.title(2), "Fastmail/INBOX");
        assert_ne!(fastmail.title(2), work.title(2));
        // A rules folder belongs to no account and stays a bare path.
        let filed = MessageScope::Folder { account: None, path: "Receipts".to_string() };
        assert_eq!(filed.title(2), "/Receipts");
    }

    /// Every kind of view names itself for a display rule's `view:` term,
    /// so a folder and an account of the same name are two views.
    #[test]
    fn each_kind_of_view_names_its_own_kind() {
        let folder = MessageScope::Folder {
            account: Some("Fastmail".to_string()),
            path: "Work/GitHub".to_string(),
        };
        assert_eq!(folder.view_names(), vec!["folder:Work/GitHub".to_string()]);
        assert_eq!(
            MessageScope::Account { name: "Fastmail".to_string() }.view_names(),
            vec!["account:Fastmail".to_string()]
        );
        assert_eq!(
            MessageScope::Tag("meta".to_string()).view_names(),
            vec!["tag:meta".to_string()]
        );
        assert_eq!(
            MessageScope::Query("  is:unread  ".to_string()).view_names(),
            vec!["query:is:unread".to_string()]
        );
        assert_eq!(MessageScope::Recent.view_names(), vec!["recent".to_string()]);
        // A rule naming the folder stays out of the account beside it.
        let rules = crate::rules::display_rules::parse_display_rules("view:account:Fastmail -> color red")
            .expect("rules");
        let matched = |scope: &MessageScope| {
            !rules.applying_in(&scope.view_names()).is_empty()
        };
        assert!(matched(&MessageScope::Account { name: "Fastmail".to_string() }));
        assert!(!matched(&folder));
    }

    /// A search names the folders, tags and accounts it asks for, so a
    /// rule written for a folder still holds once the reader narrows that
    /// folder with `/`.
    #[test]
    fn a_search_answers_to_the_views_it_names() {
        let names = MessageScope::Query("folder:GitHub failed".to_string()).view_names();
        assert!(names.contains(&"query:folder:GitHub failed".to_string()));
        assert!(names.contains(&"folder:GitHub".to_string()));

        let several =
            MessageScope::Query("tag:meta or account:Fastmail".to_string()).view_names();
        assert!(several.contains(&"tag:meta".to_string()));
        assert!(several.contains(&"account:Fastmail".to_string()));

        // A folder the search rules out is not the view it is showing.
        let negated = MessageScope::Query("failed -folder:Archive".to_string()).view_names();
        assert!(!negated.iter().any(|name| name == "folder:Archive"));

        // A query the parser rejects still names itself.
        let broken = MessageScope::Query("folder:".to_string()).view_names();
        assert_eq!(broken, vec!["query:folder:".to_string()]);
    }

    /// A query, a folder path and a tag name keep their case in the bar.
    /// An account is named by the window, and a query emptied back to the
    /// unscoped view has nothing typed left to show.
    #[test]
    fn a_query_and_a_folder_keep_their_case_in_the_bar() {
        assert!(MessageScope::Query("is:unread from:Ann".to_string()).title_as_written());
        assert!(!MessageScope::Query("   ".to_string()).title_as_written());
        assert!(!MessageScope::Recent.title_as_written());
        let tag = MessageScope::Tag("Rust".to_string());
        assert!(tag.title_as_written());
        assert!(tag.title(1).ends_with("Rust"), "{}", tag.title(1));
        assert!(!MessageScope::Account { name: "Fastmail".to_string() }.title_as_written());
        assert!(
            MessageScope::Folder {
                account: Some("Fastmail".to_string()),
                path: "Lists/Rust".to_string(),
            }
            .title_as_written()
        );
    }

    /// `folder:` names the folder in every account holding one, so an
    /// account's folder seeds its account beside it and the search opens on
    /// the mail the view was showing. A filed folder is nobody's, and seeds
    /// the path alone.
    #[test]
    fn folder_scope_prefills_its_folder_query() {
        let query = MessageScope::Folder {
            account: Some("7".to_string()),
            path: "Deleted Messages".into(),
        }
        .prefill_query();

        assert_eq!(query, r#"account:7 folder:"Deleted Messages" "#);
        assert_eq!(
            crate::rules::rules_engine::parse::parse_query(query.trim()).unwrap(),
            crate::rules::rules_engine::Pred::And(vec![
                crate::rules::rules_engine::Pred::Account("7".into()),
                crate::rules::rules_engine::Pred::InFolder("Deleted Messages".into()),
            ]),
        );

        let filed = MessageScope::Folder { account: None, path: "Unread".into() }.prefill_query();
        assert_eq!(filed, "folder:Unread ");
        assert_eq!(
            crate::rules::rules_engine::parse::parse_query(filed.trim()).unwrap(),
            crate::rules::rules_engine::Pred::InFolder("Unread".into()),
        );

        // An account named with a space is quoted the same way a path is.
        assert_eq!(
            MessageScope::Folder { account: Some("Work Mail".into()), path: "INBOX".into() }
                .prefill_query(),
            r#"account:"Work Mail" folder:INBOX "#,
        );

        assert_eq!(MessageScope::Recent.prefill_query(), "");
    }

    /// `/` in a tag view starts from the tag, so typing narrows the mail
    /// the view was showing. A tag named with a space stays one term.
    #[test]
    fn tag_scope_prefills_its_tag_query() {
        for name in ["Work", "Client Mail"] {
            let query = MessageScope::Tag(name.into()).prefill_query();
            assert!(query.ends_with(' '), "{query:?}");
            assert_eq!(
                crate::rules::rules_engine::parse::parse_query(query.trim()).unwrap(),
                crate::rules::rules_engine::Pred::HasTag(name.into()),
            );
        }
    }

    #[test]
    fn query_scope_prefills_the_active_query() {
        assert_eq!(
            MessageScope::Query("from:a".into()).prefill_query(),
            "from:a "
        );
        assert_eq!(
            MessageScope::Query("from:a ".into()).prefill_query(),
            "from:a "
        );
        assert_eq!(MessageScope::Query(String::new()).prefill_query(), "");
    }

    #[test]
    fn search_scope_preserves_the_last_sidebar_focus() {
        assert_eq!(
            sidebar_focus_for_scope(
                SidebarFocus::Tags,
                &MessageScope::Query("from:alice".into()),
            ),
            SidebarFocus::Tags
        );
        assert_eq!(
            sidebar_focus_for_scope(
                SidebarFocus::Folders,
                &MessageScope::Query("from:bob".into()),
            ),
            SidebarFocus::Folders
        );
    }

    #[test]
    fn folder_and_tag_scopes_select_their_sidebar() {
        assert_eq!(
            sidebar_focus_for_scope(
                SidebarFocus::Tags,
                &MessageScope::Folder {
                    account: Some("1".to_string()),
                    path: "Inbox".into(),
                },
            ),
            SidebarFocus::Folders
        );
        assert_eq!(
            sidebar_focus_for_scope(
                SidebarFocus::Folders,
                &MessageScope::Tag("work".into()),
            ),
            SidebarFocus::Tags
        );
    }

    #[test]
    fn history_recall_walks_back_and_returns_to_the_draft() {
        let mut history = QueryHistory::default();
        history.push("from:alice");
        history.push("tag:work");

        assert_eq!(history.previous("dra"), Some("tag:work".into()));
        assert_eq!(history.previous("tag:work"), Some("from:alice".into()));
        assert_eq!(history.previous("from:alice"), None);
        assert_eq!(history.next(), Some("tag:work".into()));
        assert_eq!(history.next(), Some("dra".into()));
        assert_eq!(history.next(), None);
    }

    #[test]
    fn history_dedupes_resubmissions_and_ignores_blank_queries() {
        let mut history = QueryHistory::default();
        history.push("from:alice");
        history.push("tag:work");
        history.push("from:alice");
        history.push("   ");

        assert_eq!(history.previous(""), Some("from:alice".into()));
        assert_eq!(history.previous("from:alice"), Some("tag:work".into()));
        assert_eq!(history.previous("tag:work"), None);
    }

    #[test]
    fn history_reset_restarts_recall_from_the_newest_entry() {
        let mut history = QueryHistory::default();
        history.push("from:alice");
        history.push("tag:work");
        assert_eq!(history.previous(""), Some("tag:work".into()));
        assert_eq!(history.previous("tag:work"), Some("from:alice".into()));

        history.reset();
        assert_eq!(history.previous("from:alice edited"), Some("tag:work".into()));
        assert_eq!(history.next(), Some("from:alice edited".into()));
    }

    #[test]
    fn history_next_without_recall_does_nothing() {
        let mut history = QueryHistory::default();
        history.push("from:alice");
        assert_eq!(history.next(), None);
    }

    #[test]
    fn a_folder_is_shown_whole_or_narrowed_and_not_by_a_query_that_leaves_it_out() {
        let query = |text: &str| MessageScope::Query(text.to_string());
        let folder = MessageScope::Folder { account: None, path: "MCP Send".into() };
        assert!(folder.shows_folder("MCP Send"));
        assert!(query(&format!("{} from:ann", folder.prefill_query())).shows_folder("MCP Send"));
        assert!(!query("not folder:\"MCP Send\"").shows_folder("MCP Send"));
        assert!(!query("subject:\"MCP Send\"").shows_folder("MCP Send"));
        assert!(!MessageScope::Recent.shows_folder("MCP Send"));
    }
}
