use super::*;

impl App {
    pub(crate) fn show_recent(&mut self) -> Result<(), Box<dyn Error>> {
        self.show_scope(MessageScope::Recent)
    }

    pub(crate) fn show_folder(&mut self, key: &str) -> Result<(), Box<dyn Error>> {
        if let Some(path) = key.strip_prefix(FILED_KEY_PREFIX) {
            return self
                .show_scope(MessageScope::Folder { account: None, path: path.to_string() });
        }
        let (name, path) = if let Some(name) = key.strip_prefix("account:") {
            (name, None)
        } else if let Some(value) = key.strip_prefix("folder:") {
            let (name, path) = value.split_once(':').ok_or(lb::INVALID_FOLDER_SELECTION)?;
            (name, Some(path))
        } else {
            return Err(lb::INVALID_FOLDER_SELECTION.into());
        };
        let account = self
            .config
            .accounts
            .iter()
            .find(|account| account.name == name)
            .ok_or(lb::ACCOUNT_NOT_CONFIGURED)?
            .name
            .clone();
        match path {
            Some(path) => self.show_scope(MessageScope::Folder {
                account: Some(account),
                path: path.to_string(),
            }),
            None => self.show_scope(MessageScope::Account { name: account }),
        }
    }

    pub(crate) fn show_tag(&mut self, tag: &str) -> Result<(), Box<dyn Error>> {
        self.show_scope(MessageScope::Tag(tag.to_string()))
    }

    pub(crate) fn show_scope(&mut self, scope: MessageScope) -> Result<(), Box<dyn Error>> {
        self.list.reveal = None;
        self.sidebar.focus = sidebar_focus_for_scope(self.sidebar.focus, &scope);
        self.select_sidebar_for_scope(&scope);
        if let MessageScope::Query(query) = &scope {
            let query = query.clone();
            self.list.messages.title = scope.title(self.config.accounts.len());
            self.list.messages.title_as_written = scope.title_as_written();
            self.list.search.base = query_base(&self.list.scope, self.list.search.base.take());
            self.list.scope = scope;
            self.queue_search(query, false);
            return Ok(());
        }

        // Reflect the click before touching SQLite. Keeping old rows here would
        // let a second click open a message from the previous directory.
        self.list.messages.title_as_written = scope.title_as_written();
        self.list.messages.set_rows(scope.title(self.config.accounts.len()), Vec::new());
        self.clear_shown_message();
        self.list.scope = scope.clone();
        self.queue_collection(scope, false, false);
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn queue_collection(&mut self, scope: MessageScope, preserve_scroll: bool, refresh_sidebar: bool) {
        // Raising this first is what cancels the read already in flight.
        let generation = self.list.generation.fetch_add(1, Ordering::Relaxed) + 1;
        let job = CollectionJob { generation, scope, preserve_scroll, count_epoch: self.sidebar.count_epoch };
        let command = if refresh_sidebar {
            CollectionCommand::Refresh(job)
        } else {
            CollectionCommand::Load(job)
        };
        if self.workers.collection.send(command).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_collection_worker_stopped());
        }
    }

}

/// What a row write owes the reading pane. Both row writers move the
/// selection on their own — to the nearest surviving row when the read
/// dropped the one under it, to nothing when the rows are a different
/// list — and the pane holds the message it was last given and nothing
/// else. A move left unanswered is a message highlighted in the list with
/// another one open under it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum PaneSync {
    Keep,
    Show(i64),
    Clear,
}

impl PaneSync {
    pub(crate) fn between(before: Option<i64>, after: Option<i64>) -> Self {
        match after {
            _ if before == after => Self::Keep,
            Some(id) => Self::Show(id),
            None => Self::Clear,
        }
    }
}

impl App {
    /// The single funnel for rows read from the store. Marks the store has
    /// not committed yet are replayed onto them, so a refresh landing in the
    /// middle of a run of marks paints what the reader has already done
    /// rather than the state the store still describes.
    ///
    /// `keep_place` says whether these rows re-read the list on screen, in
    /// which case the reader's scroll and selection carry over; a new
    /// collection or a changed query starts at the top instead.
    pub(crate) fn set_message_rows(
        &mut self,
        title: String,
        title_as_written: bool,
        rows: Vec<ListedRow>,
        keep_place: bool,
    ) {
        self.list.messages.title_as_written = title_as_written;
        let was_selected = self.list.messages.selected;
        // Replayed before the list takes the rows, so a row a queued delete
        // dropped never reaches the lines the list lays out.
        let mut rows = rows;
        self.workers.mark.replay_paint(&mut rows);
        if keep_place {
            self.list.messages.refresh_rows(title, rows);
        } else {
            self.list.messages.set_rows(title, rows);
        }
        if let Some(id) = self.list.reveal {
            let rect = self.pane_rect(Pane::MessageList);
            let metrics = self.metrics();
            if self.list.messages.reveal(id, rect, &metrics) {
                self.list.reveal = None;
            }
        }
        match PaneSync::between(was_selected, self.list.messages.selected) {
            PaneSync::Keep => {}
            PaneSync::Show(id) => self.show_message(id),
            PaneSync::Clear => self.clear_shown_message(),
        }
    }

    pub(crate) fn apply_collection_result(&mut self, result: CollectionResult) {
        if result.job.generation != self.list.generation.load(Ordering::Relaxed)
            || result.job.scope != self.list.scope
            || self.list.search.input.is_some()
        {
            self.request_redraw();
            return;
        }
        match result.rows {
            Ok(rows) => {
                // A refresh keeps the reader's position, and so does the full
                // page completing a chunked load — its first screenful is
                // already on screen and may already have been scrolled.
                let keep_place = result.job.preserve_scroll || !result.partial;
                self.set_message_rows(
                    result.job.scope.title(self.config.accounts.len()),
                    result.job.scope.title_as_written(),
                    rows,
                    keep_place,
                );
                self.recompute_display_rewrites();
            }
            Err(error) if result.partial => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_collection_preview_failed(&error))
            }
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_collection_load_failed(&error)),
        }
        self.request_redraw();
    }

    /// Records that a worker has changed something the list shows. The read
    /// itself happens from the idle handler once the changes stop arriving,
    /// so a run of them costs one rebuild of the rows and paints one state.
    pub(crate) fn queue_settled_read(&mut self, recount: bool) {
        self.list.settling =
            Some(SettlingRead::extended(self.list.settling, Instant::now(), recount));
    }

    pub(crate) fn refresh_current_collection(&mut self) -> Result<(), Box<dyn Error>> {
        self.refresh_collection(true)
    }

    /// Reads the open list again, and the sidebar with it when `recount`.
    pub(crate) fn refresh_collection(&mut self, recount: bool) -> Result<(), Box<dyn Error>> {
        if self.list.search.input.is_some() || matches!(self.list.scope, MessageScope::Query(_)) {
            let query = match &self.list.search.input {
                Some(input) => input.text().to_string(),
                None => match &self.list.scope {
                    MessageScope::Query(query) => query.clone(),
                    _ => unreachable!(),
                },
            };
            self.queue_search(query, true);
            // Keep counts current while search owns the message pane. The
            // recent rows are discarded because the visible scope is Query.
            if recount {
                self.queue_collection(MessageScope::Recent, true, true);
            }
        } else {
            self.queue_collection(self.list.scope.clone(), true, recount);
        }
        Ok(())
    }

    /// The view the window currently has open over a pane. Only one is
    /// ever open: opening any of them closes the one before it.
    pub(crate) fn open_dynamic(&self) -> Option<Dynamic> {
        if self.reader.compose.is_some() {
            return Some(Dynamic::NewMessage);
        }
        if let Some(inline) = &self.reader.editors.inline {
            return Some(match &inline.file {
                Some(EditedFile::Settings | EditedFile::Passphrases) => Dynamic::ConfigEditor,
                Some(EditedFile::Rules) => Dynamic::MessageRuleEditor,
                Some(EditedFile::DisplayRules) => Dynamic::DisplayRuleEditor,
                Some(EditedFile::AddressList(_)) => Dynamic::AddressListEditor,
                None => Dynamic::MessageSource,
            });
        }
        self.reader.links.is_some().then_some(Dynamic::Links)
    }

    /// Shows what an `inboxctl://` URL names in the main window: a message
    /// in its folder, an account or a folder, or a query. Mail the store
    /// does not hold is reported in a message box.
    pub(crate) fn open_link(&mut self, link: crate::gui::link::Link) {
        use crate::gui::link::{Link, MessageRef};

        if let Some(window) = &self.surface.window {
            window.focus_window();
        }
        let failed = |error: Box<dyn Error>| lb::link_not_opened(error);
        let opened: Result<(), String> = match link {
            Link::Search(query) => {
                self.show_query(query);
                Ok(())
            }
            Link::Folder { account, path } => {
                if self.config.accounts.iter().any(|known| known.name == account) {
                    let key = match path {
                        Some(path) => format!("folder:{account}:{path}"),
                        None => format!("account:{account}"),
                    };
                    self.show_folder(&key).map_err(failed)
                } else {
                    Err(lb::link_account_not_found(&account))
                }
            }
            Link::Message(reference) => {
                let ids = match reference {
                    MessageRef::Row(id) => Ok(vec![id]),
                    MessageRef::MessageId(message_id) => self.store.messages_by_message_id(&message_id),
                };
                match ids.and_then(|ids| self.store.message_locations(&ids)) {
                    Err(error) => Err(failed(error)),
                    Ok(found) => match found.into_iter().next() {
                        None => Err(lb::LINK_MESSAGE_NOT_FOUND.to_string()),
                        Some((id, account, folder)) => {
                            let shown = self.show_folder(&format!("folder:{account}:{folder}")).map_err(failed);
                            if shown.is_ok() {
                                self.reveal_message(id);
                            }
                            shown
                        }
                    },
                }
            }
        };
        if let Err(text) = opened {
            self.sheets.message_box = Some(MessageBox::new(&text, lb::ANSWER_OK));
        }
        self.request_redraw();
    }

    /// Selects and opens the message `id`, or, when the list does not hold
    /// it yet, selects it once rows that hold it arrive.
    pub(crate) fn reveal_message(&mut self, id: i64) {
        let rect = self.pane_rect(Pane::MessageList);
        let metrics = self.metrics();
        let before = self.list.messages.selected;
        if self.list.messages.reveal(id, rect, &metrics) {
            self.list.reveal = None;
            if let Some(selected) = self.list.messages.selected
                && before != Some(selected)
            {
                self.show_message(selected);
            }
        } else {
            self.list.reveal = Some(id);
        }
        self.request_redraw();
    }

    pub(crate) fn select_message(&mut self, action: ListAction) {
        self.list.reveal = None;
        let rect = self.pane_rect(Pane::MessageList);
        let metrics = self.metrics();
        if self.list.messages.select(action, rect, &metrics) == KeyFlow::Handled {
            if let Some(id) = self.list.messages.selected {
                self.show_message(id);
            }
            self.request_redraw();
        }
    }

    /// `z` and a second key: opens or closes the thread folds. Closing the
    /// fold the selection sits in moves it to the line heading the fold,
    /// so that message is the one shown.
    pub(crate) fn fold_threads(&mut self, action: FoldAction) {
        let rect = self.pane_rect(Pane::MessageList);
        let metrics = self.metrics();
        let before = self.list.messages.selected;
        let list = &mut self.list.messages;
        let changed = match action {
            FoldAction::Toggle => list.toggle_fold(rect, &metrics),
            FoldAction::Close => list.close_fold(rect, &metrics),
            FoldAction::Open => list.open_fold(rect, &metrics),
            FoldAction::Reduce => list.reduce_folding(rect, &metrics),
            FoldAction::More => list.increase_folding(rect, &metrics),
        };
        if !changed {
            return;
        }
        if let Some(id) = self.list.messages.selected.filter(|&id| Some(id) != before) {
            self.show_message(id);
        }
        self.request_redraw();
    }

    /// The loaded rows of the current collection, newest first — where a
    /// whole-store pass starts, so what the window is showing settles before
    /// the pass works out into mail nobody is looking at.
    pub(crate) fn visible_message_ids(&self) -> Vec<i64> {
        self.list.messages.rows.iter().map(|row| row.id).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gui::widgets::messages_list::MessagesList;

    fn rows(ids: &[i64]) -> Vec<ListedRow> {
        ids.iter()
            .enumerate()
            .map(|(index, id)| ListedRow {
                folder: "INBOX".to_string(),
                has_attachment: false,
                note: None,
                id: *id,
                date: (ids.len() - index) as i64 * 100,
                from_name: None,
                from_addr: "someone@example.test".to_string(),
                subject: format!("message {id}"),
                unread: false,
                flagged: false,
                flag_color: 0,
                thread_id: *id,
                parent_id: 0,
            })
            .collect()
    }

    /// A read that still holds the open message asks the pane for nothing,
    /// which is what keeps a sync landing every few seconds from re-reading
    /// a body already on screen.
    #[test]
    fn a_refresh_that_keeps_the_open_message_leaves_the_pane_alone() {
        let mut list = MessagesList::new();
        list.set_rows("Inbox".to_string(), rows(&[1, 2, 3, 4]));
        list.selected = Some(2);

        let before = list.selected;
        list.refresh_rows("Inbox".to_string(), rows(&[1, 2, 3, 4, 5]));

        assert_eq!(PaneSync::between(before, list.selected), PaneSync::Keep);
    }

    /// The bug this guards: a read drops the row under the selection — the
    /// message was archived, or it no longer answers `is:flagged` — the
    /// list moves the highlight to the next row by itself, and the pane
    /// must be sent after it rather than left on the message that went.
    #[test]
    fn a_refresh_that_moves_the_selection_opens_the_row_it_moved_to() {
        let mut list = MessagesList::new();
        list.set_rows("is:flagged".to_string(), rows(&[1, 2, 3, 4]));
        list.selected = Some(2);

        let before = list.selected;
        list.refresh_rows("is:flagged".to_string(), rows(&[1, 3, 4]));

        let moved_to = list.selected.expect("the list keeps the reader on a row");
        assert_ne!(moved_to, 2, "the row the reader was on has left the results");
        assert_eq!(PaneSync::between(before, list.selected), PaneSync::Show(moved_to));
    }

    /// Nothing survives the read — the last flagged message was unflagged,
    /// or a failed search emptied the list. There is no row to open, so the
    /// pane is emptied instead of keeping a message the list no longer has.
    #[test]
    fn a_read_that_empties_the_list_empties_the_pane() {
        let mut list = MessagesList::new();
        list.set_rows("is:flagged".to_string(), rows(&[1, 2, 3]));
        list.selected = Some(2);

        let before = list.selected;
        list.refresh_rows("is:flagged".to_string(), Vec::new());

        assert_eq!(list.selected, None);
        assert_eq!(PaneSync::between(before, list.selected), PaneSync::Clear);
    }

    /// A different list altogether — the reader clicked another folder, or
    /// typed a query. `set_rows` drops a selection the new rows do not
    /// hold, and the pane goes with it.
    #[test]
    fn a_new_collection_without_the_open_message_empties_the_pane() {
        let mut list = MessagesList::new();
        list.set_rows("Inbox".to_string(), rows(&[1, 2, 3]));
        list.selected = Some(2);

        let before = list.selected;
        list.set_rows("Archive".to_string(), rows(&[7, 8, 9]));

        assert_eq!(PaneSync::between(before, list.selected), PaneSync::Clear);
    }
}
