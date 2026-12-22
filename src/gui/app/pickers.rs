use super::*;

impl App {
    /// Opens the `g` modal listing every account, folder, and tag in the
    /// sidebar, including ones hidden inside collapsed groups.
    pub(crate) fn open_folder_picker(&mut self) {
        let folders = self
            .sidebar.folders
            .all_entries()
            .into_iter()
            .map(|(label, key)| PickerItem { label, key });
        let tags = self
            .sidebar.tags
            .all_entries()
            .into_iter()
            .map(|(label, tag)| PickerItem { label, key: goto_tag_key(&tag) });
        self.ask(Dialog::Goto(Picker::new(folders.chain(tags).collect())));
    }

    /// Opens what the `g` modal handed back — the tag keys carry a prefix the
    /// folder tree's own keys never use.
    pub(crate) fn show_goto_target(&mut self, key: &str) -> Result<(), Box<dyn Error>> {
        match key.strip_prefix(GOTO_TAG_PREFIX) {
            Some(tag) => self.show_tag(tag),
            None => self.show_folder(key),
        }
    }

    /// Every synchronized account's mailboxes, as the rules file's `move`
    /// targets are checked against them. Empty (an account that has not
    /// listed its folders yet, a store still filling) checks nothing.
    pub(crate) fn known_folders(&self) -> crate::rules::rules_engine::parse::KnownFolders {
        let mut paths = Vec::new();
        for account in self.config.accounts.iter().filter(|account| {
            account.enabled && lists_folders(account.incoming.protocol)
        }) {
            match self.store.server_folders(&account.name) {
                Ok(folders) => paths.extend(folders),
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_listing_server_folders_failed(&error))
                }
            }
        }
        crate::rules::rules_engine::parse::KnownFolders::from_paths(paths)
    }

    /// Opens the `m v` modal listing every synchronized account's server
    /// folders — the actual mailboxes, not rule-derived virtual ones.
    pub(crate) fn open_move_picker(&mut self, ids: Vec<i64>) {
        let mut items = Vec::new();
        for account in self.config.accounts.iter().filter(|account| {
            account.enabled && lists_folders(account.incoming.protocol)
        }) {
            match self.store.server_folders(&account.name) {
                Ok(folders) => items.extend(folders.into_iter().map(|path| PickerItem {
                    label: format!("{}/{}", account.name, path),
                    key: format!("{}:{}", account.name, path),
                })),
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_listing_server_folders_failed(&error)),
            }
        }
        if items.is_empty() {
            return;
        }
        self.ask(Dialog::Move(ids, Picker::new(items)));
    }

    /// Hands a chosen move target to the mark worker. The list refreshes
    /// after the write commits, like flag changes.
    pub(crate) fn move_to_folder(&mut self, ids: Vec<i64>, key: &str) -> Result<(), Box<dyn Error>> {
        let (account, path) = key.split_once(':').ok_or(lb::INVALID_MOVE_SELECTION)?;
        self.record_location_undo(&ids);
        self.workers.mark
            .send(MarkCommand::Move {
                message_ids: ids,
                account: account.to_string(),
                target: path.to_string(),
            })?;
        self.request_redraw();
        Ok(())
    }

    /// Opens the `m t` modal listing every tag in the sidebar; typing a
    /// name no tag has offers it as a new manual tag.
    pub(crate) fn open_tag_picker(&mut self, ids: Vec<i64>) {
        let items = self
            .sidebar.tags
            .all_entries()
            .into_iter()
            .map(|(label, tag)| PickerItem { label, key: tag })
            .collect();
        self.ask(Dialog::Tag(ids, Picker::with_free_text(items, lb::PROMPT_ADD_TAG)));
    }

    /// Hands the chosen (or freshly typed) tag to the mark worker. The list
    /// refreshes after the write commits, like flag changes.
    pub(crate) fn tag_messages(&mut self, ids: Vec<i64>, tag: &str) -> Result<(), Box<dyn Error>> {
        self.record_tag_undo(&ids);
        self.workers.mark
            .send(MarkCommand::Tag { message_ids: ids, tag: tag.to_string() })?;
        self.request_redraw();
        Ok(())
    }

    /// Opens the `m T` tag line. One message opens on its own edits, so
    /// the line can be corrected; several open on an empty line, since
    /// what is written there is given to all of them alike.
    pub(crate) fn open_tag_editor(&mut self, ids: Vec<i64>) {
        let written = match ids.as_slice() {
            [id] => match self.store.load_row_manual_tag_edits(*id) {
                Ok((added, removed)) => crate::store::tag_specs_line(&added, &removed),
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::reading_manual_tags_failed(&error));
                    String::new()
                }
            },
            _ => String::new(),
        };
        self.ask(Dialog::TagLine(ids, Prompt::new("Tags", written)));
    }

    /// Opens the `m n` note line. One message opens on its note, so it can
    /// be corrected; several open on an empty line, since what is written
    /// there is given to all of them alike.
    pub(crate) fn open_note_editor(&mut self, ids: Vec<i64>) {
        let written = match ids.as_slice() {
            [id] => match self.store.note_of(*id) {
                Ok(note) => note.unwrap_or_default(),
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::reading_note_failed(&error));
                    String::new()
                }
            },
            _ => String::new(),
        };
        self.ask(Dialog::NoteLine(ids, Prompt::new(lb::PROMPT_NOTE, written)));
    }

    /// Shows the written note on the rows at once and hands it to the mark
    /// worker. An empty line takes the note off.
    pub(crate) fn submit_note_editor(&mut self, ids: Vec<i64>, line: &str) -> Result<(), Box<dyn Error>> {
        self.list.messages.set_notes(&ids, line);
        self.workers.mark
            .send(MarkCommand::Note { message_ids: ids, note: line.to_string() })?;
        self.request_redraw();
        Ok(())
    }

    /// Hands a written tag line to the mark worker. A line naming no tag
    /// after its sign is left standing for the user to correct.
    pub(crate) fn submit_tag_editor(&mut self, ids: Vec<i64>, line: &str) -> Result<(), Box<dyn Error>> {
        let (add, remove) = match crate::store::parse_tag_specs(line.split_whitespace()) {
            Ok(parsed) => parsed,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::message(&error));
                return Ok(());
            }
        };
        self.record_tag_undo(&ids);
        self.workers.mark
            .send(MarkCommand::EditTags { message_ids: ids, add, remove })?;
        self.request_redraw();
        Ok(())
    }
}
