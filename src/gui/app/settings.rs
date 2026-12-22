use super::*;

/// The clock in the Folders title bar, and the thread that keeps it.
pub(crate) struct TitleClock {
    /// The format the Folders title bar's clock is written in, parsed from
    /// `[ui] clock_format`.
    pub(crate) format: Clock,
    /// The flag that stops the ticker thread, while one runs. A clock that
    /// is turned off clears it; turning one back on spawns a new thread
    /// with a flag of its own, so a thread on its way out cannot stop it.
    pub(crate) ticker: Option<Arc<AtomicBool>>,
}

impl App {
    /// Puts settings written outside the Settings pane into effect: the
    /// editor the `editor` key names, another program, or this window's own
    /// Cmd-S, whose write comes back through the watcher and is dropped
    /// here. What cannot be read is reported and left out, the rest
    /// applies; settings nothing can be read from leave the ones in force.
    pub(crate) fn apply_config_text(&mut self, text: String) -> Result<(), Box<dyn Error>> {
        if text == self.rules.applied.config {
            return Ok(());
        }
        let config = match Config::from_user_toml_lenient(&text) {
            Ok((config, errors)) => {
                if !errors.is_empty() {
                    crate::debug_log!("{}", crate::labels::diagnostics::settings_file_changed_disk_but_invalid(&errors));
                }
                config
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::settings_file_changed_disk_but_invalid(&error));
                return Ok(());
            }
        };
        self.rules.applied.config.clone_from(&text);
        self.follow_disk_edit(&EditedFile::Settings, &text, Vec::new());
        self.apply_config(config)
    }

    /// Puts the time in the Folders title bar and leaves a ticker running
    /// exactly while there is a clock to keep — none while `clock_format`
    /// is blank, so a window without a clock is woken by nothing.
    pub(crate) fn sync_clock(&mut self) {
        match (self.clock.format.is_set(), self.clock.ticker.is_some()) {
            (true, false) => self.clock.ticker = Some(spawn_clock_ticker(self.proxy.clone())),
            (false, true) => {
                if let Some(ticking) = self.clock.ticker.take() {
                    ticking.store(false, Ordering::Relaxed);
                }
            }
            _ => {}
        }
        self.sidebar.folders.set_badge(self.clock.format.label());
    }

    /// Puts a saved configuration into effect without a restart. Font size
    /// and scroll step are read live on every frame; font families and the
    /// theme reload here; image blocking reaches the body view; sidebar
    /// account names refresh. Account or polling changes restart the sync
    /// workers and hand the new account set to the mark and collection
    /// workers.
    pub(crate) fn apply_config(&mut self, config: Config) -> Result<(), Box<dyn Error>> {
        if config.ui.font.families != self.config.ui.font.families {
            match TextRenderer::load_with(&config.ui.font.families, platform::monospace_families()) {
                Ok(text) => self.text = text,
                Err(error) => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_configured_fonts_failed_load_keeping(&error));
                }
            }
        }
        if config.flags != self.config.flags {
            config.apply_flags();
        }
        if config.ui.theme != self.config.ui.theme {
            apply_theme(&config.ui.theme);
            if let Some(window) = &self.surface.window {
                platform::titlebar::tint(window);
            }
            for aux in self.aux.values() {
                platform::titlebar::tint(&aux.window);
            }
            // A rule's `red` was resolved to a triple when the file was
            // read, and the new theme spells it differently; the files are
            // read again so the names land on the new palette.
            match display_rules::load_display_rules_file() {
                Ok(rules) => self.apply_display_rules(rules),
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rules_not_reloaded(&error)),
            }
            match crate::rules::rules_engine::load_rules_file() {
                Ok(rules) => self.apply_rules_badge(&rules),
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_badge_rules_not_reloaded(&error)),
            }
        }
        if config.ui.clock_format != self.config.ui.clock_format {
            self.clock.format = Clock::new(&config.ui.clock_format);
            self.sync_clock();
        }
        self.list.messages.configure(&config.ui);
        self.reader.body.set_block_images(config.ui.block_images);
        let accounts_changed = config.accounts != self.config.accounts
            || config.general.poll_interval_secs != self.config.general.poll_interval_secs;
        if config.keyboard.altgr != self.config.keyboard.altgr {
            if let Some(window) = &self.surface.window {
                platform::set_option_as_alt(window, config.keyboard.altgr);
            }
            for aux in self.aux.values() {
                platform::set_option_as_alt(&aux.window, config.keyboard.altgr);
            }
        }
        if config.keys != self.config.keys {
            self.input.keymap = keys::Keymap::from_config(&config);
            self.install_menu();
        }
        self.config = config;
        // A reloaded file carries only what it declares; the pane's own
        // choices are read back onto the accounts before anything runs
        // with them.
        self.apply_folder_choices();
        let layout = layout_spec_for(&self.config, self.chosen_layout.as_deref());
        if *self.layout.spec() != layout {
            self.layout.set_spec(layout);
            self.save_layout_state();
        }
        if accounts_changed {
            self.restart_account_workers();
        }
        self.apply_folder_visibility()?;
        self.reload_sidebar()?;
        self.refresh_current_collection()?;
        self.request_redraw();
        for aux in self.aux.values() {
            aux.window.request_redraw();
        }
        Ok(())
    }

    /// Tells the sync lines which accounts already hold mail. Their passes
    /// are routine, and an empty list under one of them is empty because of
    /// the folder or the query, not because mail is still coming down.
    pub(crate) fn note_established_accounts(&mut self) {
        match self.store.accounts_with_messages() {
            Ok(accounts) => self.list.messages.sync.mark_established(&accounts),
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_stored_accounts(&error));
            }
        }
    }

    /// Retires the running sync workers (they exit at their next checkpoint;
    /// one blocked in IDLE/push may linger up to a poll interval with its
    /// events ignored) and spawns a fresh set from the current config. The
    /// mark and collection workers keep running and receive the new accounts
    /// over their channels.
    pub(crate) fn restart_account_workers(&mut self) {
        self.sync_epoch.fetch_add(1, Ordering::Relaxed);
        start_sync_workers(&self.config, self.proxy.clone(), &self.sync_epoch);

        let synced_accounts = self
            .config
            .accounts
            .iter()
            .filter(|account| {
                account.enabled && pushes_to_server(account.incoming.protocol)
            })
            .cloned()
            .collect();
        if self.workers.mark.send(MarkCommand::SetAccounts(synced_accounts)).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_mark_worker_stopped());
        }

        let account_names: Vec<String> = self
            .config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .map(|account| account.name.clone())
            .collect();
        // An account the settings dropped would otherwise leave its last
        // stage — including a failure — on screen forever.
        self.list.messages.sync.retain_accounts(&account_names);
        // An account the settings just added holds nothing yet, and its
        // first pass is what the reader is waiting on.
        self.note_established_accounts();
        if self.workers.collection.send(CollectionCommand::SetAccounts(account_names)).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_collection_worker_stopped());
        }
        // A letter held back by the account it goes through may go now.
        let _ = self.workers.outbox.send(crate::sync::outbox::Command::Accounts(self.config.accounts.clone()));
    }
}
