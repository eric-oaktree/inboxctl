use super::*;

impl App {
    /// Applies a file the external editor has finished with, the way Cmd-S
    /// in the corresponding window applies it. An unparsable file is
    /// reported and nothing changes — there is no editor title to put the
    /// error in, and the file on disk is the reader's to fix.
    pub(crate) fn apply_edited_file(&mut self, file: EditedFile) -> Result<(), Box<dyn Error>> {
        let text = match std::fs::read_to_string(file.path()?) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(err) => return Err(err.into()),
        };
        match file {
            // The watcher reports this edit too; whichever arrives first
            // applies it and the other sees text it already applied.
            EditedFile::Rules => self.apply_rules_text(text),
            EditedFile::DisplayRules => self.apply_display_rules_text(text),
            EditedFile::AddressList(_) => self.reapply_for_address_lists(),
            EditedFile::Passphrases => {
                crate::control::mcp::passphrases::Keeper::installed()?.settle_working_copy(unix_now())?
            }
            EditedFile::Settings => match Config::from_user_toml_lenient(&text) {
                Ok((config, errors)) => {
                    if !errors.is_empty() {
                        crate::debug_log!("{}", crate::labels::diagnostics::edited_settings_invalid(&errors));
                    }
                    self.apply_config(config)?
                }
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::edited_settings_invalid(&error)),
            },
        }
        Ok(())
    }

    /// Opens the Rules editor over the user's rules file: in the editor the
    /// `editor` key names, or — where that key is unset — over the message
    /// Opens a configuration file for editing: in the editor the `editor`
    /// key names, or — where that key is unset — over the message pane. A
    /// file not yet written opens on its template.
    pub(crate) fn open_file_editor(&mut self, file: EditedFile) -> Result<(), Box<dyn Error>> {
        // Written before the file is read, so reopening the file being
        // edited opens on what was typed into it.
        if !self.autosave_inline_editor() {
            self.request_redraw();
            return Ok(());
        }
        if file.sealed() {
            crate::control::mcp::passphrases::Keeper::installed()?.unseal_working_copy(unix_now())?;
        }
        if self.open_in_external_editor(&file)? {
            return Ok(());
        }
        let path = file.path()?;
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => file.template().to_string(),
            Err(err) => return Err(err.into()),
        };
        let choice = self.config.editor_choice();
        let badge = match (&choice, file.applies_on_save()) {
            (config::EditorChoice::Emacs, true) => lb::EMACS_SAVES_AND_APPLIES.into(),
            (config::EditorChoice::Emacs, false) => lb::EMACS_SAVES.into(),
            (_, applies) => save_badge(applies),
        };
        let mut editor = EditorView::new(file.editor_title(&path), &text).with_bindings(&choice).with_badge(badge);
        if let Some(highlighter) = file.highlighter() {
            editor = editor.with_highlighter(highlighter);
        }
        self.open_edited_file(file.clone(), editor.cursor_at_end());
        #[cfg(feature = "external-editors")]
        self.start_editor_backend(file.clone());
        // The built-in editor holds the text itself; only a child editor
        // needs the copy in the clear.
        if file.sealed() && !self.editor_backend_running() {
            crate::control::mcp::passphrases::Keeper::installed()?.discard_working_copy();
        }
        Ok(())
    }

    /// An open editor follows its file when the file is written elsewhere,
    /// unless the reader has written something in it that the file does
    /// not have yet: then the edit stays and the change is only logged.
    pub(crate) fn follow_disk_edit(&mut self, file: &EditedFile, text: &str, error_lines: Vec<usize>) {
        let Some(inline) = &mut self.reader.editors.inline else { return };
        if inline.file.as_ref() != Some(file) {
            return;
        }
        if inline.editor.dirty {
            crate::debug_log!("{}", crate::labels::diagnostics::message(file.changed_on_disk()));
            return;
        }
        inline.editor.set_text(text);
        inline.editor.set_error_lines(error_lines);
        self.request_redraw();
    }

    pub(crate) fn open_rules_editor(&mut self) -> Result<(), Box<dyn Error>> {
        self.open_file_editor(EditedFile::Rules)
    }

    /// Opens the `c a` menu: every address list the rules name, and every
    /// list file already written. A list a rule names but no file backs is
    /// on the menu too: picking it is how the file gets written.
    pub(crate) fn open_addresslist_picker(&mut self) -> Result<(), Box<dyn Error>> {
        let names = self.known_addresslists();
        if names.is_empty() {
            // One line, on the modal's title bar: it says the one thing
            // that has to happen before there is a list to open.
            self.sheets.notice = Some(Confirm::new(
                lb::NO_ADDRESS_LISTS,
                vec![widgets::confirm::ConfirmChoice {
                    label: lb::ANSWER_CLOSE.to_string(),
                    key: "close".to_string(),
                }],
            ));
            self.capture_html_still();
            self.request_redraw();
            return Ok(());
        }
        let items = names
            .into_iter()
            .map(|name| PickerItem { label: name.clone(), key: name })
            .collect();
        self.ask(Dialog::AddressList(Picker::new(items)));
        Ok(())
    }

    /// The address lists worth showing: the names the rules file and the
    /// display rules use, and the names of the files on disk.
    pub(crate) fn known_addresslists(&self) -> Vec<String> {
        addresslist_menu_names(
            &self.rules.applied.rules,
            &self.rules.rewrites.rules,
            crate::rules::addresslists::names_on_disk(),
        )
    }

    /// Opens one address list over the message pane. Saving it re-runs the
    /// Opens one address list. Saving it re-runs the rules, since what
    /// `addresslist:<NAME>` matches has moved.
    pub(crate) fn open_addresslist_editor(&mut self, name: &str) -> Result<(), Box<dyn Error>> {
        self.open_file_editor(EditedFile::AddressList(name.to_string()))
    }

    /// Opens the Display Rules editor over the user's display-rules file.
    /// Cmd-S validates, saves, and applies to the visible panes.
    pub(crate) fn open_display_rules_editor(&mut self) -> Result<(), Box<dyn Error>> {
        self.open_file_editor(EditedFile::DisplayRules)
    }

    /// Whether the pane holds a configuration file, whose editor takes
    /// every key. False for the message source, which takes none.
    pub(crate) fn editing_a_file(&self) -> bool {
        self.reader.editors.inline.as_ref().is_some_and(|inline| inline.file.is_some())
    }

    /// Puts `editor` over the message pane, in place of any editor already
    /// there. The pane's webview gives way at the next frame.
    pub(crate) fn open_inline_editor(
        &mut self,
        file: Option<EditedFile>,
        message: Option<i64>,
        details: bool,
        editor: EditorView,
    ) {
        // A message being written in the pane keeps it: it is the only
        // copy, and an editor over it would take the pane it is in.
        if self.reader.compose.is_some() {
            crate::debug_log!("{}", crate::labels::diagnostics::message_pane_holding_message_being_written());
            return;
        }
        // The editor being replaced is left the way Escape leaves it.
        if !self.autosave_inline_editor() {
            self.request_redraw();
            return;
        }
        self.record_inline_editor();
        self.reader.editors.inline = Some(InlineEditor { file, message, details, editor });
        self.request_redraw();
    }

    /// Puts a configuration file's editor over the message pane, at the
    /// place the last visit to that file left — a file whose text changed
    /// underneath keeps as much of the place as still exists.
    pub(crate) fn open_edited_file(&mut self, file: EditedFile, mut editor: EditorView) {
        // What the file held before the pane was opened over it.
        keep_backup(&file);
        if let Some(spot) = self.views.state.editor(&file.view_key()) {
            editor.restore(spot.row, spot.col, spot.scroll);
        }
        self.open_inline_editor(Some(file), None, false, editor);
    }

    /// Files where the in-pane editor is, so opening it again returns
    /// there. Called before the pane gives it up.
    pub(crate) fn record_inline_editor(&mut self) {
        let Some(inline) = &self.reader.editors.inline else { return };
        let spot = view_state::Spot {
            row: inline.editor.row,
            col: inline.editor.col,
            scroll: inline.editor.scroll,
        };
        // The details are worked out afresh each time; there is no place in
        // them worth returning to.
        if inline.details {
            return;
        }
        match (inline.file.clone(), inline.message) {
            (Some(file), _) => self.views.state.set_editor(&file.view_key(), spot),
            (None, Some(id)) => self.views.state.set_message_source(id, spot),
            // A source pane opened with no message shows nothing to return to.
            (None, None) => return,
        }
        self.views.dirty = true;
    }

    /// Writes what the built-in editor holds and its file does not, the
    /// way Cmd-S would. Leaving the editor calls this, so text is never
    /// lost for want of a save. False when text is still unwritten:
    /// settings no TOML can be read from, or a write the disk refused.
    /// A child editor writes its own buffer and is left to it.
    pub(crate) fn autosave_inline_editor(&mut self) -> bool {
        #[cfg(feature = "external-editors")]
        if self.reader.editors.backend.is_some() {
            return true;
        }
        if !self.reader.editors.inline.as_ref().is_some_and(InlineEditor::unwritten) {
            return true;
        }
        if let Err(error) = self.save_inline_editor() {
            crate::debug_log!("{}", crate::labels::diagnostics::cannot_save_edited(&error));
        }
        !self.reader.editors.inline.as_ref().is_some_and(InlineEditor::unwritten)
    }

    /// Escape in an in-pane editor: the pane goes back to the message. The
    /// buffer is written on the way out, so what the file on disk holds is
    /// what was on screen. Text that cannot be written keeps the editor
    /// open.
    pub(crate) fn close_inline_editor(&mut self) {
        if !self.autosave_inline_editor() {
            self.request_redraw();
            return;
        }
        // The child writes its buffer as it goes. What is on disk now is
        // the last thing the reader saw applied, and it is kept before
        // that write can stand over it.
        if let Some(file) = self.reader.editors.inline.as_ref().and_then(|inline| inline.file.clone()) {
            keep_backup(&file);
        }
        self.stop_editor_backend();
        // What a child editor last wrote is sealed, and its copy in the
        // clear goes. A copy that does not read stays for the next open.
        if let Some(file) = self.reader.editors.inline.as_ref().and_then(|inline| inline.file.clone())
            && file.sealed()
        {
            let settled = crate::control::mcp::passphrases::Keeper::installed()
                .and_then(|keeper| keeper.settle_working_copy(unix_now()));
            if let Err(error) = settled {
                crate::debug_log!("{}", crate::labels::diagnostics::cannot_save_edited(&error));
            }
        }
        self.record_inline_editor();
        if self.reader.editors.inline.take().is_some() {
            self.save_view_state();
            self.request_redraw();
        }
    }

    /// Cmd-S in an in-pane editor: parse the text, write the file, and put
    /// it into effect. A rules file the parser rejects is still written —
    /// it is the reader's text — but not applied: the error heads the
    /// editor and every line it names is underlined in red. Settings, whose
    /// errors carry no line, are reported the same way but held back from
    /// disk, since a half-written settings file has no owner to fix it.
    pub(crate) fn save_inline_editor(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(inline) = &self.reader.editors.inline else { return Ok(()) };
        // The message source is read-only and belongs to no file; there is
        // nothing for Cmd-S to write.
        let Some(file) = inline.file.clone() else { return Ok(()) };
        let text = inline.editor.text();
        self.apply_edited_text(file, text, OnDisk::No)
    }

    /// Parses `text` for `file`, marks the pane with what the parser said,
    /// and puts it into effect. `OnDisk::Yes` is text a child editor has
    /// already written, which is only read and marked; the built-in
    /// editor's Cmd-S passes `No` and this writes the file.
    pub(crate) fn apply_edited_text(
        &mut self,
        file: EditedFile,
        text: String,
        on_disk: OnDisk,
    ) -> Result<(), Box<dyn Error>> {
        let path = file.path()?;
        keep_backup(&file);
        // Each parser keeps the lines that parse; `errors` reports the rest.
        let (parsed, errors) = match &file {
            EditedFile::Rules => {
                let (mut rules, errors) = crate::rules::rules_engine::parse::parse_rules_lenient(
                    &text,
                    &self.known_folders(),
                );
                if let Err(error) = crate::rules::rules_engine::resolve_address_lists(&mut rules) {
                    crate::debug_log!("{}", crate::labels::diagnostics::cannot_read_address_lists(&error));
                }
                (Some(ParsedEdit::Rules(rules)), errors)
            }
            // Every line of a list file is an entry; the one way to write
            // one that cannot work is a `/…/` the regex engine refuses.
            EditedFile::AddressList(_) => {
                let bad = crate::rules::addresslists::invalid_regex_lines(&text);
                if bad.is_empty() {
                    (Some(ParsedEdit::AddressList), String::new())
                } else {
                    let errors = bad
                        .iter()
                        .map(|line| lb::not_a_usable_regex(line + 1))
                        .collect::<Vec<_>>()
                        .join("\n");
                    (None, errors)
                }
            }
            EditedFile::DisplayRules => {
                let (rules, errors) = display_rules::parse_display_rules_lenient(&text);
                (Some(ParsedEdit::DisplayRules(rules)), errors)
            }
            EditedFile::Settings => match Config::from_user_toml_lenient(&text) {
                Ok((config, errors)) => (Some(ParsedEdit::Settings(Box::new(config))), errors),
                Err(error) => (None, error.to_string()),
            },
            EditedFile::Passphrases => match crate::control::mcp::passphrases::entries(&text) {
                Ok(_) => (Some(ParsedEdit::Passphrases), String::new()),
                Err(error) => (None, error),
            },
        };
        // A file with mistakes is still the text the reader wrote: it goes
        // to disk, marked, with what does parse applied. Settings nothing
        // can be read from are not written. Text a child editor wrote is
        // already there, and its `:w` is not refused by inboxctl.
        // Passphrases that do not read are held back too: the file is
        // sealed, and nothing but this editor could open it to fix them.
        let saved = on_disk == OnDisk::Yes
            || parsed.is_some()
            || !matches!(file, EditedFile::Settings | EditedFile::Passphrases);
        if file.sealed() {
            // Sealed from the buffer or from what a child wrote alike;
            // what does not read is not sealed.
            if parsed.is_some() {
                crate::control::mcp::passphrases::Keeper::installed()?.save_edited(&text, unix_now())?;
            }
        } else if saved && on_disk == OnDisk::No {
            write_edited_file(&path, &text)?;
        }
        if let Some(inline) = &mut self.reader.editors.inline {
            if errors.is_empty() {
                inline.editor.title = file.editor_title(&path);
            } else {
                let fate = if saved { lb::FATE_SAVED } else { lb::FATE_NOT_SAVED };
                let label = file.editor_label().to_uppercase();
                inline.editor.title = lb::invalid_header(&label, fate, &first_line(&errors));
            }
            inline.editor.set_error_lines(error_lines(&errors));
            // The child owns whether its buffer is unsaved.
            inline.editor.dirty = on_disk == OnDisk::No && !saved;
        }
        self.request_redraw();
        let Some(parsed) = parsed else { return Ok(()) };
        match parsed {
            ParsedEdit::Rules(rules) => {
                // Reclassification walks the whole store; hand it to the
                // rules worker so the editor stays responsive while it runs.
                self.rules.applied.rules = text;
                self.apply_rules_badge(&rules);
                self.send_rules_job(RulesJob::Full {
                    rules,
                    priority: self.visible_message_ids(),
                });
                Ok(())
            }
            ParsedEdit::DisplayRules(rules) => {
                self.rules.applied.display_rules = text;
                self.apply_display_rules(rules);
                Ok(())
            }
            ParsedEdit::AddressList => {
                self.reapply_for_address_lists();
                Ok(())
            }
            ParsedEdit::Passphrases => Ok(()),
            ParsedEdit::Settings(config) => {
                self.rules.applied.config = text;
                self.apply_config(*config)
            }
        }
    }

    /// Opens the Settings editor over the user's config file. Cmd-S
    /// Cmd-S validates the TOML and puts the new configuration into effect.
    pub(crate) fn open_settings_editor(&mut self) -> Result<(), Box<dyn Error>> {
        self.open_file_editor(EditedFile::Settings)
    }
}

/// The `c a` menu's names: every address list the rules text or the display
/// rules name, then every list file on disk, sorted and each named once.
pub(crate) fn addresslist_menu_names(
    rules_text: &str,
    display_rules: &DisplayRules,
    on_disk: Vec<String>,
) -> Vec<String> {
    let mut names = Vec::new();
    let (rules, _) = crate::rules::rules_engine::parse::parse_rules_lenient(
        rules_text,
        &crate::rules::rules_engine::parse::KnownFolders::unchecked(),
    );
    for rule in &rules.rules {
        crate::rules::addresslists::referenced_names(&rule.pred, &mut names);
    }
    display_rules.referenced_addresslists(&mut names);
    names.retain(|name| crate::rules::addresslists::valid_name(name));
    for name in on_disk {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A list only a display rule names is still on the `c a` menu, next
    /// to those the rules file names and those already on disk.
    #[test]
    fn the_addresslist_menu_reads_the_display_rules_too() {
        let display = display_rules::parse_display_rules("addresslist:Family -> suffix ♥")
            .expect("display rules parse");
        let names = addresslist_menu_names(
            "addresslist:VIP -> tag vip\n",
            &display,
            vec!["Old".to_string(), "VIP".to_string()],
        );
        assert_eq!(names, ["Family", "Old", "VIP"]);
    }
}
