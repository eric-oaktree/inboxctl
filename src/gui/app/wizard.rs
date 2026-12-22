use super::*;

impl App {
    pub(crate) fn open_connection_wizard(&mut self) {
        if self.sheets.wizard.is_none() {
            self.sheets.wizard = Some(Wizard::over(&self.config.accounts));
        }
        self.request_redraw();
    }

    /// One press while the wizard is up.
    pub(crate) fn wizard_key(&mut self, press: &KeyPress<'_>) -> Result<(), Box<dyn Error>> {
        let Some(wizard) = self.sheets.wizard.as_mut() else { return Ok(()) };
        let action = wizard.key(press);
        self.take_wizard_action(action);
        Ok(())
    }

    /// What the wizard asked for, however it was asked: a press or a click
    /// reaches the same three answers.
    pub(crate) fn take_wizard_action(&mut self, action: WizardAction) {
        match action {
            WizardAction::Discover(address) => {
                self.start_wizard_lookup(address);
                self.request_redraw();
            }
            // The provider's own page, in the reader's browser: the
            // password these servers take is issued there and nowhere the
            // window can reach.
            WizardAction::OpenGuide(url) => platform::open_external(&url),
            WizardAction::Test(draft) => {
                if let Err(error) = self.start_wizard_probe(&draft)
                    && let Some(wizard) = self.sheets.wizard.as_mut()
                {
                    wizard.probe_finished(Err(error.to_string()));
                }
                self.request_redraw();
            }
            WizardAction::Finish(draft) => {
                match self.save_wizard_account(&draft) {
                    Ok(()) => self.sheets.wizard = None,
                    // The wizard stays up over what stopped the save, so
                    // the settings are still there to correct.
                    Err(error) => {
                        if let Some(wizard) = self.sheets.wizard.as_mut() {
                            wizard.report(error.to_string());
                        }
                    }
                }
                self.request_redraw();
            }
            WizardAction::Cancel => {
                self.sheets.wizard = None;
                self.request_redraw();
            }
            WizardAction::Changed => self.request_redraw(),
            WizardAction::Pass => {}
        }
    }

    /// Adds the account the wizard collected to the settings file and puts
    /// it into effect: the block is appended, the whole file is read the
    /// way a startup reads it (so a block that does not add up is refused
    /// before anything is written), and the two passwords go to the
    /// credential cache under the servers they log into.
    pub(crate) fn save_wizard_account(&mut self, draft: &Draft) -> Result<(), Box<dyn Error>> {
        let (text, config) = self.wizard_settings_text(draft)?;
        let account = config
            .accounts
            .get(draft.replaces.unwrap_or(config.accounts.len() - 1))
            .ok_or(lb::ACCOUNT_MISSING_AFTER_WRITE)?;
        store_wizard_passwords(account, draft);
        config::save_user_config(&text)?;
        self.rules.applied.config.clone_from(&text);
        self.apply_config(config)
    }

    /// The settings file as it would be with the wizard's account in it,
    /// and the configuration it reads as. An account being edited has its
    /// own block rewritten; a new one is appended. Nothing is written to
    /// disk here, so a file that does not add up is refused before it
    /// replaces the one that works.
    pub(crate) fn wizard_settings_text(&self, draft: &Draft) -> Result<(String, Config), Box<dyn Error>> {
        let path = config::user_config_path()?;
        let existing = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err.into()),
        };
        let text = match draft.replaces {
            Some(index) => config::replace_account_block(&existing, index, &draft.toml)
                .ok_or(lb::ACCOUNT_NO_LONGER_IN_SETTINGS)?,
            None => {
                let mut text = existing;
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&draft.toml);
                text
            }
        };
        let config = Config::from_user_toml(&text)?;
        Ok((text, config))
    }

    /// Asks both of the account's servers whether they answer, on a thread
    /// of its own so the window keeps drawing while the sockets wait.
    ///
    /// The passwords go into the credential cache first, because that is
    /// where the clients read them from; a test that fails leaves a wrong
    /// password there, and the next test or save writes over it.
    pub(crate) fn start_wizard_probe(&mut self, draft: &Draft) -> Result<(), Box<dyn Error>> {
        let (_, config) = self.wizard_settings_text(draft)?;
        let account = config
            .accounts
            .get(draft.replaces.unwrap_or(config.accounts.len() - 1))
            .ok_or(lb::ACCOUNT_MISSING_AFTER_WRITE)?
            .clone();
        store_wizard_passwords(&account, draft);
        if let Some(wizard) = self.sheets.wizard.as_mut() {
            wizard.probe_running(lb::TESTING_CONNECTIONS);
        }
        let proxy = self.proxy.clone();
        std::thread::Builder::new().name("wizard-probe".into()).spawn(move || {
            let outcome = crate::protocol::connection_check::check(&account);
            let _ = proxy.send_event(UserEvent::WizardProbed(outcome));
        })?;
        Ok(())
    }

    /// Looks the address's servers up, on a thread of its own so the
    /// wizard keeps taking keys while the sources are asked.
    ///
    /// Nothing here is reported as a failure: the rows already hold the
    /// preset or the `imap.`/`smtp.` guess, and a lookup that answers
    /// nothing leaves them there.
    pub(crate) fn start_wizard_lookup(&mut self, address: String) {
        let proxy = self.proxy.clone();
        let asked = address.clone();
        let spawned = std::thread::Builder::new().name("wizard-autoconfig".into()).spawn(
            move || {
                let found = autoconfig::discover(&address).ok().map(Box::new);
                let _ = proxy.send_event(UserEvent::WizardDiscovered { address, found });
            },
        );
        if let Err(error) = spawned {
            crate::debug_log!("{}", crate::labels::diagnostics::cannot_look_server_settings_up(&error));
            if let Some(wizard) = self.sheets.wizard.as_mut() {
                wizard.discovery_finished(&asked, None);
            }
        }
    }
}

/// Puts the wizard's two passwords in the credential cache, under the
/// servers that log in with them. An empty one is a field nobody typed in,
/// which on an edited account means the stored password stands.
pub(crate) fn store_wizard_passwords(account: &crate::content::email::Account, draft: &Draft) {
    for (server, password) in [
        (&account.incoming, &draft.incoming_password),
        (&account.outgoing, &draft.outgoing_password),
    ] {
        if password.is_empty() {
            continue;
        }
        if let Err(error) = server.store_password(password) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_password_not_stored(&error));
        }
    }
}
