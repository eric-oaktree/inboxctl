use super::*;

impl App {
    /// Escape in a composer in the pane: the message in it is the only
    /// copy, so the press puts the question up — save the draft, discard
    /// it, or leave it where it is — rather than throwing it away. A
    /// close asked for with the question already up is taken as meant,
    /// which keeps a question the writer does not want from making the
    /// composer unclosable, and a form with nothing written in it closes
    /// without a question, having nothing to lose.
    pub(crate) fn close_pane_composer(&mut self) {
        let Some(composer) = &mut self.reader.compose else { return };
        let body = composer.editor.text();
        if composer.state.close_requested(&body) {
            self.close_composer(ComposerAt::Pane);
        }
        self.request_redraw();
    }

    pub(crate) fn open_compose_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        self.open_composer(event_loop, None, None)
    }

    /// The composer for `? B`: addressed to the maintainers, with what
    /// this copy knows about itself under a rule at the bottom of the
    /// body, and the cursor at the top where the report goes.
    pub(crate) fn open_bug_report_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        let facts = self.bug_report_facts();
        let draft = reply::Draft {
            to: crate::bug_report::ADDRESS.to_string(),
            subject: crate::bug_report::SUBJECT.to_string(),
            body: crate::bug_report::body(&facts),
            ..reply::Draft::default()
        };
        self.open_composer(event_loop, Some(draft), None)
    }

    /// Counts and settings, never contents: nothing here names an
    /// account, a folder, a rule or a message.
    pub(crate) fn bug_report_facts(&self) -> crate::bug_report::Facts {
        let error = |error: Box<dyn Error>| error.to_string();
        let accounts = &self.config.accounts;
        let mut protocols: Vec<(String, usize)> = Vec::new();
        for account in accounts {
            let name = account.incoming.protocol.as_str();
            match protocols.iter_mut().find(|(protocol, _)| protocol == name) {
                Some((_, count)) => *count += 1,
                None => protocols.push((name.to_string(), 1)),
            }
        }
        crate::bug_report::Facts {
            version: crate::version::VERSION.to_string(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            os_version: platform::os_version(),
            accounts: accounts.len(),
            accounts_enabled: accounts.iter().filter(|account| account.enabled).count(),
            protocols,
            identities: accounts.iter().map(|account| account.identities.len()).sum(),
            messages: self.store.message_count().map_err(error),
            folders: self.store.folders_with_counts().map(|folders| folders.len()).map_err(error),
            tags: self.store.tags_with_counts().map(|tags| tags.len()).map_err(error),
            store_bytes: std::fs::metadata(EmailStore::default_path()).ok().map(|meta| meta.len()),
            message_rules: crate::rules::rules_engine::load_rules_file()
                .map(|rules| rules.rules.len())
                .map_err(error),
            display_rules: self.rules.rewrites.rules.len(),
            address_lists: crate::rules::addresslists::names_on_disk().len(),
            keymap: if self.input.keymap == keys::Keymap::default() { "default" } else { "custom" }.to_string(),
            editor: self.config.general.editor.clone(),
            offline: crate::sync::offline(),
        }
    }

    /// The composer for `n r`, `n R` and `n f`: the message on screen,
    /// quoted. With no message open there is nothing to answer, so the
    /// keys do nothing rather than opening an empty composer that only
    /// looks like a reply.
    pub(crate) fn open_reply_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        kind: ReplyKind,
    ) -> Result<(), Box<dyn Error>> {
        let Some(message) = self.reader.body.message.as_ref() else {
            return Ok(());
        };
        let selection = self.quoted_selection();
        let reading = self.reading_format();
        // The identity is settled first: its reply line is what the quote
        // opens with, and its reply position the side the writing goes on.
        let identity = self.opening_identity(Some(message));
        let reply_line = identity.as_ref().and_then(|identity| identity.reply_line.as_deref());
        let position = identity.as_ref().map(|identity| identity.reply_position).unwrap_or_default();
        let copy_self = identity
            .as_ref()
            .filter(|identity| identity.reply_all_include_self)
            .map(|identity| crate::gui::compose::mailbox_string(&identity.from));
        let draft = reply::draft(
            kind,
            message,
            selection.as_ref(),
            reading,
            &self.own_addresses(),
            reply_line,
            position,
            copy_self.as_deref(),
        );
        self.open_composer(event_loop, Some(draft), identity)
    }

    /// The identity a composer opens on, by the `use_identity` of the
    /// account it is written from: the one `answered` was synchronized
    /// into, or the first enabled account with an identity.
    pub(crate) fn opening_identity(&self, answered: Option<&crate::store::ShownMessage>) -> Option<crate::content::email::Identity> {
        let sending = || {
            self.config.accounts.iter().filter(|account| account.enabled && !account.identities.is_empty())
        };
        let account = answered
            .and_then(|message| sending().find(|account| account.name == message.account))
            .or_else(|| sending().next())?;
        let addressed: Option<Vec<String>> = answered.map(|message| {
            [&message.to_addrs, &message.cc_addrs]
                .into_iter()
                .flat_map(|raw| crate::store::parse_address_list(raw))
                .map(|(_, address)| address)
                .collect()
        });
        // An unreadable state file is reported where the composer reads
        // its layout; here it only means nothing was sent as yet.
        let last = layout_state::load_compose().ok().and_then(|state| state.identities.get(&account.name).cloned());
        account.opening_identity(addressed.as_deref(), last.as_deref()).cloned()
    }

    /// Writes down that `identity` was chosen in a composer or sent a
    /// message, for the account that holds it: what `use_identity =
    /// "last"` and `"reply-or-last"` open on next.
    pub(crate) fn remember_identity(&self, identity: &crate::content::email::Identity) {
        let holds = |account: &&Account| {
            account.identities.iter().any(|held| held.name == identity.name && held.from.address == identity.from.address)
        };
        let Some(account) = self.config.accounts.iter().find(holds) else { return };
        let mut state = layout_state::load_compose().unwrap_or_default();
        if state.identities.get(&account.name) == Some(&identity.name) {
            return;
        }
        state.identities.insert(account.name.clone(), identity.name.clone());
        if let Err(error) = layout_state::save_compose(&state) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_composer_s(&error));
        }
    }

    /// The composer for `n e`: the open message, back in the form it was
    /// written in. Only a draft opens this way, a message written here or
    /// synced from the server's drafts folder, never one somebody sent.
    /// `n r` answers everything else.
    ///
    /// What comes back is what the draft was saved as: its recipients,
    /// its subject, the Markdown of its body and the files it carries,
    /// bytes and all. Saving again writes over the row this came from, so
    /// one draft stays one row.
    ///
    /// `n E` passes `template`: the draft opens the same way, and a save
    /// writes a new row and a send leaves this one, so it can be used again.
    /// A message sent from one of the reader's identities opens the same
    /// way, from that identity, to be sent again.
    pub(crate) fn open_draft_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        template: bool,
    ) -> Result<(), Box<dyn Error>> {
        let Some(message) = self.reader.body.message.as_ref() else {
            return Ok(());
        };
        let sent_as = match message.draft || !template {
            true => None,
            false => reply::sent_as(&self.config.accounts, message).cloned(),
        };
        if !message.draft && sent_as.is_none() {
            return Ok(());
        }
        let id = message.id;
        // The store keeps the names and sizes of the attached files in
        // rows of their own and their bytes inside the raw message; a
        // draft going back into the composer needs both, so it can be
        // saved again and sent carrying what it was carrying.
        let payloads = self.store.attachment_payloads(id).unwrap_or_else(|error| {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_draft_s(&error));
            Vec::new()
        });
        let message = self.reader.body.message.as_ref().expect("checked above");
        let attachments = message
            .attachments
            .iter()
            .map(|file| {
                match payloads.iter().find(|held| held.file_name == file.file_name) {
                    Some(held) => compose::Attachment::held(
                        file.file_name.clone(),
                        held.content.clone(),
                        false,
                    ),
                    None => compose::Attachment::listed(file.clone()),
                }
            })
            .collect();
        let draft = reply::Draft {
            to: message.to_addrs.clone(),
            cc: message.cc_addrs.clone(),
            subject: message.subject.clone(),
            body: message.body_text.clone().unwrap_or_default(),
            in_reply_to: message.in_reply_to.clone(),
            references: message.references.clone(),
            attachments,
            editing: Some(id),
            template,
            quote: self.draft_quote(id),
            attribution: None,
            reply_position: Default::default(),
            // An edited draft goes back to the drafts waiting to be sent.
            folder: message
                .imap_folder
                .clone()
                .filter(|folder| !template && folder == crate::sync::mcp_send::FOLDER),
        };
        self.open_composer(event_loop, Some(draft), sent_as)
    }

    /// What a saved draft says its quoted original is made of, from the
    /// header [`mime::QUOTE_HEADER`] its own save wrote. A draft from
    /// before that header, or one whose raw copy is gone, is read the way
    /// a message with no quote is.
    ///
    /// [`mime::QUOTE_HEADER`]: crate::content::mime::QUOTE_HEADER
    pub(crate) fn draft_quote(&self, id: i64) -> markdown::Quote {
        let source = self.store.message_source(id).unwrap_or_default().unwrap_or_default();
        let literal = source
            .split("\n\n")
            .next()
            .unwrap_or_default()
            .lines()
            .any(|line| {
                line.split_once(':').is_some_and(|(name, value)| {
                    name.eq_ignore_ascii_case(crate::content::mime::QUOTE_HEADER)
                        && value.trim().eq_ignore_ascii_case("literal")
                })
            });
        if literal { markdown::Quote::Literal } else { markdown::Quote::Markdown }
    }

    /// What the reader had selected in the Body pane: the HTML of the
    /// selected range when the message is being read as HTML, the selected
    /// text when it is being read as text. `None` quotes the whole body.
    pub(crate) fn quoted_selection(&self) -> Option<reply::Selection> {
        if self.reader.body.html_active() {
            return self
                .reader.html.view
                .as_ref()
                .and_then(|view| view.selection_html())
                .map(reply::Selection::Html);
        }
        self.reader.body.selection_text().map(reply::Selection::Text)
    }

    /// Which body the Body pane is showing — what a reply with nothing
    /// selected quotes.
    pub(crate) fn reading_format(&self) -> reply::Reading {
        if self.reader.body.html_active() { reply::Reading::Html } else { reply::Reading::Text }
    }

    /// Every address the reader sends from — what a reply-all leaves off
    /// the recipients.
    pub(crate) fn own_addresses(&self) -> Vec<String> {
        self.config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .flat_map(|account| account.identities.iter())
            .map(|identity| identity.from.address.0.clone())
            .collect()
    }

    /// Credits an address the user took from a suggestion list. This is
    /// the only use record the user writes themselves — reaping harvests
    /// the rest from the mail — and it is what puts an address they keep
    /// choosing at the top of the list rather than partway down it. A
    /// choice that cannot be written costs a little ranking, never the
    /// composer, so the failure is logged and dropped.
    pub(crate) fn note_address_pick(&mut self, addr: &str, name: Option<&str>) {
        let _ = self.workers.store_write.send(StoreWrite::AddressPick {
            addr: addr.to_string(),
            name: name.map(str::to_string),
            at: unix_now(),
        });
    }

    /// Opens a composer, empty or holding a draft, wherever
    /// `compose_mail` says messages are written. `identity` is the one it
    /// opens on; `None` leaves that to the first sending account.
    pub(crate) fn open_composer(
        &mut self,
        event_loop: &ActiveEventLoop,
        draft: Option<reply::Draft>,
        identity: Option<crate::content::email::Identity>,
    ) -> Result<(), Box<dyn Error>> {
        match self.config.ui.compose_mail {
            config::ComposeMail::Window => self.open_composer_window(event_loop, draft, identity),
            config::ComposeMail::Pane => {
                self.open_composer_pane(draft, identity);
                Ok(())
            }
        }
    }

    /// A composer in a window of its own.
    pub(crate) fn open_composer_window(
        &mut self,
        event_loop: &ActiveEventLoop,
        draft: Option<reply::Draft>,
        identity: Option<crate::content::email::Identity>,
    ) -> Result<(), Box<dyn Error>> {
        let body = draft.as_ref().map(|draft| draft.body.clone()).unwrap_or_default();
        let editor = EditorView::new(String::new(), &body).with_bindings(&self.config.editor_choice()).frameless();
        let id = self.open_aux(event_loop, AuxKind::Compose, lb::WINDOW_NEW_MESSAGE, editor)?;
        let aux = self.aux.get_mut(&id).expect("just inserted");
        let mut preview = webview::HtmlView::new(&aux.window);
        // Its pages are one document a keystroke apart, so a recording
        // draws the last picture while the next one is being made.
        if let Some(view) = &mut preview {
            view.keep_still_across_loads();
        }
        let mut compose = self.new_composer(preview, identity);
        if let Some(draft) = draft {
            compose.apply(draft);
        }
        let aux = self.aux.get_mut(&id).expect("just inserted");
        aux.compose = Some(compose);
        // The opening identity's signature goes under the body the draft
        // brought, so a reply is quoted above it the way it was written.
        aux.take_identity_signature();
        if let Some(compose) = &aux.compose {
            compose::place_reply_cursor(compose, &mut aux.editor);
        }
        // The form opens with the focus on the body whenever the message
        // already has a recipient, and the child editor follows it there.
        self.follow_composer_focus(ComposerAt::Window(id));
        Ok(())
    }

    /// A composer in the message pane. The pane holds one message at a
    /// time, so asking for another while one is being written leaves the
    /// one already there — a second composer would have nowhere to go and
    /// would take the first one's only copy with it.
    pub(crate) fn open_composer_pane(&mut self, draft: Option<reply::Draft>, identity: Option<crate::content::email::Identity>) {
        if self.reader.compose.is_some() {
            return;
        }
        let body = draft.as_ref().map(|draft| draft.body.clone()).unwrap_or_default();
        let mut editor = EditorView::new(String::new(), &body).with_bindings(&self.config.editor_choice()).frameless();
        let mut preview = self.surface.window.as_ref().and_then(webview::HtmlView::new);
        if let Some(view) = &mut preview {
            view.keep_still_across_loads();
        }
        let mut state = self.new_composer(preview, identity);
        if let Some(draft) = draft {
            state.apply(draft);
        }
        // The opening identity's signature goes under the body the draft
        // brought, so a reply is quoted above it the way it was written.
        compose::take_identity_signature(&mut state, &mut editor);
        compose::place_reply_cursor(&state, &mut editor);
        // The message under the composer keeps its place; the pane it was
        // read in is the composer's until the message written in it is
        // sent, saved or discarded.
        self.record_body_scroll();
        self.reader.compose = Some(PaneComposer { state, editor });
        // The form opens with the focus on the body whenever the message
        // already has a recipient, and the child editor follows it there.
        self.follow_composer_focus(ComposerAt::Pane);
        self.request_redraw();
    }

    /// The form a composer opens with, wherever it is drawn: the sending
    /// identity, the folder a draft goes to, the addresses the recipient
    /// fields complete against, and the split the last composer was left
    /// at.
    pub(crate) fn new_composer(
        &self,
        preview: Option<webview::HtmlView>,
        identity: Option<crate::content::email::Identity>,
    ) -> ComposeState {
        let identity = identity.or_else(|| self.opening_identity(None));
        let enabled = || self.config.accounts.iter().filter(|account| account.enabled);
        let sender = enabled()
            .find(|account| identity.as_ref().is_some_and(|identity| account.identities.contains(identity)))
            .or_else(|| enabled().find(|account| !account.identities.is_empty()));
        let from = identity
            .as_ref()
            .map(|identity| compose::mailbox_string(&identity.from))
            .unwrap_or_default();
        // Every enabled account's identities complete the From field, so
        // the reader can send the message from another account by naming
        // that identity rather than by closing this composer.
        let identities: Vec<_> = self
            .config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .flat_map(|account| account.identities.iter().cloned())
            .collect();
        // The Send row opens on the sending account's own drafts folder
        // where the sync has found one, and on the conventional name where
        // it has not.
        let drafts = sender
            .and_then(|account| self.store.drafts_folder(&account.name).ok().flatten())
            .map(|folder| format!("/{}", folder.trim_start_matches('/')))
            .unwrap_or_else(|| compose::DEFAULT_DRAFTS_FOLDER.to_string());
        // The address book is reaped after every sync, so reading it as
        // the composer opens is what this composer will complete against
        // for as long as it is up — including the moment its frecencies
        // are read from, which is why they are figured here rather than
        // per keystroke.
        let now = unix_now();
        let book = self
            .store
            .address_suggestions()
            .unwrap_or_else(|error| {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_address_book(&error));
                Vec::new()
            })
            .into_iter()
            .map(|entry| {
                let use_record = UseRecord {
                    seen_count: entry.seen_count,
                    last_seen: entry.last_seen,
                    picked_count: entry.picked_count,
                    last_picked: entry.last_picked,
                };
                Candidate::new(entry.label, entry.addr, use_record, now)
            })
            .collect();
        let mut compose = ComposeState::new(from, drafts, book, identities, preview);
        compose.closing.on_send = self.config.ui.confirm_send;
        compose.closing.on_discard = self.config.ui.confirm_discard;
        match layout_state::load_compose() {
            Ok(state) => {
                if let Some(split) = state.split {
                    compose.set_split(split);
                }
                if let Some(format) = state.format {
                    compose.set_format(format);
                }
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_composer_s(&error));
            }
        }
        compose
    }

    /// Acts on what a composer asked of the window after a key or a click:
    /// an address picked from completion is remembered, a chosen identity
    /// becomes the one the next composer opens on, and a finished letter
    /// is sent, saved or dropped. Answers whether the composer finished.
    pub(crate) fn composer_answered(
        &mut self,
        at: ComposerAt,
        picked: Option<String>,
        identity: Option<crate::content::email::Identity>,
        finished: Option<compose::ComposeAction>,
    ) -> bool {
        if let Some(addr) = picked {
            self.note_address_pick(&addr, None);
        }
        if let Some(identity) = identity {
            self.remember_identity(&identity);
            // The new signature went into the pane's copy of the body. A
            // child editor still holding the old buffer would draw it back
            // over the signature, so it ends here; the next visit to the
            // body starts one on the text as it now stands.
            if self.composer_holds(at) {
                self.stop_composer_backend();
            }
        }
        match finished {
            Some(action) => {
                self.finish_compose(at, action);
                true
            }
            None => false,
        }
    }

    /// Carries out what the composer was told to do with its message.
    /// Send hands it to the account's outgoing server and keeps the
    /// composer up until that is settled; Save Draft writes the message
    /// into the store and keeps it up when that fails, since the form
    /// holds the only copy; Discard is done the moment it is asked for.
    /// The composer goes as soon as the message is somewhere else.
    pub(crate) fn finish_compose(&mut self, at: ComposerAt, action: compose::ComposeAction) {
        // Whatever becomes of the message, nothing is left holding it.
        if self.composer_holds(at) {
            self.stop_composer_backend();
        }
        match action {
            compose::ComposeAction::Send => {
                self.submit_compose(at);
                return;
            }
            compose::ComposeAction::SaveDraft => {
                // The write happens on another thread. The composer holds
                // the only copy of the message until it lands, so it stays
                // up here and is closed by `draft_saved`.
                self.save_draft(at);
                self.redraw_composer(at);
                return;
            }
            compose::ComposeAction::Discard => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_message_discarded())
            }
        }
        self.close_composer(at);
    }

    /// Takes down the composer at `at`, wherever it was written.
    pub(crate) fn close_composer(&mut self, at: ComposerAt) {
        // The child editor goes with the composer it was writing. Left
        // running it has nothing to write into, and the press path would
        // keep guarding a composer that is no longer there.
        if self.composer_holds(at) {
            self.stop_composer_backend();
        }
        match at {
            ComposerAt::Window(window_id) => {
                if let Some(aux) = self.aux.remove(&window_id) {
                    Self::save_aux_geometry(&aux);
                }
            }
            ComposerAt::Pane => {
                self.reader.compose = None;
                self.request_redraw();
            }
        }
    }

    /// `stash_draft`: sets the message being written in the pane aside,
    /// whole, and gives the pane and the keyboard back to the window; with
    /// the pane free, brings the one set aside back. With one open and one
    /// aside they trade places. False when there was nothing to move, or
    /// the open one is waiting on an answer addressed to the pane.
    pub(crate) fn toggle_stash(&mut self) -> bool {
        let reader = &self.reader;
        if reader.compose.is_none() && reader.stashed.is_none() {
            return false;
        }
        if reader.compose.as_ref().is_some_and(|composer| composer.state.in_flight()) {
            return false;
        }
        // The child editor writes into the composer it was started for;
        // its text stays in the body, and the one coming back starts its
        // own below.
        if self.composer_holds(ComposerAt::Pane) {
            self.stop_composer_backend();
        }
        match &mut self.reader.compose {
            Some(composer) => composer.state.hide_preview(),
            None => self.record_body_scroll(),
        }
        swap_stash(&mut self.reader.compose, &mut self.reader.stashed);
        self.follow_composer_focus(ComposerAt::Pane);
        self.request_redraw();
        true
    }

    /// Where the pill for a message set aside is drawn and clicked: in
    /// the message list's title bar, beside its count. `None` with nothing
    /// set aside, or no list on screen to carry it.
    pub(crate) fn stash_pill_rect(&self) -> Option<draw::Rect> {
        self.reader.stashed.as_ref()?;
        let list = self.frame().rect_of_pane(Pane::MessageList)?;
        let metrics = self.metrics();
        let mut taken = self.list.messages.badge_width(&metrics, &self.text);
        if self.send_drafts_shown() {
            taken += crate::gui::widgets::pill::reserve(crate::labels::mcp_send::SEND_DRAFTS, &metrics, &self.text);
        }
        Some(crate::gui::widgets::pill::pill_rect(list, taken, lb::MESSAGE_STASHED, &metrics, &self.text))
    }

    /// Whether the list is on the MCP Send folder, which puts the Send
    /// Drafts button in its title bar.
    pub(crate) fn send_drafts_shown(&self) -> bool {
        self.list.scope.shows_folder(crate::sync::mcp_send::FOLDER)
    }

    /// Where the Send Drafts button is drawn and clicked: beside the count.
    pub(crate) fn send_drafts_rect(&self) -> Option<draw::Rect> {
        if !self.send_drafts_shown() {
            return None;
        }
        let list = self.frame().rect_of_pane(Pane::MessageList)?;
        let metrics = self.metrics();
        let badge_width = self.list.messages.badge_width(&metrics, &self.text);
        let label = crate::labels::mcp_send::SEND_DRAFTS;
        Some(crate::gui::widgets::pill::pill_rect(list, badge_width, label, &metrics, &self.text))
    }

    /// Sends every draft in MCP Send, the ones a filter keeps off the list
    /// too. A draft whose deletion is still on its way to the store is
    /// gone from the list already, and is not sent.
    pub(crate) fn send_mcp_drafts(&mut self) -> Result<(), Box<dyn Error>> {
        let mut rows = self.store.list_folder(crate::sync::mcp_send::FOLDER, u32::MAX)?;
        self.workers.mark.replay_paint(&mut rows);
        if self.list.search.input.is_some() {
            self.cancel_search()?;
        }
        let _ = self.workers.store_write.send(StoreWrite::SendMcpDrafts {
            ids: rows.iter().map(|row| row.id).collect(),
            accounts: self.config.accounts.clone(),
        });
        Ok(())
    }

    /// The store's answer to Send Drafts. What could not be sent is still
    /// in the folder, and the reader is told why.
    pub(crate) fn mcp_drafts_queued(&mut self, outcome: Result<crate::sync::mcp_send::Queued, String>) {
        use crate::labels::mcp_send as text;
        let failure = match outcome {
            Ok(queued) => {
                crate::debug_log!(
                    "{}",
                    crate::labels::diagnostics::mcp_drafts_queued(queued.letters, queued.refused.len())
                );
                if queued.letters > 0 {
                    let _ = self.workers.outbox.send(crate::sync::outbox::Command::Wake);
                }
                queued
                    .refused
                    .first()
                    .map(|(subject, reason)| text::not_sent(subject, reason, queued.refused.len() - 1))
            }
            Err(error) => Some(text::not_queued(error)),
        };
        if let Some(failure) = failure {
            crate::debug_log!("{failure}");
            self.sheets.message_box = Some(MessageBox::new(&failure, lb::ANSWER_OK));
            self.capture_html_still();
        }
        if let Err(error) = self.refresh_current_collection() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_refresh_after_sending(&error));
        }
        self.request_redraw();
    }

    /// Hands what the composer holds to the store-write worker, to be
    /// written as a draft in the folder the Send row names. The composer
    /// stays up until [`Self::draft_saved`] hears how it went: the form
    /// holds the only copy of the message.
    ///
    /// An address the composer cannot send from is caught here rather than
    /// on the worker — it is the form's own problem, and there is nothing
    /// to write until it is fixed.
    ///
    /// The draft is the store's own: there is no IMAP append yet, so it
    /// carries no server identity and the folder's next sync leaves it
    /// alone. A draft opened for editing is written over.
    pub(crate) fn save_draft(&mut self, at: ComposerAt) {
        let Some((compose, editor)) = self.composer_at(at) else { return };
        let letter = compose.letter(&editor.text());
        let folder = compose.draft_folder().to_string();
        let editing = compose.editing();
        let account = match self.draft_account(&letter) {
            Ok(account) => account,
            Err(reason) => {
                if let Some((compose, _)) = self.composer_at(at) {
                    compose.save_failed(&reason);
                }
                return;
            }
        };
        let raw = letter.render_draft();
        let _ = self.workers.store_write.send(StoreWrite::SaveDraft {
            at,
            account,
            folder,
            raw,
            editing,
        });
        if let Some((compose, _)) = self.composer_at(at) {
            compose.begin_save();
        }
    }

    /// What the store-write worker leaves for a draft. A draft that landed
    /// takes its composer down and is shown where it went; one that did not
    /// leaves the composer up, holding the message, behind the reason.
    pub(crate) fn draft_saved(&mut self, at: ComposerAt, folder: &str, error: Option<String>) {
        match error {
            None => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_draft_saved(folder));
                self.close_composer(at);
                if let Err(error) = self.refresh_current_collection() {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_show_saved_draft(&error));
                }
            }
            Some(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_draft_not_saved(&error));
                if let Some((compose, _)) = self.composer_at(at) {
                    compose.save_failed(&format!("{error}."));
                }
                self.redraw_composer(at);
            }
        }
    }

    /// The account a draft belongs to: the one its From address sends
    /// through, the same account the message would go out over.
    pub(crate) fn draft_account(&self, letter: &crate::content::mime::Letter) -> Result<String, String> {
        let sender = letter
            .sender_address()
            .ok_or_else(|| lb::FROM_NEEDS_AN_ADDRESS.to_string())?;
        self.config
            .accounts
            .iter()
            .filter(|account| account.enabled)
            .find(|account| account.sends_as(&sender))
            .map(|account| account.name.clone())
            .ok_or_else(|| lb::no_account_sends_as(&sender))
    }

    /// The composer and the body under it, wherever it is; `None` when the
    /// one being addressed has already gone.
    pub(crate) fn composer_at(&mut self, at: ComposerAt) -> Option<(&mut ComposeState, &mut EditorView)> {
        match at {
            ComposerAt::Window(window_id) => {
                let aux = self.aux.get_mut(&window_id)?;
                Some((aux.compose.as_mut()?, &mut aux.editor))
            }
            ComposerAt::Pane => {
                let composer = self.reader.compose.as_mut()?;
                Some((&mut composer.state, &mut composer.editor))
            }
        }
    }

    /// Whether a composer is open at `at`, without borrowing it.
    #[cfg(feature = "external-editors")]
    pub(crate) fn composer_open(&self, at: ComposerAt) -> bool {
        match at {
            ComposerAt::Window(window_id) => {
                self.aux.get(&window_id).is_some_and(|aux| aux.compose.is_some())
            }
            ComposerAt::Pane => self.reader.compose.is_some(),
        }
    }

    /// Whether there is a composer at `at` and its child editor is the
    /// one running.
    ///
    /// The press path measures against the composer's own rect, which is
    /// nowhere once the composer is gone. A backend that outlived its
    /// composer must not answer true here: it would put a guard around a
    /// rect containing no point, and every click in the window would land
    /// inside it.
    pub(crate) fn composer_holds(&self, at: ComposerAt) -> bool {
        #[cfg(feature = "external-editors")]
        {
            let backend_at = self.reader.editors.composer_backend.as_ref().map(|running| running.at);
            backend_holds(self.composer_open(at), backend_at, at)
        }
        #[cfg(not(feature = "external-editors"))]
        {
            let _ = at;
            false
        }
    }

    /// Asks the composer's window — or the main window, for one in the
    /// pane — for a frame.
    pub(crate) fn redraw_composer(&self, at: ComposerAt) {
        match at {
            ComposerAt::Window(window_id) => {
                if let Some(aux) = self.aux.get(&window_id) {
                    aux.window.request_redraw();
                }
            }
            ComposerAt::Pane => self.request_redraw(),
        }
    }

    /// Puts the composer's message in the outbox of the account its From
    /// address sends through. The composer closes once the store has it;
    /// the outbox worker talks to the server.
    ///
    /// Everything that can be settled without the network is settled here,
    /// while the writer is still looking at the form: an unaddressed
    /// message, a From nothing sends, an account with no SMTP server
    /// behind it. Each of those comes straight back into the composer
    /// rather than into a log the writer is not reading.
    pub(crate) fn submit_compose(&mut self, at: ComposerAt) {
        let Some((compose, editor)) = self.composer_at(at) else { return };
        let letter = compose.letter(&editor.text());
        let listed_only = compose.unsendable_attachments();
        let prepared = self.prepare_submission(&letter, listed_only);
        let (account, envelope) = match prepared {
            Ok(prepared) => prepared,
            Err(reason) => {
                if let Some((compose, _)) = self.composer_at(at) {
                    compose.send_failed(&reason);
                }
                self.redraw_composer(at);
                return;
            }
        };
        let raw = letter.render();
        let recipients = letter.recipient_mailboxes();
        let Some((compose, _)) = self.composer_at(at) else { return };
        let editing = compose.editing();
        compose.begin_send();
        self.redraw_composer(at);
        let _ = self.workers.store_write.send(StoreWrite::Enqueue {
            at,
            account: account.name,
            envelope,
            raw,
            editing,
            recipients,
        });
    }

    /// What sending this letter needs from the configuration, or the
    /// reason it cannot be sent as the writer would read it.
    pub(crate) fn prepare_submission(
        &self,
        letter: &crate::content::mime::Letter,
        listed_only: usize,
    ) -> Result<(Account, crate::content::mime::Envelope), String> {
        // A forward lists what came with the message it forwards, but the
        // store hands over the names and sizes of those files and not
        // their bytes — so the message cannot be sent carrying them, and
        // sending it without them would drop what the forward is for.
        // Files attached in the composer itself carry their bytes and are
        // no obstacle.
        if listed_only > 0 {
            return Err(lb::FORWARDED_ATTACHMENTS_UNSUPPORTED.to_string());
        }
        let envelope = letter.envelope().map_err(|reason| format!("{reason}."))?;
        let account = crate::sync::outbox::sending_account(&self.config.accounts, &envelope.sender)?;
        Ok((account.clone(), envelope))
    }

    /// The store's answer to a queued letter. A letter in the outbox is done
    /// with as far as the composer goes: the store holds it now. One that
    /// did not land stays in its composer, behind the reason.
    pub(crate) fn letter_queued(
        &mut self,
        at: ComposerAt,
        recipients: Vec<(Option<String>, String)>,
        error: Option<String>,
    ) {
        match error {
            None => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_message_queued());
                let _ = self.workers.outbox.send(crate::sync::outbox::Command::Wake);
                // Writing to an address is the same evidence as choosing
                // one from the list, and it is the only thing that puts an
                // address typed out in full into the book: the sent
                // message is harvested only once the Sent folder has been
                // synced back, and the next composer is opened long before
                // that.
                for (name, addr) in &recipients {
                    self.note_address_pick(addr, name.as_deref());
                }
                let sent_as = self
                    .composer_at(at)
                    .and_then(|(compose, _)| compose.sending_identity().cloned());
                if let Some(identity) = sent_as {
                    self.remember_identity(&identity);
                }
                // The draft the letter was opened from went in the same
                // write that queued it.
                self.close_composer(at);
                if let Err(error) = self.refresh_current_collection() {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_refresh_after_sending(&error));
                }
            }
            Some(reason) => {
                crate::debug_log!("{}", crate::labels::diagnostics::compose_message_not_queued(&reason));
                if let Some((compose, _)) = self.composer_at(at) {
                    compose.send_failed(&reason);
                }
                self.redraw_composer(at);
            }
        }
    }

    /// An attempt the outbox worker made. A sent letter leaves the Outbox
    /// folder, so the list is read again; a failure changes nothing drawn
    /// but the letter's row, and is logged with what comes next.
    pub(crate) fn outbox_reported(&mut self, report: crate::sync::outbox::Report) {
        use crate::labels::diagnostics as d;
        use crate::sync::outbox::Report;
        match report {
            Report::Sent { account, .. } => {
                crate::debug_log!("{}", d::outbox_sent(&account));
                self.list.messages.sync.note_sent();
                self.request_redraw();
                // The copy for the Sent folder is owed in the event log;
                // the push thread carries it.
                let _ = self.workers.mark.send(MarkCommand::Nudge);
                if let Err(error) = self.refresh_current_collection() {
                    crate::debug_log!("{}", d::warning_could_not_refresh_after_sending(&error));
                }
            }
            Report::Failed { error, retry_at: Some(at), .. } => {
                let wait = at - SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
                crate::debug_log!("{}", d::outbox_retrying(wait.max(0), &error));
                self.list.messages.sync.note_send_failed(crate::labels::sync::send_retrying(&error));
            }
            Report::Failed { error, retry_at: None, .. } => {
                crate::debug_log!("{}", d::outbox_held(&error));
                self.list.messages.sync.note_send_failed(crate::labels::sync::send_held(&error));
            }
            Report::Unavailable(error) => {
                crate::debug_log!("{}", d::outbox_unavailable(&error));
                self.list.messages.sync.note_send_failed(crate::labels::sync::outbox_unavailable(&error));
            }
        }
        // The strip comes and goes with these, and it takes a row off the
        // list, so the frame is laid out again.
        self.request_redraw();
    }

    /// Key routing inside a composer window. The routing itself is the
    /// composer's own — a composer in the message pane answers the same
    /// keys — and what it hands back is carried out here, where the
    /// window it may dispose of is no longer borrowed.
    pub(crate) fn compose_key(
        &mut self,
        window_id: WindowId,
        press: &KeyPress,
    ) -> Result<(), Box<dyn Error>> {
        let at = ComposerAt::Window(window_id);
        // A child editor behind the body takes every key while the body
        // has the keyboard, Escape included.
        if self.composer_backend_key(at, press) {
            return Ok(());
        }
        let aux = self.aux.get_mut(&window_id).expect("checked above");
        let metrics = UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
        let rect = aux.full_rect();
        let compose = aux.compose.as_mut().expect("checked above");
        let handled =
            compose::key(compose, &mut aux.editor, press, rect, &metrics, &self.text);
        if handled.redraw {
            aux.window.request_redraw();
        }
        if handled.format_changed {
            remember_composer(compose);
        }
        if self.composer_answered(at, handled.picked, handled.identity_chosen, handled.finished) {
            return Ok(());
        }
        self.follow_composer_focus(at);
        Ok(())
    }
}

/// The open composer and the one set aside change places; either may be
/// missing.
pub(crate) fn swap_stash(open: &mut Option<PaneComposer>, stashed: &mut Option<PaneComposer>) {
    std::mem::swap(open, stashed);
}

/// Now, in the Unix seconds the store dates everything in. A clock
/// before the epoch reads as the epoch; nothing here is worth an error
/// path.
/// Writes down where the composer's splitter is and what its Markdown
/// goes out as: what the next composer opens on.
pub(crate) fn remember_composer(compose: &ComposeState) {
    let identities = layout_state::load_compose().map(|state| state.identities).unwrap_or_default();
    let state = layout_state::ComposeLayoutState {
        split: Some(compose.split()),
        format: Some(compose.format()),
        identities,
    };
    if let Err(error) = layout_state::save_compose(&state) {
        crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_composer_s(&error));
    }
}
