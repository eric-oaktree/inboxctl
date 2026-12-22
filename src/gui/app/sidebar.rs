use super::*;

/// The first column: the folder and tag trees, and the counts they paint.
pub(crate) struct Sidebar {
    pub(crate) folders: TreeView,
    /// The counts the folder tree currently paints, kept so a mark can move
    /// them without waiting for the store to be recounted.
    pub(crate) counts: SidebarFolders,
    /// The folder paths a `file ... sort` rule ranks, as the last sidebar
    /// read found them.
    pub(crate) ranked: Vec<String>,
    pub(crate) tags: TreeView,
    /// Sidebar list controlled by Ctrl-J/Ctrl-K. Search leaves this unchanged.
    pub(crate) focus: SidebarFocus,
    /// The pane's folds and order as they were last written, together with
    /// the folders each account hides or leaves unsynchronized. Kept here
    /// so writing a fold keeps what `h` and `i` said.
    pub(crate) state: folder_state::FolderState,
    /// The rules file's `file ... color/background` actions: the colors
    /// its folders' sidebar rows are drawn in.
    pub(crate) paintings: Vec<crate::rules::rules_engine::FolderPainting>,
    /// Raised by every counter delta the tree takes; a sidebar read asked
    /// for under an older epoch may predate one.
    pub(crate) count_epoch: u64,
    /// A mark in the run under way could not say what it moved on the
    /// sidebar, so the run's read counts it again.
    pub(crate) recount_owed: bool,
}

impl App {
    /// Re-files the already discovered folders of every account into shown,
    /// hidden and unsynchronized, according to what the config file and the
    /// pane say. Sync writes these flags too, but only when it runs; doing
    /// it here is what makes a Settings save, or an `h` in the pane, take
    /// a folder off the tree without waiting for the next pass.
    ///
    /// The re-filing itself is a write, so it goes to the store-write
    /// worker; the tree is redrawn from it when
    /// [`StoreWritten::FolderVisibility`] comes back, not here.
    pub(crate) fn apply_folder_visibility(&mut self) -> Result<(), Box<dyn Error>> {
        let accounts = self.config.accounts.clone();
        for account in &accounts {
            let discovered = self.store.server_folders(&account.name)?;
            let mut hidden = Vec::new();
            let mut ignored = Vec::new();
            for path in discovered {
                match account.folder_role(&path) {
                    FolderRole::Hidden => hidden.push(path),
                    FolderRole::Ignored => ignored.push(path),
                    FolderRole::Listed => {}
                }
            }
            // `F .` draws the hidden folders anyway, which is the only way
            // to reach one and put it back. Ignored folders stay out of the
            // pane: nothing of them is fetched, so there is nothing to draw
            // a count or a row from.
            if self.sidebar.state.show_hidden {
                hidden.clear();
            }
            let _ = self.workers.store_write.send(StoreWrite::FolderVisibility {
                account: account.name.clone(),
                ignored,
                hidden,
            });
        }
        Ok(())
    }

    pub(crate) fn reload_sidebar(&mut self) -> Result<(), Box<dyn Error>> {
        let account_names = self
            .config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .map(|account| account.name.clone())
            .collect::<Vec<_>>();
        let inputs = SidebarInputs { account_names, count_rules: self.rules.badge.clone() };
        let (folders, paints, tags, ranked) = collection_sidebar(&self.store, &inputs)?;
        self.sidebar.ranked = ranked;
        self.sidebar.folders.set_count_paints(&paints);
        self.set_folder_entries(folders);
        self.sidebar.tags.set_entries(&tags);
        Ok(())
    }

    pub(crate) fn set_folder_entries(&mut self, folders: SidebarFolders) {
        self.sidebar.counts = folders;
        // Counts read from the store predate every mark still queued for it.
        self.workers.mark.replay_shifts(&mut self.sidebar.counts);
        self.repaint_folder_entries();
    }

    pub(crate) fn repaint_folder_entries(&mut self) {
        // One list of separators for the whole pane: it names folder paths,
        // and the line is drawn above every row spelling one — in each
        // account that has such a folder, and among the filed folders.
        let separators = &self.config.ui.separators;
        let groups = self
            .sidebar.counts
            .accounts
            .iter()
            .filter_map(|(name, counts, entries)| {
                let account = self.config.accounts.iter().find(|account| account.name == *name)?;
                Some(TreeGroup {
                    key: format!("account:{name}"),
                    label: account.name.clone(),
                    counts: counts.clone(),
                    key_prefix: format!("folder:{name}:"),
                    entries: entries.clone(),
                    separators: separators.clone(),
                    ranked: self.sidebar.ranked.clone(),
                })
            })
            .collect::<Vec<_>>();
        // Only a `file` folder can be one a `file` action colors, and the
        // rows are few, so each is matched against the actions as it is
        // drawn up.
        let paints = self
            .sidebar.counts
            .filed
            .iter()
            .filter_map(|(path, _)| {
                let paint = crate::rules::rules_engine::folder_paint(&self.sidebar.paintings, path);
                (!paint.is_empty()).then(|| (path.clone(), paint))
            })
            .collect();
        let filed = widgets::tree::TreeLoose {
            key_prefix: FILED_KEY_PREFIX.to_string(),
            entries: self.sidebar.counts.filed.clone(),
            separators: separators.clone(),
            ranked: self.sidebar.ranked.clone(),
            paints,
        };
        self.sidebar.folders.set_grouped_entries(&groups, &filed);
    }

    /// Loads user-set address-book colors into the panes that paint senders.
    pub(crate) fn reload_address_colors(&mut self) -> Result<(), Box<dyn Error>> {
        let colors: std::collections::HashMap<String, draw::Color> = self
            .store
            .address_colors()?
            .into_iter()
            .filter_map(|(addr, hex)| Some((addr, widgets::parse_hex_color(&hex)?)))
            .collect();
        self.list.messages.address_colors = colors.clone();
        self.reader.body.address_colors = colors;
        Ok(())
    }

    /// Moves the sidebar selection onto the row the new view came from, so a
    /// jump made anywhere else — the `g` modal, a message's own folder —
    /// leaves the trees where walking there with the keys would have.
    pub(crate) fn select_sidebar_for_scope(&mut self, scope: &MessageScope) {
        let metrics = self.metrics();
        let path = match scope {
            MessageScope::Account { name } => format!("account:{name}"),
            MessageScope::Folder { account, path } => {
                format!("folder:{}:{path}", account.as_deref().unwrap_or_default())
            }
            MessageScope::Tag(tag) => {
                let rect = self.pane_rect(Pane::Tags);
                self.sidebar.tags.select_path(tag, rect, &metrics);
                return;
            }
            MessageScope::Recent | MessageScope::Query(_) => return,
        };
        let rect = self.pane_rect(Pane::Folders);
        if self.sidebar.folders.select_path(&path, rect, &metrics) {
            self.save_folder_state();
        }
    }

    pub(crate) fn apply_sidebar_result(&mut self, epoch: u64, sidebar: Result<SidebarData, String>) {
        // A delta landed while this was being read. Whether the numbers
        // include it depends on which side of the read the write fell, so
        // they are taken as they are and counted once more.
        if epoch != self.sidebar.count_epoch {
            self.queue_settled_read(true);
        }
        match sidebar {
            Ok((folders, paints, tags, ranked)) => {
                self.sidebar.ranked = ranked;
                self.sidebar.folders.set_count_paints(&paints);
                self.set_folder_entries(folders);
                self.sidebar.tags.set_entries(&tags);
            }
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_sidebar_refresh_failed(&error)),
        }
        // The stored mail just moved; the badge counts the same corpus.
        self.queue_badge();
        self.request_redraw();
    }

    /// Moves the sidebar counters by what a write changed. Returns false when
    /// the tree cannot take the delta and has to be counted again.
    pub(crate) fn apply_count_delta(&mut self, delta: &crate::rules::badge::CountDelta) -> bool {
        if delta.is_empty() {
            return true;
        }
        self.sidebar.count_epoch += 1;
        let fits = self.sidebar.counts.apply_delta(delta);
        self.repaint_folder_entries();
        // The Dock badge counts the same mail.
        self.queue_badge();
        fits
    }

    /// Hands the collection worker the `count` rules the folder tree is now
    /// numbered by and asks it to redraw the sidebar with them. Called when
    /// the rules file changes: the same edit that moves a mark on the icon
    /// can move — or remove — every number in the tree.
    pub(crate) fn queue_sidebar_counts(&mut self) {
        if self
            .workers.collection
            .send(CollectionCommand::SetCountRules(self.rules.badge.clone()))
            .is_err()
        {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_collection_worker_stopped());
        }
        // Marks measure what they move with the same rules.
        if self.workers.mark.send(MarkCommand::SetCountRules(self.rules.badge.clone())).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_sidebar_counts_not_refreshed("message mark worker stopped"));
        }
        if let Err(error) = self.refresh_current_collection() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_sidebar_counts_not_refreshed(&error));
        }
    }
}
