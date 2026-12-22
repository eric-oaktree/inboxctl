use super::*;

impl App {
    pub(crate) fn show_message(&mut self, id: i64) {
        // The rows are the open message's, so the pane goes back to the
        // message when another one is opened.
        self.close_links();
        self.reader.generation = self.reader.generation.wrapping_add(1);
        let job = MessageJob { generation: self.reader.generation, id };
        // Keep the previous body until the worker responds: even dropping a
        // very large body must not delay painting the new list selection.
        if self.workers.message.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_body_worker_stopped());
        }
        self.ask_for_actions(id);
    }

    /// Empties the reading pane. The generation goes up with it, so a body
    /// already in flight for the message that just left is dropped rather
    /// than painted over the empty pane.
    pub(crate) fn clear_shown_message(&mut self) {
        self.reader.generation = self.reader.generation.wrapping_add(1);
        self.record_body_scroll();
        self.reader.body.set_message(None);
        self.reader.body.clear_actions();
        self.actions.shown_for = None;
        self.refresh_inspect();
        self.refresh_details();
        self.close_links();
    }

    /// Reads the open message again — its body and its programs both.
    /// Escape with nothing marked lands here, which is how a reader who has
    /// just fixed an action program sees the fix without waiting for the
    /// idle check or saving the rules.
    pub(crate) fn reload_message(&mut self) {
        let Some(id) = self.list.messages.selected else { return };
        self.forget_message_actions(id);
        self.show_message(id);
        self.request_redraw();
    }

    pub(crate) fn apply_message_result(&mut self, result: MessageResult) {
        if result.job.generation != self.reader.generation
            || self.list.messages.selected != Some(result.job.id)
        {
            return;
        }
        match result.message {
            Ok(message) => {
                self.record_body_scroll();
                self.reader.body.set_message(message);
                self.reader.body.rewrite = self.list.messages.rewrite(result.job.id).cloned();
                self.reader.body.apply_shown_format();
                self.reader.body.apply_safe_images();
                self.restore_body_scroll();
                self.refresh_inspect();
                self.refresh_details();
            }
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_message_body_load_failed(&error)),
        }
        self.request_redraw();
    }

    /// Scrolls the open message without moving the list selection.
    pub(crate) fn scroll_body(&mut self, action: ListAction) {
        let metrics = self.metrics();
        let step = f64::from(self.config.ui.scroll_step_lines) * metrics.line_height;
        let delta = match action {
            ListAction::NextRow => -step,
            _ => step,
        };
        let over = self.dynamic_rect();
        if let Some(inline) = &mut self.reader.editors.inline {
            inline.editor.scroll_by(delta, over, &metrics, &self.text);
            self.request_redraw();
            return;
        }
        if let Some(links) = &mut self.reader.links {
            links.scroll_by(delta, over, &metrics, &self.text);
            self.request_redraw();
            return;
        }
        let rect = self.pane_rect(Pane::Message);
        if self.reader.body.html_active() {
            // The webview owns its own scrolling; the pane's offset stays put.
            if let Some(view) = &self.reader.html.view {
                view.scroll_by(-delta / self.surface.scale);
            }
        } else {
            self.reader.body.scroll_by(delta, rect, &metrics);
        }
        self.request_redraw();
    }

    /// Whether the pane holds the open message's source.
    pub(crate) fn inspecting(&self) -> bool {
    self.reader.editors.inline.as_ref().is_some_and(|inline| inline.file.is_none() && !inline.details)
}

/// Whether the pane holds the open message's details.
pub(crate) fn showing_details(&self) -> bool {
    self.reader.editors.inline.as_ref().is_some_and(|inline| inline.details)
}

    /// Swaps the message pane between the message and its source. Opening
    /// it on a pane with no message shows an empty buffer, which is what
    /// the pane under it was showing too.
    pub(crate) fn toggle_inspect(&mut self) {
        if self.inspecting() {
            self.close_inline_editor();
            return;
        }
        // Both stand where the message does, so the one being opened
        // takes the pane from the other.
        self.close_links();
        let message = self.reader.body.message.as_ref().map(|message| message.id);
        let mut editor =
            EditorView::new("Source".to_string(), &self.message_source()).read_only();
        if let Some(spot) = message.and_then(|id| self.views.state.message(id)).and_then(|spot| spot.source)
        {
            editor.restore(spot.row, spot.col, spot.scroll);
        }
    self.open_inline_editor(None, message, false, editor);
}

/// `o d m`: swaps the message pane between the message and what the
/// store holds and works out about it. Walking the list with it open
/// shows each message's details in turn.
pub(crate) fn toggle_details(&mut self) {
    if self.showing_details() {
        self.close_inline_editor();
        return;
    }
    self.close_links();
    let message = self.reader.body.message.as_ref().map(|message| message.id);
    let editor = EditorView::new(crate::labels::details::TITLE.to_string(), &self.message_details()).read_only();
    self.open_inline_editor(None, message, true, editor);
}

/// Puts the newly opened message's details in the pane, when the
/// details are what it is showing.
pub(crate) fn refresh_details(&mut self) {
    if !self.showing_details() {
        return;
    }
    let text = self.message_details();
    let message = self.reader.body.message.as_ref().map(|message| message.id);
    let inline = self.reader.editors.inline.as_mut().expect("checked above");
    inline.message = message;
    inline.editor.set_text(&text);
    inline.editor.restore(0, 0, 0.0);
    self.request_redraw();
}

/// The details view's text for the message the pane holds.
pub(crate) fn message_details(&self) -> String {
    let Some(message) = self.reader.body.message.as_ref() else {
        return crate::labels::details::NO_MESSAGE.to_string();
    };
    let details = match self.store.message_details(message.id) {
        Ok(Some(details)) => details,
        Ok(None) => return crate::labels::details::NO_MESSAGE.to_string(),
        Err(error) => {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_message_details(&error));
            return String::new();
        }
    };
    let recipients: Vec<String> = [&message.to_addrs, &message.cc_addrs]
        .into_iter()
        .flat_map(|raw| crate::store::parse_address_list(raw))
        .map(|(_, address)| address)
        .collect();
    let mut recognized =
        message_details::recognize(&self.config.accounts, &message.account, &message.from_addr, &recipients);
    recognized.reply_as = self
        .opening_identity(Some(message))
        .map(|identity| format!("{} <{}>", identity.name, identity.from.address.0));
    message_details::text(&details, &recognized, self.list.messages.rewrite(message.id))
}

    /// Swaps the message pane between the message and the list of what it
    /// points at. The list follows the alternative the pane was showing:
    /// an HTML message is read for its `<a>` tags, a text one for the URLs
    /// in the text.
    pub(crate) fn toggle_links(&mut self) {
        if self.reader.links.is_some() {
            self.close_links();
            return;
        }
        if self.inspecting() {
            self.close_inline_editor();
        }
        self.reader.links = Some(LinksView::new(self.message_links()));
        self.request_redraw();
    }

    /// The links of the message the pane holds, and none when it holds no
    /// message.
    pub(crate) fn message_links(&self) -> Vec<widgets::links::Link> {
        match &self.reader.body.message {
            Some(message) => widgets::links::message_links(message, self.reader.body.html_active()),
            None => Vec::new(),
        }
    }

    /// Puts the message back in the pane, if the links were what it was
    /// showing.
    pub(crate) fn close_links(&mut self) {
        if self.reader.links.take().is_some() {
            self.request_redraw();
        }
    }

    /// Puts the newly opened message's source in the pane, so walking the
    /// list inspects each message in turn. Does nothing unless the source
    /// is what the pane is showing.
    pub(crate) fn refresh_inspect(&mut self) {
        if !self.inspecting() {
            return;
        }
        // The source in the pane is the message before this one; its place
        // is filed before the new source takes the pane.
        self.record_inline_editor();
        let source = self.message_source();
        let message = self.reader.body.message.as_ref().map(|message| message.id);
        let spot = message.and_then(|id| self.views.state.message(id)).and_then(|spot| spot.source);
        let inline = self.reader.editors.inline.as_mut().expect("checked above");
        inline.message = message;
        inline.editor.set_text(&source);
        match spot {
            Some(spot) => inline.editor.restore(spot.row, spot.col, spot.scroll),
            None => inline.editor.restore(0, 0, 0.0),
        }
        self.request_redraw();
    }

    /// Files how far into the open message the reader got, so coming back
    /// to it opens where they stopped. An HTML body scrolls inside the
    /// webview, which keeps its own place and none here.
    pub(crate) fn record_body_scroll(&mut self) {
        let Some(id) = self.reader.body.message.as_ref().map(|message| message.id) else { return };
        if self.reader.body.html_active() {
            return;
        }
        self.views.state.set_message_body(id, self.reader.body.scroll);
        self.views.dirty = true;
    }

    /// Opens the message where it was last read. The scroll is clamped by
    /// the frame that draws it, so a body that has since grown shorter
    /// still lands inside its text.
    pub(crate) fn restore_body_scroll(&mut self) {
        let Some(id) = self.reader.body.message.as_ref().map(|message| message.id) else { return };
        let Some(spot) = self.views.state.message(id) else { return };
        self.reader.body.scroll = spot.body;
    }

    /// Writes what the click in the attachments row asked for to wherever
    /// the reader points the save panel: one of the files the open message
    /// carries, or all of them in one archive named after the message.
    /// What went wrong, when something does, is only worth the debug log —
    /// the file the reader asked for either appears where they put it or
    /// does not.
    pub(crate) fn save_attachment(&mut self, target: Saveable) {
        let Some(message) = self.reader.body.message.as_ref() else { return };
        let (id, subject) = (message.id, message.subject.clone());
        let files = match self.store.attachment_payloads(id) {
            Ok(files) => files,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_attachments(&error));
                return;
            }
        };
        if files.is_empty() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_no_longer_carries_files());
            return;
        }
        let archive;
        let (name, content): (String, &[u8]) = match target {
            Saveable::File(index) => match files.get(index) {
                Some(file) => {
                    (crate::content::downloads::bare_name(&file.file_name), file.content.as_slice())
                }
                None => {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_message_carries_no_file_number(index));
                    return;
                }
            },
            Saveable::Zipped => {
                let entries: Vec<(&str, &[u8])> = files
                    .iter()
                    .map(|file| (file.file_name.as_str(), file.content.as_slice()))
                    .collect();
                archive = crate::content::zip::archive(&entries, chrono::Local::now());
                (crate::content::downloads::archive_name(&subject), archive.as_slice())
            }
        };
        save_through_panel(&name, content);
    }

    /// `m S`: writes each message as it arrived into a folder the reader
    /// picks, then the files the messages carry into a second one. The two
    /// are asked for one after the other, the second only when there is a
    /// file to put in it. Cancelling the first panel cancels the whole save;
    /// cancelling the second leaves the messages written and the files
    /// unsaved. A name two files share is numbered apart, the way one saved
    /// attachment is against a file already in the folder. What went wrong,
    /// when something does, is only worth the debug log.
    pub(crate) fn save_messages(&mut self, ids: &[i64]) {
        use crate::labels::diagnostics as ld;
        let Some(folder) = crate::gui::open_panel::directory(lb::SAVE_MESSAGES_TO) else {
            crate::debug_log!("{}", ld::inboxctl_save_panel_dismissed());
            return;
        };
        let subjects: HashMap<i64, &str> = self
            .list
            .messages
            .rows
            .iter()
            .filter(|row| ids.contains(&row.id))
            .map(|row| (row.id, row.subject.as_str()))
            .collect();
        let mut bodies: Vec<(String, Vec<u8>)> = Vec::new();
        let mut files: Vec<crate::content::email::AttachmentPayload> = Vec::new();
        for &id in ids {
            let subject = subjects.get(&id).copied().unwrap_or_default();
            match self.store.raw_message(id) {
                Ok(Some(raw)) => bodies.push((crate::content::downloads::message_name(subject), raw)),
                Ok(None) => crate::debug_log!("{}", ld::warning_message_has_no_source(id)),
                Err(error) => crate::debug_log!("{}", ld::warning_could_not_read_message_source(&error)),
            }
            match self.store.attachment_payloads(id) {
                Ok(payloads) => files.extend(payloads),
                Err(error) => crate::debug_log!("{}", ld::warning_could_not_read_attachments(&error)),
            }
        }
        let mut failed = |path: &std::path::Path, error: std::io::Error| {
            crate::debug_log!("{}", ld::warning_could_not_save_file(path.display(), error));
        };
        let written = crate::content::downloads::write_all(
            &folder,
            bodies.iter().map(|(name, raw)| (name.as_str(), raw.as_slice())),
            &mut failed,
        );
        crate::debug_log!("{}", ld::inboxctl_saved_files(written.len(), folder.display()));
        if files.is_empty() {
            return;
        }
        let Some(folder) = crate::gui::open_panel::directory(lb::SAVE_ATTACHMENTS_TO) else {
            crate::debug_log!("{}", ld::inboxctl_save_panel_dismissed());
            return;
        };
        let written = crate::content::downloads::write_all(
            &folder,
            files.iter().map(|file| (file.file_name.as_str(), file.content.as_slice())),
            &mut failed,
        );
        crate::debug_log!("{}", ld::inboxctl_saved_files(written.len(), folder.display()));
    }

    /// Writes the part a link in the open message's body points at, the
    /// way a click on the file's name in the header does. The link names
    /// the part by Content-ID, so a picture pasted into the body is saved
    /// the same way as a file attached to it.
    pub(crate) fn save_linked_part(&mut self, cid: &str) {
        let Some(message) = self.reader.body.message.as_ref() else { return };
        let part = match self.store.linked_part(message.id, cid) {
            Ok(Some(part)) => part,
            Ok(None) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_message_carries_no_part(cid));
                return;
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_attachments(&error));
                return;
            }
        };
        save_through_panel(&crate::content::downloads::bare_name(&part.file_name), &part.content);
    }

    /// The open message as it was received. A message whose raw copy the
    /// store no longer has falls back to the text extracted from it.
    pub(crate) fn message_source(&self) -> String {
        let Some(message) = self.reader.body.message.as_ref() else { return String::new() };
        match self.store.message_source(message.id) {
            Ok(Some(source)) => source,
            Ok(None) => message.body_text.clone().unwrap_or_default(),
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_message_source(&error));
                String::new()
            }
        }
    }
}

/// Whether the take is owed a fresh picture: the first frame of a message
/// is, and every frame an interval after the last one.
/// Writes `content` wherever the reader points the save panel, offered
/// under `name`. What went wrong, when something does, is only worth the
/// debug log — the file the reader asked for either appears where they
/// put it or does not.
pub(crate) fn save_through_panel(name: &str, content: &[u8]) {
    let Some(path) = platform::save_panel::destination(name) else {
        crate::debug_log!("{}", crate::labels::diagnostics::inboxctl_save_panel_dismissed());
        return;
    };
    match std::fs::write(&path, content) {
        Ok(()) => crate::debug_log!("{}", crate::labels::diagnostics::inboxctl_saved(path.display())),
        Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_attachment(&error)),
    }
}

/// Answers a number key pressed over the Links pane: the address of the
/// row it names, and the pane taken away with it. The row was the reason
/// the pane was open, so opening it is the end of it, the way a click on
/// the row is. A digit past the last row names nothing and leaves the pane
/// standing for the next key.
pub(crate) fn take_numbered_link(pane: &mut Option<LinksView>, digit: u8) -> Option<String> {
    let url = pane.as_ref()?.numbered(digit)?.to_string();
    *pane = None;
    Some(url)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn links_pane(urls: &[&str]) -> Option<LinksView> {
        Some(LinksView::new(
            urls.iter()
                .map(|url| widgets::links::Link {
                    label: (*url).to_string(),
                    url: (*url).to_string(),
                })
                .collect(),
        ))
    }

    /// The number that opens a row is also what closes the pane: the
    /// reader asked for that address, and the message comes back under
    /// the browser without a second key.
    #[test]
    fn opening_a_numbered_link_takes_the_links_pane_away() {
        let mut pane = links_pane(&["https://one.example/", "https://two.example/"]);
        let opened = take_numbered_link(&mut pane, 2);
        assert_eq!(opened.as_deref(), Some("https://two.example/"));
        assert!(pane.is_none(), "the pane goes with the row it opened");
    }

    /// A digit reaching past the last row opens nothing, so there is
    /// nothing to put the message back for: the pane stands, and the
    /// reader's next digit still reaches a row.
    #[test]
    fn a_digit_naming_no_row_leaves_the_links_pane_standing() {
        let mut pane = links_pane(&["https://one.example/"]);
        assert_eq!(take_numbered_link(&mut pane, 4), None);
        assert!(pane.is_some());
        assert_eq!(take_numbered_link(&mut pane, 1).as_deref(), Some("https://one.example/"));
    }
}
