use super::*;

impl App {
    /// Navigates, reorders or folds the sidebar's trees.
    pub(crate) fn folder_command(&mut self, action: FolderAction) -> Result<(), Box<dyn Error>> {
        let metrics = self.metrics();
        match (self.sidebar.focus, action) {
            // The two trees are one column, so Ctrl-K off the top of the
            // tags carries on into the folders above, and Ctrl-J off the
            // bottom of the folders comes back down.
            (SidebarFocus::Tags, FolderAction::Navigate(ListAction::PrevRow))
                if self.sidebar.tags.at_first_row() =>
            {
                let rect = self.pane_rect(Pane::Folders);
                if let Some(path) = self.sidebar.folders.select_edge(ListAction::LastRow, rect, &metrics)
                {
                    self.show_folder(&path)?;
                }
            }
            (SidebarFocus::Folders, FolderAction::Navigate(ListAction::NextRow))
                if self.sidebar.folders.at_last_row() =>
            {
                let rect = self.pane_rect(Pane::Tags);
                if let Some(tag) = self.sidebar.tags.select_edge(ListAction::FirstRow, rect, &metrics) {
                    self.show_tag(&tag)?;
                }
            }
            (SidebarFocus::Folders, FolderAction::Navigate(action)) => {
                let rect = self.pane_rect(Pane::Folders);
                if let Some(path) = self.sidebar.folders.select_relative(action, rect, &metrics) {
                    self.show_folder(&path)?;
                }
            }
            (SidebarFocus::Tags, FolderAction::Navigate(action)) => {
                let rect = self.pane_rect(Pane::Tags);
                if let Some(tag) = self.sidebar.tags.select_relative(action, rect, &metrics) {
                    self.show_tag(&tag)?;
                }
            }
            (SidebarFocus::Folders, FolderAction::Move(action)) => {
                if self.sidebar.folders.move_selected(action) {
                    self.save_folder_state();
                    self.request_redraw();
                }
            }
            (SidebarFocus::Folders, FolderAction::Fold | FolderAction::Unfold) => {
                if self.sidebar.folders.fold_selected(action == FolderAction::Fold) {
                    self.save_folder_state();
                    self.request_redraw();
                }
            }
            (SidebarFocus::Tags, FolderAction::Fold | FolderAction::Unfold) => {
                if self.sidebar.tags.fold_selected(action == FolderAction::Fold) {
                    self.request_redraw();
                }
            }
            (SidebarFocus::Tags, FolderAction::Move(_)) => {}
        }
        Ok(())
    }

    /// The second key of an `F` sequence. These act on the folder the pane
    /// has selected whichever tree the sidebar focus is in: the reader
    /// pressed `F` to say which pane is meant.
    pub(crate) fn folder_sequence(&mut self, command: FolderCommand) -> Result<(), Box<dyn Error>> {
        match command {
            FolderCommand::New => self.begin_folder_create(),
            FolderCommand::Rename => self.begin_folder_rename(),
            FolderCommand::Delete => self.ask_before_deleting_folder()?,
            FolderCommand::Hide => self.hide_selected_folder()?,
            FolderCommand::Ignore => self.ignore_selected_folder()?,
            FolderCommand::ShowHidden => self.toggle_hidden_folders()?,
        }
        Ok(())
    }

    /// Draws the hidden folders in the pane, or stops drawing them. A
    /// folder hidden from here is otherwise out of reach of the `F h` that
    /// would put it back.
    pub(crate) fn toggle_hidden_folders(&mut self) -> Result<(), Box<dyn Error>> {
        self.sidebar.state.show_hidden = !self.sidebar.state.show_hidden;
        self.settle_folder_choices(false)
    }

    /// The account and folder the pane's selection stands on, or `None`
    /// while it stands on an account row.
    pub(crate) fn selected_folder(&self) -> Option<FolderRef> {
        let row = self.sidebar.folders.rows.get(self.sidebar.folders.selected?)?;
        FolderRef::from_key(&row.path)
    }

    /// The account the pane's selection belongs to, whichever kind of row
    /// it stands on.
    pub(crate) fn selected_folder_account(&self) -> Option<String> {
        let row = self.sidebar.folders.rows.get(self.sidebar.folders.selected?)?;
        if let Some(name) = row.path.strip_prefix("account:") {
            return Some(name.to_string());
        }
        FolderRef::from_key(&row.path).map(|folder| folder.account)
    }

    /// The account by that name, as long as its folders are the server's
    /// to change. A POP3 account has one mailbox and no folder commands.
    pub(crate) fn folder_account(&self, name: &str) -> Option<&Account> {
        self.config
            .accounts
            .iter()
            .find(|account| account.name == name)
            .filter(|account| matches!(account.incoming.protocol, Protocol::Imap))
    }

    pub(crate) fn begin_folder_create(&mut self) {
        let Some(name) = self.selected_folder_account() else {
            return;
        };
        if self.folder_account(&name).is_none() {
            return;
        }
        // A folder row opens the line on a child of itself, an account row
        // on the top of its tree.
        let opening = self
            .selected_folder()
            .map(|folder| child_prefix(&folder.path))
            .unwrap_or_default();
        self.ask(Dialog::FolderName(FolderEdit::Create { account: name }, Prompt::new(lb::PROMPT_NEW_FOLDER, opening)));
    }

    pub(crate) fn begin_folder_rename(&mut self) {
        let Some(folder) = self.selected_folder() else {
            return;
        };
        if self.folder_account(&folder.account).is_none() {
            return;
        }
        let opening = folder.path.clone();
        self.ask(Dialog::FolderName(FolderEdit::Rename(folder), Prompt::new(lb::PROMPT_RENAME_FOLDER, opening)));
    }

    /// Nothing else in this program takes mail off the server without
    /// asking, so a folder deletion says what goes with it first.
    pub(crate) fn ask_before_deleting_folder(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(folder) = self.selected_folder() else {
            return Ok(());
        };
        if self.folder_account(&folder.account).is_none() {
            return Ok(());
        }
        let stored = self.store.imap_folder_message_count(&folder.account, &folder.path)?;
        let question = lb::delete_folder_question(&folder.path, stored);
        let choices = vec![
            ConfirmChoice { label: lb::ANSWER_DELETE_FOLDER.into(), key: "delete".into() },
            ConfirmChoice { label: lb::ANSWER_KEEP_FOLDER.into(), key: "keep".into() },
        ];
        self.ask(Dialog::FolderDelete(folder, Confirm::new(&question, choices)));
        Ok(())
    }

    pub(crate) fn submit_folder_prompt(&mut self, edit: FolderEdit, line: &str) {
        let target = line.trim();
        if target.is_empty() {
            return;
        }
        let (account, path, work) = match edit {
            FolderEdit::Create { account } => (account, target.to_string(), FolderWork::Create),
            FolderEdit::Rename(folder) if folder.path == target => return,
            FolderEdit::Rename(folder) => {
                (folder.account, folder.path, FolderWork::Rename(target.to_string()))
            }
        };
        self.send_folder_job(&account, path, work);
    }

    pub(crate) fn send_folder_job(&mut self, account: &str, path: String, work: FolderWork) {
        let Some(account) = self.folder_account(account).cloned() else {
            return;
        };
        if self.workers.folder.send(FolderJob { account, path, work }).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_folder_command_worker_stopped());
        }
    }

    /// Takes the selected folder out of the pane, or puts a folder back
    /// that this pane hid. It keeps synchronizing either way.
    pub(crate) fn hide_selected_folder(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(folder) = self.selected_folder() else {
            return Ok(());
        };
        self.sidebar.state.toggle_hidden(&folder.account, &folder.path);
        self.settle_folder_choices(false)
    }

    /// Takes the selected folder out of synchronization, so nothing of it
    /// is fetched again, or puts it back.
    pub(crate) fn ignore_selected_folder(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(folder) = self.selected_folder() else {
            return Ok(());
        };
        self.sidebar.state.toggle_ignored(&folder.account, &folder.path);
        self.settle_folder_choices(true)
    }

    /// Writes the pane's choices, files the folders under them and redraws.
    /// A change to what is synchronized also restarts the account workers:
    /// one already running holds the accounts it started with.
    pub(crate) fn settle_folder_choices(&mut self, syncing_changed: bool) -> Result<(), Box<dyn Error>> {
        self.write_folder_state();
        self.apply_folder_choices();
        if syncing_changed {
            self.restart_account_workers();
        }
        self.apply_folder_visibility()?;
        self.reload_sidebar()?;
        self.request_redraw();
        Ok(())
    }

    /// What a folder command the server agreed to leaves for the pane.
    pub(crate) fn folder_finished(&mut self, outcome: FolderOutcome) -> Result<(), Box<dyn Error>> {
        match &outcome.work {
            FolderWork::Create => {}
            FolderWork::Delete => self.sidebar.state.forget(&outcome.account, &outcome.path),
            FolderWork::Rename(target) => {
                self.sidebar.state.rename(&outcome.account, &outcome.path, target)
            }
        }
        self.settle_folder_choices(false)
    }
}
