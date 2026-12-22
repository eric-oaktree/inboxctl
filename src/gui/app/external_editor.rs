use super::*;

impl App {
    /// Hands `file` to the configured editor and reports whether there was
    /// one. A missing file is created from its template first, so the
    /// editor is always pointed at a file that exists.
    pub(crate) fn open_in_external_editor(&self, file: &EditedFile) -> Result<bool, Box<dyn Error>> {
        let Some(editor) = self.config.editor_command() else { return Ok(false) };
        let path = file.path()?;
        if !path.exists() {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            std::fs::write(&path, file.template())?;
        }
        spawn_external_editor(editor, file.clone(), path, self.proxy.clone());
        Ok(true)
    }

    /// Puts the editor named by the `editor` key behind the pane that is
    /// already open. Nothing happens where the key names no such editor,
    /// and a child that will not start leaves the built-in editor in the
    /// pane, which is what was already there.
    #[cfg(feature = "external-editors")]
    pub(crate) fn start_editor_backend(&mut self, file: EditedFile) {
        let Some((kind, command)) = editor_backend::Kind::of(&self.config.editor_choice()) else {
            return;
        };
        let path = match file.path() {
            Ok(path) => path,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::cannot_find_file(file.name(), &error));
                return;
            }
        };
        // Both editors will happily open a path that does not exist, and
        // would then decide for themselves where it is created.
        if !path.exists() {
            let written = path
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| std::fs::write(&path, file.template()));
            if let Err(error) = written {
                crate::debug_log!("{}", crate::labels::diagnostics::cannot_create_file(file.name(), &error));
                return;
            }
        }
        let proxy = self.proxy.clone();
        let wake = std::sync::Arc::new(move || {
            let _ = proxy.send_event(UserEvent::EditorReported);
        });
        // The child opens where the last visit to the file left the cursor,
        // the way the built-in editor does.
        let place = self.views.state.editor(&file.view_key()).map(|spot| (spot.row, spot.col));
        match editor_backend::Backend::start(kind, &command, &path, place, wake) {
            Ok(backend) => {
                if let Some(inline) = &mut self.reader.editors.inline {
                    // The child's own write command stands where the
                    // built-in editor names its save key.
                    inline.editor.badge = Some(kind.save_hint().to_string());
                }
                self.reader.editors.backend =
                    Some(EditorBackend { backend, file, written: modified_at(&path) });
            }
            Err(error) => {
                // The pane is already open on the built-in editor, and an
                // editor that silently is not the one asked for is worse
                // than the reason it could not start. The header carries
                // it, the way a rules file's parse error does.
                crate::debug_log!("{}", crate::labels::diagnostics::cannot_start(&command.program, &error));
                if let Some(inline) = &mut self.reader.editors.inline {
                    inline.editor.title = lb::editor_failed(&command.program, error);
                }
                self.request_redraw();
            }
        }
    }

    /// Draws what the child editor last reported, applies a file it has
    /// written, and closes the pane once it has exited.
    #[cfg(feature = "external-editors")]
    pub(crate) fn read_editor_backend(&mut self) {
        let Some(running) = &mut self.reader.editors.backend else { return };
        let file = running.file.clone();
        let changed = running.backend.poll();
        let finished = running.backend.finished();
        if changed {
            if let Some(inline) = &mut self.reader.editors.inline {
                running.backend.show_in(&mut inline.editor);
            }
            self.request_redraw();
        }
        // A `:w` in the child reaches inboxctl as the file moving under
        // it. What it wrote is parsed and marked in the pane the way Cmd-S
        // marks the built-in editor's buffer: the header carries the
        // error, and every line it names is underlined.
        if let Ok(path) = file.path() {
            let now = modified_at(&path);
            let running = self.reader.editors.backend.as_mut().expect("checked above");
            if now.is_some() && now != running.written {
                running.written = now;
                match std::fs::read_to_string(&path) {
                    Ok(text) => {
                        if let Err(error) = self.apply_edited_text(file.clone(), text, OnDisk::Yes)
                        {
                            crate::debug_log!("{}", crate::labels::diagnostics::cannot_apply_edited(file.name(), &error));
                        }
                    }
                    Err(error) => {
                        crate::debug_log!("{}", crate::labels::diagnostics::cannot_read_edited(file.name(), &error));
                    }
                }
            }
        }
        // `:q` ends the child, and the pane goes with it.
        if finished {
            self.close_inline_editor();
        }
    }

    /// Hands the press to the child editor, where one has the pane. True
    /// when it took it, which is every press: the child owns the keys,
    /// including the ones that save and close.
    #[cfg(feature = "external-editors")]
    pub(crate) fn editor_backend_key(&mut self, press: &KeyPress) -> bool {
        self.sync_editor_controls();
        // A panel standing over the text owns the keyboard: the colour
        // picker is the pane's own and the child editor knows nothing of
        // it. What it writes is handed over afterwards.
        if self
            .reader.editors.inline
            .as_ref()
            .is_some_and(|inline| inline.editor.panel_open())
        {
            return false;
        }
        let Some(running) = &self.reader.editors.backend else {
            return false;
        };
        running.backend.take_press(press);
        true
    }

    #[cfg(not(feature = "external-editors"))]
    pub(crate) fn editor_backend_key(&mut self, _press: &KeyPress) -> bool {
        false
    }

    /// Whether a child editor has the pane.
    pub(crate) fn editor_backend_running(&self) -> bool {
        #[cfg(feature = "external-editors")]
        {
            self.reader.editors.backend.is_some()
        }
        #[cfg(not(feature = "external-editors"))]
        {
            false
        }
    }

    /// Ends the child editor, where one is running. Dropping it is what
    /// stops it; this is where the pane says it is done with it.
    pub(crate) fn stop_editor_backend(&mut self) {
        #[cfg(feature = "external-editors")]
        {
            self.reader.editors.backend = None;
        }
    }

    /// Puts the editor the `editor` key names behind a composer's body,
    /// where the body has just taken the focus and no child is running for
    /// it yet. The message is in no file, so it is written to one under
    /// the temporary directory for the child to hold.
    #[cfg(feature = "external-editors")]
    pub(crate) fn start_composer_backend(&mut self, at: ComposerAt) {
        if self.reader.editors.composer_backend.as_ref().is_some_and(|running| running.at == at) {
            return;
        }
        let Some((kind, command)) = editor_backend::Kind::of(&self.config.editor_choice()) else {
            return;
        };
        self.stop_composer_backend();
        let Some((_, editor)) = self.composer_at(at) else { return };
        let body = editor.text();
        let dir = std::env::temp_dir().join(format!(
            "inboxctl-message-{}-{}",
            std::process::id(),
            self.composer_scratch_count()
        ));
        // The name is what the child shows in its own bar, and what its
        // filetype detection reads.
        let scratch = dir.join("message.md");
        let written =
            std::fs::create_dir_all(&dir).and_then(|()| std::fs::write(&scratch, &body));
        if let Err(error) = written {
            crate::debug_log!("{}", crate::labels::diagnostics::cannot_put_message_file_edit(&error));
            return;
        }
        let proxy = self.proxy.clone();
        let wake = std::sync::Arc::new(move || {
            let _ = proxy.send_event(UserEvent::ComposerReported);
        });
        match editor_backend::Backend::start(kind, &command, &scratch, None, wake) {
            Ok(backend) => {
                let saved = std::fs::metadata(&scratch).and_then(|meta| meta.modified()).ok();
                self.reader.editors.composer_backend = Some(ComposerBackend { at, backend, scratch, saved });
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::cannot_start(&command.program, &error));
                let _ = std::fs::remove_dir_all(&dir);
            }
        }
    }

    /// A number no running composer editor is using, so two composers do
    /// not write over each other's file.
    #[cfg(feature = "external-editors")]
    pub(crate) fn composer_scratch_count(&self) -> u64 {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |since| since.as_millis() as u64)
    }

    /// Draws what the composer's child editor reported, and gives the body
    /// back to the composer once it has quit.
    #[cfg(feature = "external-editors")]
    pub(crate) fn read_composer_backend(&mut self) {
        let Some(running) = &mut self.reader.editors.composer_backend else { return };
        let at = running.at;
        let changed = running.backend.poll();
        let finished = running.backend.finished();
        // A save is when the body's links are read for files to attach:
        // the rewrite goes into the child's buffer, and a buffer rewritten
        // under someone still typing would be worse than one rewritten
        // under someone who just wrote it.
        let saved = !finished && running.saved_since();
        let body = saved.then(|| running.backend.state().lines.join("\n"));
        if changed
            && let Some(running) = self.reader.editors.composer_backend.take()
        {
            if let Some((_, editor)) = self.composer_at(at) {
                running.backend.show_in(editor);
            }
            self.reader.editors.composer_backend = Some(running);
        }
        if let Some(body) = body {
            let rewrites = self
                .composer_at(at)
                .map(|(compose, _)| compose.linked_rewrites(&body))
                .unwrap_or_default();
            if let Some(running) = &self.reader.editors.composer_backend {
                for edit in &rewrites {
                    running.backend.edit(edit);
                }
            }
        }
        // `:q` leaves the body; the message is not a file, so what the
        // child last reported is the text, and it stays in the composer.
        if finished {
            self.stop_composer_backend();
            if let Some((compose, _)) = self.composer_at(at) {
                compose.set_focus(compose::Focus::SaveDraft);
            }
        }
        self.redraw_composer(at);
    }

    /// Ends the composer's child editor, leaving its text in the body.
    /// Every way the child ends comes through here — `:q`, Send or Save
    /// Draft while it runs — so this is where the files the body links to
    /// are attached, whether or not the writer ever pressed `:w`.
    #[cfg(feature = "external-editors")]
    pub(crate) fn stop_composer_backend(&mut self) {
        let Some(running) = self.reader.editors.composer_backend.take() else { return };
        let at = running.at;
        drop(running);
        if let Some((compose, editor)) = self.composer_at(at) {
            editor.release();
            compose.attach_linked_files(editor);
        }
    }

    #[cfg(not(feature = "external-editors"))]
    pub(crate) fn stop_composer_backend(&mut self) {}

    /// Hands the press to the composer's child editor. True when one has
    /// the body, which is when it takes every key.
    #[cfg(feature = "external-editors")]
    pub(crate) fn composer_backend_key(&mut self, at: ComposerAt, press: &KeyPress) -> bool {
        self.sync_editor_controls();
        // `body_has_keys` and not the focus alone: the question a close
        // asks and the header picker take the keyboard off the form
        // while the focus stays where it was, and a press handed to the
        // child then is one the modal never sees.
        if self
            .composer_at(at)
            .is_none_or(|(compose, editor)| !compose.body_has_keys() || editor.panel_open())
        {
            return false;
        }
        let (mode, backend_at) = {
            let Some(running) = &self.reader.editors.composer_backend else {
                return false;
            };
            (running.backend.mode(), running.at)
        };
        if backend_at != at {
            return false;
        }
        // Tab walks the form. In an editor's normal mode nothing is being
        // typed, so the key is the form's; in insert mode it is a
        // character like any other and belongs to the editor.
        if press.named() == Some(NamedKey::Tab) && mode == editor_backend::Mode::Normal {
            return false;
        }
        // So do Ctrl-N and Ctrl-P: in normal mode they step to the next
        // and the previous field, wrapping like Tab.
        if let Some(step) = editor_backend::field_step(press, mode) {
            if let Some((compose, _)) = self.composer_at(at) {
                if step > 0 { compose.focus_next() } else { compose.focus_previous() }
            }
            self.redraw_composer(at);
            return true;
        }
        let Some(running) = &self.reader.editors.composer_backend else {
            return false;
        };
        running.backend.take_press(press);
        true
    }

    pub(crate) fn sync_editor_controls(&mut self) {
        #[cfg(feature = "external-editors")]
        {
            if let Some(window) = &self.surface.window {
                let composing = self
                    .reader.editors.composer_backend
                    .as_ref()
                    .is_some_and(|running| running.at == ComposerAt::Pane)
                    && self
                        .reader.compose
                        .as_ref()
                        .is_some_and(|composer| composer.state.focus == compose::Focus::Body);
                let allowed = self.reader.editors.backend.is_some() || composing;
                if self.reader.editors.ime_windows.contains(&window.id()) != allowed {
                    window.set_ime_allowed(allowed);
                    if allowed {
                        self.reader.editors.ime_windows.insert(window.id());
                    } else {
                        self.reader.editors.ime_windows.remove(&window.id());
                    }
                }
            }
            for (id, aux) in &self.aux {
                let composing = self
                    .reader.editors.composer_backend
                    .as_ref()
                    .is_some_and(|running| running.at == ComposerAt::Window(*id))
                    && aux
                        .compose
                        .as_ref()
                        .is_some_and(|compose| compose.focus == compose::Focus::Body);
                if self.reader.editors.ime_windows.contains(id) != composing {
                    aux.window.set_ime_allowed(composing);
                    if composing {
                        self.reader.editors.ime_windows.insert(*id);
                    } else {
                        self.reader.editors.ime_windows.remove(id);
                    }
                }
            }
            self.reader.editors.ime_windows.retain(|id| {
                self.surface.window.as_ref().is_some_and(|w| w.id() == *id) || self.aux.contains_key(id)
            });
            if self.reader.editors.backend.is_some() {
                let m = self.metrics();
                let rect = self.dynamic_rect();
                if let (Some(inline), Some(running)) =
                    (&mut self.reader.editors.inline, &self.reader.editors.backend)
                {
                    running.backend.fit(&mut inline.editor, rect, &m, &self.text);
                }
            }
            let at = self.reader.editors.composer_backend.as_ref().map(|running| running.at);
            let action = match at {
                Some(ComposerAt::Pane) => {
                    let m = self.metrics();
                    let rect = self.dynamic_rect();
                    self.reader.compose.as_mut().map(|composer| {
                        let body = compose::layout_in(
                            &composer.state,
                            &composer.editor,
                            rect,
                            &m,
                            &self.text,
                        )
                        .body;
                        (
                            composer.editor.backend_dimensions(body, &m, &self.text),
                            composer.editor.take_selection(),
                        )
                    })
                }
                Some(ComposerAt::Window(id)) => self.aux.get_mut(&id).and_then(|aux| {
                    let m = UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
                    let rect = aux.full_rect();
                    let compose = aux.compose.as_ref()?;
                    let body = compose::layout_in(compose, &aux.editor, rect, &m, &self.text).body;
                    Some((
                        aux.editor.backend_dimensions(body, &m, &self.text),
                        aux.editor.take_selection(),
                    ))
                }),
                None => None,
            };
            if let (Some(((rows, columns), caret)), Some(running)) =
                (action, &self.reader.editors.composer_backend)
            {
                running.backend.resize(rows, columns);
                if let Some(caret) = caret {
                    running.backend.select(caret);
                }
            }
        }
    }

    /// Hands the child editor whatever a panel over the pane wrote. The
    /// panel edits the pane's own copy of the buffer, and the child owns
    /// the real one.
    pub(crate) fn forward_panel_edit(&mut self) {
        #[cfg(feature = "external-editors")]
        {
            if let (Some(inline), Some(running)) = (&mut self.reader.editors.inline, &self.reader.editors.backend) {
                running.backend.take_panel_edit(&mut inline.editor);
            }
            let edit = self
                .composer_at(ComposerAt::Pane)
                .and_then(|(_, editor)| editor.take_edit());
            if let Some(edit) = edit
                && let Some(running) = &self.reader.editors.composer_backend
            {
                running.backend.edit(&edit);
            }
        }
    }

    #[cfg(not(feature = "external-editors"))]
    pub(crate) fn composer_backend_key(&mut self, _at: ComposerAt, _press: &KeyPress) -> bool {
        false
    }

    /// Starts or ends the composer's child editor to follow the form's
    /// focus. An editor keeps its buffer and undo history while another field is focused.
    pub(crate) fn follow_composer_focus(&mut self, at: ComposerAt) {
        #[cfg(feature = "external-editors")]
        {
            let on_body = self
                .composer_at(at)
                .is_some_and(|(compose, _)| compose.focus == compose::Focus::Body);
            if on_body {
                self.start_composer_backend(at);
            }
        }
        #[cfg(not(feature = "external-editors"))]
        let _ = at;
    }
}
