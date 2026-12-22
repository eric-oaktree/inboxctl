use super::*;

impl App {
    /// Key routing while a configuration file is open over the message
    /// pane: the editor owns the keyboard, Escape saves and closes it, and
    /// Cmd-S or Ctrl-S saves.
    pub(crate) fn inline_editor_key(&mut self, press: &KeyPress) -> Result<(), Box<dyn Error>> {
        // A child editor takes every key, the save chord and Escape
        // included, since saving is its `:w` and closing its `:q`.
        if self.editor_backend_key(press) {
            return Ok(());
        }
        if self.reader.editors.inline.as_ref().is_some_and(|inline| inline.editor.command_pending()) {
            let rect = self.dynamic_rect();
            let metrics = self.metrics();
            let editor = &mut self.reader.editors.inline.as_mut().unwrap().editor;
            editor.key(press, rect, &metrics, &self.text);
            if editor.take_save_request() { return self.save_inline_editor(); }
            self.request_redraw();
            return Ok(());
        }
        if press.plain() && press.named() == Some(NamedKey::Escape) {
            // A color picker standing over the text takes the press
            // first: it closes, and the editor under it stays open.
            if self.reader.editors.inline.as_mut().is_some_and(|inline| inline.editor.close_picker()) {
                self.request_redraw();
                return Ok(());
            }
            self.close_inline_editor();
            return Ok(());
        }
        if press.with_cmd('a') {
            let selected =
                self.reader.editors.inline.as_mut().is_some_and(|inline| inline.editor.select_all());
            if selected {
                self.request_redraw();
            }
            return Ok(());
        }
        // A drag over anything else the window drew is answered here; the
        // editor's own selection, and the rest of the clipboard keys, it
        // answers itself.
        if EmacsMap.clip_action(press) == Some(ClipAction::Copy)
            && let Some(text) = self.input.selection.text(&self.text)
        {
            clipboard::write_text(&text);
            return Ok(());
        }
        let rect = self.dynamic_rect();
        let metrics = self.metrics();
        let Some(inline) = self.reader.editors.inline.as_mut() else { return Ok(()) };
        let handled = inline.editor.key(press, rect, &metrics, &self.text);
        let save = inline.editor.take_save_request();
        if handled == KeyFlow::Handled { self.request_redraw(); }
        if save { return self.save_inline_editor(); }
        self.forward_panel_edit();
        Ok(())
    }

    /// Key routing while a message is being written in the message pane.
    /// The routing is the composer's own — the same one a composer window
    /// answers — with Escape standing in for the window close a pane has
    /// no title bar for.
    pub(crate) fn pane_compose_key(&mut self, press: &KeyPress) -> Result<(), Box<dyn Error>> {
        // Ahead of the child editor, which would take the key for itself.
        if self.input.keymap.stashes(press) {
            self.toggle_stash();
            return Ok(());
        }
        // A child editor behind the body takes every key while the body
        // has the keyboard, Escape included.
        if self.composer_backend_key(ComposerAt::Pane, press) {
            return Ok(());
        }
        let composer = self.reader.compose.as_ref().expect("checked above");
        // Escape asks what is to become of the message, the way closing a
        // composer window does — unless something in the form is already
        // answering Escape: a question, the header picker, or the
        // addresses offered under a recipient field.
        if press.plain()
            && press.named() == Some(NamedKey::Escape)
            && !composer.state.takes_escape()
            && !composer.editor.command_pending()
        {
            self.close_pane_composer();
            return Ok(());
        }
        let metrics = self.metrics();
        let rect = self.dynamic_rect();
        let composer = self.reader.compose.as_mut().expect("checked above");
        let handled = compose::key(
            &mut composer.state,
            &mut composer.editor,
            press,
            rect,
            &metrics,
            &self.text,
        );
        if handled.format_changed {
            remember_composer(&composer.state);
        }
        if handled.redraw {
            self.request_redraw();
        }
        if self.composer_answered(ComposerAt::Pane, handled.picked, handled.identity_chosen, handled.finished) {
            return Ok(());
        }
        self.forward_panel_edit();
        self.follow_composer_focus(ComposerAt::Pane);
        Ok(())
    }

    /// Main-window key dispatch: innermost component first (the message
    /// list), then the app-level sequences and chords (`c r`, `n n`).
    pub(crate) fn key_pressed(
        &mut self,
        event_loop: &ActiveEventLoop,
        event: &KeyEvent,
    ) -> Result<(), Box<dyn Error>> {
        let mut typed = None;
        let (leading, press) = keys::decode(event, &self.input.modifiers, self.config.keyboard.altgr, &mut typed);
        if let Some(leading) = leading {
            self.key_press(event_loop, leading)?;
        }
        self.key_press(event_loop, press)
    }

    /// One decoded press, whatever produced it.
    ///
    /// Split from the window event so the control socket can hand the
    /// window a press that never came off a keyboard, and have it travel
    /// every binding, sequence and text field a real one travels; winit's
    /// own key event carries platform fields nothing outside winit can
    /// fill in, so a synthetic press is built here rather than there.
    pub(crate) fn key_press(
        &mut self,
        event_loop: &ActiveEventLoop,
        press: KeyPress<'_>,
    ) -> Result<(), Box<dyn Error>> {
        // Shift on its way to `M` or `D` is a press of its own; a sequence
        // waiting for its second key must not read it as that key.
        if press.is_modifier() {
            return Ok(());
        }
        // A drag over the wizard arms the screen selection like a drag
        // anywhere else; the copy key must reach it before the wizard
        // takes the keyboard, or what was marked
        // cannot be taken.
        if EmacsMap.clip_action(&press) == Some(ClipAction::Copy)
            && self.sheets.wizard.is_some()
            && let Some(text) = self.input.selection.text(&self.text)
        {
            clipboard::write_text(&text);
            return Ok(());
        }
        // A notice is over the wizard: it is what the last thing done on
        // it came to, and it goes with one press.
        if let Some(message_box) = self.sheets.message_box.as_mut() {
            if message_box.key(&press) == MessageBoxAction::Close {
                self.sheets.message_box = None;
                self.request_redraw();
            }
            return Ok(());
        }
        if let Some(notice) = self.sheets.notice.as_mut() {
            match notice.key(&press) {
                ConfirmAction::Choose(_) | ConfirmAction::Cancel => {
                    self.sheets.notice = None;
                    self.request_redraw();
                }
                ConfirmAction::Changed => self.request_redraw(),
                ConfirmAction::Pass => {}
            }
            return Ok(());
        }
        // The Connection Wizard is over everything else, composer
        // included: a window with no account behind it has nothing for
        // the keys under it to act on.
        if self.sheets.wizard.is_some() {
            return self.wizard_key(&press);
        }
        // A composer in the message pane owns the keyboard: the message
        // being written is what the pane is showing.
        if self.reader.compose.is_some() {
            return self.pane_compose_key(&press);
        }
        // A file editor owns the keyboard; the message source does not —
        // it is read while the list is walked, and follows the selection.
        if self.editing_a_file() {
            return self.inline_editor_key(&press);
        }
        if let Some(dialog) = self.dialog.as_mut() {
            let answer = dialog.key(&press);
            return self.answer_dialog(answer);
        }
        if self.list.search.input.is_some() {
            if self.send_drafts_shown()
                && let Some(key) = send_key(self.list.search.send_focused, &press)
            {
                match key {
                    SendKey::Focus(focused) => self.list.search.send_focused = focused,
                    SendKey::Press => return self.send_mcp_drafts(),
                    SendKey::Ignore => {}
                }
                self.request_redraw();
                return Ok(());
            }
match bar_key(&press) {
    Some(BarKey::Cancel) => return self.cancel_search(),
    Some(BarKey::Clear) => {
        self.clear_search_input();
        return Ok(());
    }
    None => {}
}
if let Some(step) = history_step(&press) {
                self.recall_history(step);
                return Ok(());
            }
            // Ctrl-Enter runs the query and leaves it on the clipboard, for
            // a search worth keeping — in a rule, or in a note.
            if press.named() == Some(NamedKey::Enter) && (press.ctrl || press.cmd) {
                let query = self.list.search.input.as_ref().expect("checked above").text();
                if !query.is_empty() {
                    clipboard::write_text(query);
                }
                return self.submit_search();
            }
            let action = self.list.search.input.as_mut().expect("checked above").key(&press);
            match action {
                TextInputAction::Changed => {
                    // Editing leaves recall mode: the edited text becomes the
                    // draft the next Up stashes, instead of being lost.
                    self.list.search.history.reset();
                    self.refresh_live_search();
                }
                TextInputAction::Moved => self.request_redraw(),
                TextInputAction::Submit => self.submit_search()?,
                TextInputAction::Cancel => self.cancel_search()?,
                TextInputAction::Pass => {}
            }
            return Ok(());
        }
        if let Some(chord) = self.input.chord.take()
            && self.finish_chord(event_loop, chord, &press)?
        {
            return Ok(());
        }
        if self.input.keymap.stashes(&press) && self.toggle_stash() {
            return Ok(());
        }
        if self.input.keymap.undoes(&press) {
            return self.undo_last();
        }
        if self.input.keymap.redoes(&press) {
            return self.redo_last();
        }
        if let Some(chord) = self.chord_opened_by(&press) {
            self.input.chord = Some(chord);
            self.request_redraw();
            return Ok(());
        }
        if self.input.keymap.toggles_mark(&press) {
            self.toggle_mark_and_advance();
            return Ok(());
        }
        if self.input.keymap.toggles_thread_mark(&press) {
            self.toggle_thread_mark_and_advance();
            return Ok(());
        }
        if self.reader.links.is_some()
            && let Some(digit) = self.input.keymap.link_number(&press)
        {
            if let Some(url) = take_numbered_link(&mut self.reader.links, digit) {
                platform::open_external(&url);
                self.request_redraw();
            }
            return Ok(());
        }
        // A button wears its number, so the number alone presses it. The
        // Links pane comes first: while it is open the digits are its rows.
        if let Some(digit) = self.input.keymap.link_number(&press)
            && !self.reader.body.buttons().is_empty()
        {
            self.press_button(usize::from(digit) - 1);
            return Ok(());
        }
        if press.plain() && press.named() == Some(NamedKey::Escape) && self.reader.links.is_some() {
            self.close_links();
            return Ok(());
        }
        if press.plain() && press.named() == Some(NamedKey::Escape) && (self.inspecting() || self.showing_details()) {
            self.close_inline_editor();
            return Ok(());
        }
        if press.plain() && press.named() == Some(NamedKey::Escape) {
            // Marks first: Escape has always put them away, and a reader
            // clearing a selection does not want the open message read
            // again under them. Then the filter, and with neither it means
            // the message.
            if self.list.messages.unmark_all() {
                self.request_redraw();
            } else if !self.clear_filter()? {
                self.reload_message();
            }
            return Ok(());
        }
        if self.input.keymap.opens_query(&press) {
            self.begin_search();
            return Ok(());
        }
        if self.input.keymap.opens_folder_picker(&press) {
            self.open_folder_picker();
            return Ok(());
        }
        if let Some(action) = self.input.keymap.folder_action(&press) {
            return self.folder_command(action);
        }
        if let Some(action) = self.input.keymap.body_scroll(&press) {
            self.scroll_body(action);
            return Ok(());
        }
        if let Some(action) = self.input.keymap.list_action(&press) {
            self.select_message(action);
            return Ok(());
        }
        if press.with_cmd('a') {
            let selected = match &mut self.reader.editors.inline {
                Some(inline) => inline.editor.select_all(),
                None => self.reader.body.select_all(),
            };
            if selected {
                self.request_redraw();
            }
        } else if EmacsMap.clip_action(&press) == Some(ClipAction::Copy) {
            // Whichever selection the last gesture made: a drag anywhere in
            // the window arms the screen selection and clears the body's,
            // and a drag in the body text does the reverse.
            let selected = self
                .input.selection
                .text(&self.text)
                .or_else(|| match &self.reader.editors.inline {
                    Some(inline) => inline.editor.selected_text(),
                    None => self.reader.body.selection_text(),
                });
            if let Some(text) = selected {
                clipboard::write_text(&text);
            }
        } else if press.with_cmd(',') {
            self.open_settings_editor()?;
        }
        Ok(())
    }

    /// One menu-bar pick. Every command here is one the keymap can also
    /// reach; the menu is a second way in, not a second implementation.
    pub(crate) fn menu_command(
        &mut self,
        event_loop: &ActiveEventLoop,
        command: menu::MenuCommand,
    ) -> Result<(), Box<dyn Error>> {
        use menu::MenuCommand;
        match command {
            MenuCommand::Settings => self.open_settings_editor(),
            MenuCommand::AddAccount => {
                self.open_connection_wizard();
                Ok(())
            }
            MenuCommand::Rules => self.open_rules_editor(),
            MenuCommand::DisplayRules => self.open_display_rules_editor(),
            MenuCommand::Shortcuts => self.open_shortcuts_window(event_loop),
            MenuCommand::Help => self.open_help_window(event_loop),
            MenuCommand::About => self.open_about_window(event_loop),
            MenuCommand::Debug => self.open_debug_window(event_loop),
            MenuCommand::SlowQueries => self.open_slow_query_window(event_loop),
            MenuCommand::RebuildSearchIndex => {
                self.rebuild_search_index();
                Ok(())
            }
            MenuCommand::MessageDetails => {
                self.toggle_details();
                Ok(())
            }
            MenuCommand::Compose => self.open_compose_window(event_loop),
            MenuCommand::Reply(kind) => self.open_reply_window(event_loop, kind),
            MenuCommand::EditDraft => self.open_draft_window(event_loop, false),
            MenuCommand::DraftAsTemplate => self.open_draft_window(event_loop, true),
            MenuCommand::CloseWindow => {
                // Cmd-W is this item's key equivalent, so on macOS the press
                // is taken here and never reaches the window's own handler:
                // this is the close path, not a duplicate of it. The same
                // rule the windows' own Cmd-W follows: satellite windows are
                // disposable, the main window is not.
                let focused = self
                    .aux
                    .iter()
                    .find(|(_, aux)| aux.window.has_focus())
                    .map(|(id, _)| *id);
                match focused {
                    Some(id) => self.close_aux_window(id),
                    // The main window is not disposable; a composer in
                    // its message pane is, and is asked what to do with
                    // the message the way a composer window is.
                    None if self.reader.compose.is_some() => self.close_pane_composer(),
                    None => {}
                }
                Ok(())
            }
            // Through the event loop rather than AppKit's `terminate:`, so
            // the exit runs `exiting` and saves the window geometry.
            MenuCommand::Quit => {
                event_loop.exit();
                Ok(())
            }
            MenuCommand::Mark(target, action) => self.mark_messages(target, action),
            MenuCommand::ToggleMark => {
                self.toggle_mark_and_advance();
                Ok(())
            }
            MenuCommand::ToggleThreadMark => {
                self.toggle_thread_mark_and_advance();
                Ok(())
            }
            MenuCommand::Undo => self.undo_last(),
            MenuCommand::Redo => self.redo_last(),
            MenuCommand::UnmarkAll => {
                if self.list.messages.unmark_all() {
                    self.request_redraw();
                }
                Ok(())
            }
            MenuCommand::Select(action) => {
                self.select_message(action);
                Ok(())
            }
            MenuCommand::Folder(action) => self.folder_command(action),
            MenuCommand::GoTo => {
                self.open_folder_picker();
                Ok(())
            }
            MenuCommand::Search => {
                self.begin_search();
                Ok(())
            }
            MenuCommand::ScrollBody(action) => {
                self.scroll_body(action);
                Ok(())
            }
            MenuCommand::Threading => {
                let rect = self.pane_rect(Pane::MessageList);
                let metrics = self.metrics();
                self.list.messages.toggle_threading(rect, &metrics);
                self.save_layout_state();
                self.request_redraw();
                Ok(())
            }
        }
    }
}
