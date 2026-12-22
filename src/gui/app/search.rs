use super::*;

/// The `/` search: the line being typed, where it was opened from, and
/// what was asked before.
pub(crate) struct SearchBar {
    /// Replaces the message pane title while `/` search is active.
    pub(crate) input: Option<TextInput>,
    /// Scope restored when an active search is cancelled with Escape.
    pub(crate) origin: Option<MessageScope>,
    /// The view the query on screen narrows, which Escape goes back to.
    pub(crate) base: Option<MessageScope>,
    /// Submitted queries recalled with Up/Ctrl-P and Down/Ctrl-N.
    pub(crate) history: QueryHistory,
    /// Identifies the latest requested query so stale worker results are ignored.
    pub(crate) generation: u64,
    /// When the text in the bar last changed.
    pub(crate) last_edit: Option<Instant>,
    /// An empty answer kept off the screen until [`EMPTY_RESULT_HOLD`] has
    /// passed since the last keystroke.
    pub(crate) held: Option<HeldResult>,
    /// Tab moved the keyboard from the open bar to Send Drafts.
    pub(crate) send_focused: bool,
}

/// How long after a keystroke an empty or failed live search waits before
/// it replaces the rows on screen. Typing through a word passes prefixes
/// that match nothing; showing each one blanks the list between two lists
/// that have rows.
pub(crate) const EMPTY_RESULT_HOLD: Duration = Duration::from_millis(500);

/// A key the open bar answers before the text does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BarKey {
    /// Escape: the edit is dropped and the view it began over comes back.
    Cancel,
    /// Ctrl-C: the text goes, the bar stays. Cmd-C still copies.
    Clear,
}

pub(crate) fn bar_key(press: &KeyPress) -> Option<BarKey> {
    if press.plain() && press.named() == Some(NamedKey::Escape) {
        Some(BarKey::Cancel)
    } else if press.ctrl && !press.cmd && !press.alt && press.key_is('c') {
        Some(BarKey::Clear)
    } else {
        None
    }
}

/// What a key does to the Send Drafts button beside the open bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SendKey {
    /// Tab: to the button, or back to the bar.
    Focus(bool),
    Press,
    /// The button has the keyboard and no use for the key.
    Ignore,
}

/// `None` leaves the key to the bar. Escape always goes there.
pub(crate) fn send_key(focused: bool, press: &KeyPress) -> Option<SendKey> {
    match press.named() {
        Some(NamedKey::Tab) if press.plain() => Some(SendKey::Focus(!focused)),
        Some(NamedKey::Escape) => None,
        _ if !focused => None,
        Some(NamedKey::Enter | NamedKey::Space) if press.plain() => Some(SendKey::Press),
        _ => Some(SendKey::Ignore),
    }
}

/// The view a query shown over `from` narrows: `from` itself, unless it
/// is a query too, which narrows the view `kept` names.
pub(crate) fn query_base(from: &MessageScope, kept: Option<MessageScope>) -> Option<MessageScope> {
    match from {
        MessageScope::Query(_) => kept,
        view => Some(view.clone()),
    }
}

pub(crate) struct HeldResult {
    pub(crate) result: SearchResult,
    pub(crate) due: Instant,
}

/// When an answer that just arrived may be shown, or `None` for at once.
/// Only an empty or failed answer to a live search waits, and only while
/// the list has rows to lose. The deadline runs from the keystroke, so a
/// slow query does not add to it.
pub(crate) fn empty_result_due(
    result: &SearchResult,
    bar_open: bool,
    rows_shown: bool,
    last_edit: Option<Instant>,
    now: Instant,
) -> Option<Instant> {
    let empty = result.rows.as_ref().map_or(true, Vec::is_empty);
    let due = last_edit? + EMPTY_RESULT_HOLD;
    (empty && bar_open && rows_shown && now < due).then_some(due)
}

impl App {
    /// Every new search drops a held answer: it answers an older query.
    pub(crate) fn queue_search(&mut self, query: String, preserve_scroll: bool) {
        self.list.search.generation = self.list.search.generation.wrapping_add(1);
        self.list.search.held = None;
        let job = SearchJob { generation: self.list.search.generation, query, preserve_scroll };
        if self.workers.search.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_search_worker_stopped());
        }
    }

    pub(crate) fn apply_search_result(&mut self, result: SearchResult) {
        if result.generation != self.list.search.generation {
            return;
        }
        let bar_open = self.list.search.input.is_some();
        let rows_shown = !self.list.messages.rows.is_empty();
        let last_edit = self.list.search.last_edit;
        if let Some(due) = empty_result_due(&result, bar_open, rows_shown, last_edit, Instant::now()) {
            self.list.search.held = Some(HeldResult { result, due });
            return;
        }
        self.show_search_result(result);
    }

    /// Shows the held empty answer once its hold has run out.
    pub(crate) fn release_held_search(&mut self, now: Instant) {
        if self.list.search.held.as_ref().is_some_and(|held| now >= held.due) {
            let held = self.list.search.held.take().expect("checked above");
            self.show_search_result(held.result);
        }
    }

    fn show_search_result(&mut self, result: SearchResult) {
        let title = if let Some(input) = &self.list.search.input {
            (input.text() == result.query).then(|| result.query.clone())
        } else {
            match &self.list.scope {
                MessageScope::Query(query) if *query == result.query => {
                    Some(self.list.scope.title(self.config.accounts.len()))
                }
                _ => None,
            }
        };
        let Some(title) = title else { return };
        // A live search names the bar after what is typed so far; with
        // the box closed the running scope decides, and an emptied query
        // has fallen back to the unscoped title.
        let title_as_written = if self.list.search.input.is_some() {
            !title.trim().is_empty()
        } else {
            self.list.scope.title_as_written()
        };
        match result.rows {
            // A re-run of the query already on screen — a mark committing, a
            // sync landing, a reclassify chunk — leaves the reader where they
            // were reading. Only a query they changed starts at the top.
            Ok(rows) => {
                self.set_message_rows(title, title_as_written, rows, result.preserve_scroll)
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_message_search_failed(&error));
                self.set_message_rows(title, title_as_written, Vec::new(), false);
            }
        }
        self.recompute_display_rewrites();
        self.request_redraw();
    }

    /// Opens the search input seeded with the current view's query — the
    /// folder query in a folder view, the active query when searching;
    /// a previous query is one Up away. Escape cancels; Ctrl-C clears.
    pub(crate) fn begin_search(&mut self) {
        self.list.search.origin = Some(self.list.scope.clone());
        self.list.search.input = Some(TextInput::new(self.list.scope.prefill_query()));
        self.list.search.send_focused = false;
        self.list.search.history.reset();
        self.request_redraw();
    }

    /// Searches for what the message under the cursor carries: its
    /// subject, its sender, the day it is dated, its conversation, or
    /// every message its sender's address is on either side of. A message
    /// carrying nothing to search for leaves the view where it is.
    ///
    /// [`SearchMode::Narrow`] keeps what the list is showing and adds the
    /// term to it, over the same text `/` would seed the bar with: a
    /// query as it stands, a folder view as its `account:`/`folder:`
    /// terms.
    pub(crate) fn search_from_message(&mut self, mode: SearchMode, action: SearchAction) {
        let Some(id) = self.list.messages.selected else { return };
        let Some(row) = self.list.messages.rows.iter().find(|row| row.id == id) else { return };
        let Some(term) = message_search_query(action, row) else { return };
        let query = joined_search_query(mode, &self.list.scope.prefill_query(), &term);
        self.show_query(query);
    }

    /// Puts the list on a query the reader did not type. The search bar
    /// stays closed, and the query joins the history, so Up in the bar
    /// recalls it like any other.
    pub(crate) fn show_query(&mut self, query: String) {
        self.list.search.input = None;
        self.list.search.origin = None;
        self.list.search.base = query_base(&self.list.scope, self.list.search.base.take());
        self.list.search.history.push(&query);
        self.list.messages.title = query.clone();
        self.list.messages.title_as_written = true;
        self.list.scope = MessageScope::Query(query.clone());
        self.queue_search(query, false);
        self.request_redraw();
    }

    pub(crate) fn recall_history(&mut self, step: HistoryStep) {
        let Some(input) = &mut self.list.search.input else { return };
        let recalled = match step {
            HistoryStep::Previous => self.list.search.history.previous(input.text()),
            HistoryStep::Next => self.list.search.history.next(),
        };
        if let Some(query) = recalled {
            input.set_text(query);
            self.refresh_live_search();
        }
    }

    pub(crate) fn refresh_live_search(&mut self) {
        let Some(input) = &self.list.search.input else { return };
        let query = input.text().to_string();
        self.list.search.last_edit = Some(Instant::now());
        self.queue_search(query, false);
        self.request_redraw();
    }

/// Ctrl-C in the bar: empties it and lists what the empty query does.
pub(crate) fn clear_search_input(&mut self) {
    let Some(input) = &mut self.list.search.input else { return };
    if input.clear() {
        self.list.search.history.reset();
        self.refresh_live_search();
    }
}

/// Escape over a query with the bar closed: the view it narrows comes
/// back. False when no query is on screen.
pub(crate) fn clear_filter(&mut self) -> Result<bool, Box<dyn Error>> {
    if !matches!(&self.list.scope, MessageScope::Query(query) if !query.trim().is_empty()) {
        return Ok(false);
    }
    let scope = self.list.search.base.take().unwrap_or(MessageScope::Recent);
    self.show_scope(scope)?;
    self.request_redraw();
    Ok(true)
}

pub(crate) fn cancel_search(&mut self) -> Result<(), Box<dyn Error>> {
        self.list.search.input = None;
        let scope = self.list.search.origin.take().unwrap_or(MessageScope::Recent);
        self.show_scope(scope)?;
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn submit_search(&mut self) -> Result<(), Box<dyn Error>> {
        let query = self
            .list.search.input
            .take()
            .map(|input| input.text().trim_end().to_string())
            .unwrap_or_default();
        let origin = self.list.search.origin.take().unwrap_or(MessageScope::Recent);
        self.list.search.base = query_base(&origin, self.list.search.base.take());
        self.list.search.history.push(&query);
        self.list.messages.title =
            if query.is_empty() { RECENT_TITLE.to_string() } else { query.clone() };
        self.list.messages.title_as_written = !query.trim().is_empty();
        self.list.scope = MessageScope::Query(query.clone());
        // Enter runs the query the live search already answered: the rows
        // are the ones on screen, so the reader keeps their place in them.
        self.queue_search(query, true);
        self.request_redraw();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
use winit::keyboard::Key;

use crate::shared::widgets::fixtures::{press_key, press_with_ctrl};

use super::*;

fn result(rows: Result<Vec<ListedRow>, String>) -> SearchResult {
        SearchResult { generation: 1, query: "q".to_string(), preserve_scroll: false, rows }
    }

    fn row() -> ListedRow {
        ListedRow {
            folder: "INBOX".to_string(),
            has_attachment: false,
            note: None,
            id: 1,
            date: 0,
            from_name: None,
            from_addr: "someone@example.test".to_string(),
            subject: "s".to_string(),
            unread: false,
            flagged: false,
            flag_color: 0,
            thread_id: 1,
            parent_id: 0,
        }
    }

    #[test]
    fn an_empty_answer_mid_typing_waits_out_the_hold_from_the_keystroke() {
        let edit = Instant::now();
        let arrived = edit + Duration::from_millis(100);
        let due = empty_result_due(&result(Ok(Vec::new())), true, true, Some(edit), arrived);
        assert_eq!(due, Some(edit + EMPTY_RESULT_HOLD));
    }

    #[test]
    fn a_failed_answer_mid_typing_waits_too() {
        let edit = Instant::now();
        let due = empty_result_due(&result(Err("syntax".to_string())), true, true, Some(edit), edit);
        assert!(due.is_some());
    }

    #[test]
    fn an_answer_with_rows_shows_at_once() {
        let edit = Instant::now();
        assert_eq!(empty_result_due(&result(Ok(vec![row()])), true, true, Some(edit), edit), None);
    }

    #[test]
    fn an_empty_answer_after_the_hold_shows_at_once() {
        let edit = Instant::now();
        let late = edit + EMPTY_RESULT_HOLD;
        assert_eq!(empty_result_due(&result(Ok(Vec::new())), true, true, Some(edit), late), None);
    }

    #[test]
    fn an_empty_answer_with_the_bar_closed_shows_at_once() {
        let edit = Instant::now();
        assert_eq!(empty_result_due(&result(Ok(Vec::new())), false, true, Some(edit), edit), None);
    }

    #[test]
    fn an_empty_answer_over_an_empty_list_shows_at_once() {
        let edit = Instant::now();
        assert_eq!(empty_result_due(&result(Ok(Vec::new())), true, false, Some(edit), edit), None);
    }

    #[test]
    fn nothing_typed_holds_nothing() {
        assert_eq!(empty_result_due(&result(Ok(Vec::new())), true, true, None, Instant::now()), None);
    }

#[test]
fn escape_cancels_the_bar_and_ctrl_c_clears_it() {
    let escape = Key::Named(NamedKey::Escape);
    assert_eq!(bar_key(&press_key(&escape)), Some(BarKey::Cancel));
    let c = Key::Character("c".into());
    assert_eq!(bar_key(&press_with_ctrl(&c, true)), Some(BarKey::Clear));
    assert_eq!(bar_key(&press_key(&c)), None);
}

#[test]
fn cmd_c_in_the_bar_is_left_to_copy() {
    let c = Key::Character("c".into());
    let copy = KeyPress { cmd: true, ..press_key(&c) };
    assert_eq!(bar_key(&copy), None);
    let modified_escape = Key::Named(NamedKey::Escape);
    assert_eq!(bar_key(&press_with_ctrl(&modified_escape, true)), None);
}

#[test]
fn a_query_over_a_folder_goes_back_to_the_folder() {
    let folder = MessageScope::Folder { account: None, path: "Inbox".into() };
    assert_eq!(query_base(&folder, None), Some(folder.clone()));
}

#[test]
fn a_query_over_a_query_goes_back_to_the_first_ones_view() {
    let folder = MessageScope::Folder { account: None, path: "Inbox".into() };
    let query = MessageScope::Query("from:me".into());
    assert_eq!(query_base(&query, Some(folder.clone())), Some(folder));
    assert_eq!(query_base(&query, None), None);
}

#[test]
fn tab_moves_between_the_bar_and_send_drafts_and_enter_presses_it() {
    let tab = Key::Named(NamedKey::Tab);
    let enter = Key::Named(NamedKey::Enter);
    assert_eq!(send_key(false, &press_key(&tab)), Some(SendKey::Focus(true)));
    assert_eq!(send_key(true, &press_key(&tab)), Some(SendKey::Focus(false)));
    assert_eq!(send_key(true, &press_key(&enter)), Some(SendKey::Press));
    // Enter in the bar runs the query; Escape is the bar's either way.
    assert_eq!(send_key(false, &press_key(&enter)), None);
    let escape = Key::Named(NamedKey::Escape);
    assert_eq!(send_key(true, &press_key(&escape)), None);
}

#[test]
fn typing_over_the_focused_button_does_not_reach_the_bar() {
    let letter = Key::Character("x".into());
    assert_eq!(send_key(true, &press_key(&letter)), Some(SendKey::Ignore));
    assert_eq!(send_key(false, &press_key(&letter)), None);
}
}
