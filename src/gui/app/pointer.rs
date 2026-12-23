use super::*;

/// Where the pointer is, what it looks like, and what it is dragging.
pub(crate) struct Pointer {
    pub(crate) at: (f64, f64),
    pub(crate) icon: CursorIcon,
    pub(crate) splitter: Option<Splitter>,
    /// The pane whose scrollbar thumb is being dragged.
    pub(crate) scrollbar: Option<Content>,
}

impl App {
    /// Whether the pointer rests on a link (`Some(true)`) or selectable
    /// text (`Some(false)`) in the body pane.
    pub(crate) fn body_hover(&mut self) -> Option<bool> {
        let (x, y) = self.input.pointer.at;
        let metrics = self.metrics();
        if self.over_dynamic(x, y) {
            if self.reader.compose.is_some() || self.reader.editors.inline.is_some() {
                return Some(false);
            }
            let rect = self.dynamic_rect();
            if let Some(links) = &mut self.reader.links {
                return Some(links.hover(x, y, rect, &metrics, &self.text));
            }
            return Some(false);
        }
        if self.content_at(x, y) != Some(Content::Pane(Pane::Message)) {
            return None;
        }
        let rect = self.pane_rect(Pane::Message);
        self.reader.body.hover(x, y, rect, &metrics, &self.text)
    }

    /// True while the pointer rests on the splitter between a pane
    /// composer's form and its preview, or is dragging it.
    pub(crate) fn compose_splitter_hovered(&self) -> bool {
        let Some(composer) = &self.reader.compose else { return false };
        if composer.state.dragging_split() {
            return true;
        }
        let (x, y) = self.input.pointer.at;
        let rect = self.dynamic_rect();
        if !rect.contains(x, y) {
            return false;
        }
        let metrics = self.metrics();
        let layout =
            compose::layout_in(&composer.state, &composer.editor, rect, &metrics, &self.text);
        layout.on_splitter(x, y, &metrics)
    }

    pub(crate) fn update_cursor_icon(&mut self) {
        if self.surface.window.is_none() {
            return;
        }
        let frame = self.frame();
        let hovered = self.input.pointer.splitter.or_else(|| frame.splitter_at(self.input.pointer.at.0, self.input.pointer.at.1));
        let icon = match hovered {
            _ if self.input.selection.selecting() => CursorIcon::Text,
            _ if self.compose_splitter_hovered() => CursorIcon::ColResize,
            Some(splitter) if frame.is_vertical(splitter) => CursorIcon::ColResize,
            Some(_) => CursorIcon::RowResize,
            None if self.list.messages.dragging_column() || self.over_message_column() => {
                CursorIcon::ColResize
            }
            None => match self.body_hover() {
                Some(true) => CursorIcon::Pointer,
                Some(false) => CursorIcon::Text,
                None => CursorIcon::Default,
            },
        };
        // Called on every pointer move; only changes go to AppKit.
        if icon != self.input.pointer.icon
            && let Some(window) = &self.surface.window
        {
            self.input.pointer.icon = icon;
            window.set_cursor(icon);
        }
    }

    pub(crate) fn pressed(&mut self) -> Result<(), Box<dyn Error>> {
        let (x, y) = self.input.pointer.at;
        // A child editor in the composer holds the keyboard, so a click
        // that moved the selection behind it would leave the window in two
        // places at once: the list walked by a pointer the keys cannot
        // follow. The composer keeps the window until it is done with it.
        if self.composer_holds(ComposerAt::Pane)
            && !self.dynamic_rect().contains(x, y)
        {
            return Ok(());
        }
        // Any press drops the last screen selection and marks where a drag
        // would start from. It is disarmed below if a widget takes the
        // press for a drag of its own — a splitter, a scrollbar, a column
        // edge, or text that holds its own selection.
        if self.input.selection.clear() {
            self.request_redraw();
        }
        self.input.selection.armed_at(x, y);
        let window = self.window_rect();
        let metrics = self.metrics();
        if let Some(message_box) = self.sheets.message_box.as_mut() {
            if message_box.click(&self.text, x, y, window, &metrics) == MessageBoxAction::Close {
                self.sheets.message_box = None;
                self.request_redraw();
            }
            return Ok(());
        }
        if let Some(notice) = self.sheets.notice.as_mut() {
            if notice.click(x, y, window, &metrics) != ConfirmClick::Inside {
                self.sheets.notice = None;
            }
            self.request_redraw();
            return Ok(());
        }
        if let Some(wizard) = self.sheets.wizard.as_mut() {
            let action = wizard.click(&self.text, x, y, window, &metrics);
            self.take_wizard_action(action);
            return Ok(());
        }
        if self.dialog.is_some() {
            let answer = self.dialog.as_mut().expect("checked above").click(x, y, window, &metrics);
            self.answer_dialog(answer)?;
            // A click a dialog passes on is still the dialog's.
            self.request_redraw();
            return Ok(());
        }
        // Ahead of the panes: the pill lies over the list's title bar, and
        // a press on it with a composer open is no leaving of that composer.
        if self.stash_pill_rect().is_some_and(|pill| pill.contains(x, y)) {
            self.toggle_stash();
            return Ok(());
        }
        if let Some(splitter) = self.frame().splitter_at(x, y) {
            self.input.pointer.splitter = Some(splitter);
            self.input.selection.clear();
            return Ok(());
        }
        // The composer in the message pane answers the presses inside
        // it. One outside is the writer leaving it: see below.
        if self.reader.compose.is_some() && self.over_dynamic(x, y) {
            let metrics = self.metrics();
            let rect = self.dynamic_rect();
            let composer = self.reader.compose.as_mut().expect("checked above");
            let handled = compose::press(
                &mut composer.state,
                &mut composer.editor,
                x,
                y,
                rect,
                &metrics,
                &self.text,
            );
            if handled.scroll_drag {
                self.input.pointer.scrollbar = Some(Content::Dynamic(Dynamic::NewMessage));
            }
            if handled.format_changed {
                remember_composer(&composer.state);
            }
            if handled.grabbed {
                self.input.selection.clear();
            }
            if handled.redraw {
                self.request_redraw();
            }
            self.forward_panel_edit();
            self.follow_composer_focus(ComposerAt::Pane);
            self.composer_answered(ComposerAt::Pane, handled.picked, handled.identity_chosen, handled.finished);
            return Ok(());
        }
        // A press in one of the other panes is the writer leaving the
        // composer: what was written is kept as a draft without asking,
        // and the press lands where it was aimed. The composer goes when
        // the store has the draft, and stays behind the reason when it
        // cannot take it.
        if matches!(self.content_at(x, y), Some(Content::Pane(_)))
            && let Some(composer) = &self.reader.compose
            && let Some(action) = composer.state.leave(&composer.editor.text())
        {
            self.finish_compose(ComposerAt::Pane, action);
        }
        // A press in one of the other panes is the reader leaving the
        // editor: it goes, the way Escape closes it, and the press then
        // lands on the pane it was aimed at. What was typed is saved on
        // the way out.
        if self.reader.editors.inline.is_some() && matches!(self.content_at(x, y), Some(Content::Pane(_)))
        {
            self.close_inline_editor();
        }
        let metrics = self.metrics();
        if let Some(content) = self.content_at(x, y) {
            match content {
                Content::Pane(Pane::Folders) => self.sidebar.focus = SidebarFocus::Folders,
                Content::Pane(Pane::Tags) => self.sidebar.focus = SidebarFocus::Tags,
                _ => {}
            }
            let rect = self.content_rect(content);
            let on_scrollbar = match content {
                Content::Pane(Pane::Folders) => self.sidebar.folders.scrollbar_pressed(x, y, rect, &metrics),
                Content::Pane(Pane::Tags) => self.sidebar.tags.scrollbar_pressed(x, y, rect, &metrics),
                Content::Pane(Pane::MessageList) => {
                    self.list.messages.scrollbar_pressed(x, y, rect, &metrics)
                }
                Content::Pane(Pane::Message) => self.reader.body.scrollbar_pressed(x, y, rect, &metrics),
                Content::Dynamic(Dynamic::Links) => match &mut self.reader.links {
                    Some(links) => links.scrollbar_pressed(x, y, rect, &metrics, &self.text),
                    None => false,
                },
                // The composer answered the press above, before the panes
                // were asked at all.
                Content::Dynamic(Dynamic::NewMessage) => false,
                Content::Dynamic(_) => match &mut self.reader.editors.inline {
                    Some(inline) => {
                        inline.editor.scrollbar_pressed(x, y, rect, &metrics, &self.text)
                    }
                    None => false,
                },
            };
            if on_scrollbar {
                self.input.pointer.scrollbar = Some(content);
                self.input.selection.clear();
                self.request_redraw();
                return Ok(());
            }
        }
        match self.content_at(x, y) {
            Some(Content::Pane(Pane::Folders)) => {
                let rect = self.pane_rect(Pane::Folders);
                match self.sidebar.folders.click(x, y, rect, &metrics) {
                    Some(TreeClick::Selected(path)) => self.show_folder(&path)?,
                    Some(TreeClick::StateChanged) => self.save_folder_state(),
                    None => {}
                }
            }
            Some(Content::Pane(Pane::Tags)) => {
                let rect = self.pane_rect(Pane::Tags);
                if let Some(TreeClick::Selected(tag)) = self.sidebar.tags.click(x, y, rect, &metrics) {
                    self.show_tag(&tag)?;
                }
            }
            Some(Content::Pane(Pane::MessageList)) => {
                let rect = self.pane_rect(Pane::MessageList);
                if self.send_drafts_rect().is_some_and(|button| button.contains(x, y)) {
                    return self.send_mcp_drafts();
                }
                // A press on a column boundary resizes instead of selecting.
                if self.list.messages.column_pressed(x, y, rect, &metrics, &self.text) {
                    self.input.selection.clear();
                } else if self.list.messages.title_pressed(x, y, rect, &metrics) {
                    if self.list.search.input.is_none() {
                        self.begin_search();
                    }
                    self.list.search.send_focused = false;
                } else if let Some(id) = self.list.messages.click(x, y, rect, &metrics) {
                    // A message picked from a live search takes the query
                    // as typed, the way Enter would.
                    if self.list.search.input.is_some() {
                        self.submit_search()?;
                    }
                    self.list.reveal = None;
                    self.show_message(id);
                }
            }
            Some(Content::Dynamic(Dynamic::Links)) if self.reader.links.is_some() => {
                let rect = self.dynamic_rect();
                let links = self.reader.links.as_mut().expect("checked above");
                if links.pressed(x, y, rect, &metrics, &self.text) {
                    self.input.selection.clear();
                }
            }
            Some(Content::Dynamic(_)) if self.reader.editors.inline.is_some() => {
                let rect = self.dynamic_rect();
                let inline = self.reader.editors.inline.as_mut().expect("checked above");
                if inline.editor.click(x, y, rect, &metrics, &self.text) {
                    self.input.selection.clear();
                }
                self.forward_panel_edit();
            }
            Some(Content::Dynamic(_)) => {}
            Some(Content::Pane(Pane::Message)) => {
                let rect = self.pane_rect(Pane::Message);
                // A button first: it is drawn over the header strip, so
                // the text hit test underneath must not take the press.
                if !self.reader.body.button_pressed(x, y, rect, &metrics, &self.text)
                    && !self.reader.body.load_images_pressed(x, y, rect, &metrics)
                    && !self.reader.body.format_toggle_pressed(x, y, rect, &metrics)
                    && !self.reader.body.attachment_pressed(x, y, rect, &metrics, &self.text)
                    && self.reader.body.text_pressed(x, y, rect, &metrics, &self.text)
                {
                    self.input.selection.clear();
                }
            }
            None => {}
        }
        self.request_redraw();
        Ok(())
    }

    pub(crate) fn scrolled(&mut self, delta: MouseScrollDelta, phase: TouchPhase) {
        // A selection marks points on screen, and the wheel moves the text
        // out from under them: what it marked is gone, so it goes too.
        self.input.selection.clear();
        // The modal owns input while open; the panes beneath must not move.
        // The still under it would not move with them either.
        if self.modal_up() {
            return;
        }
        let metrics = self.metrics();
        let (pixels, sideways) = match delta {
            MouseScrollDelta::LineDelta(columns, lines) => (
                f64::from(lines) * metrics.row_height,
                f64::from(columns) * metrics.row_height,
            ),
            MouseScrollDelta::PixelDelta(position) => (position.y, position.x),
        };
        let (x, y) = self.input.pointer.at;
        match self.content_at(x, y) {
            Some(Content::Pane(Pane::Folders)) => {
                let rect = self.pane_rect(Pane::Folders);
                self.sidebar.folders.scroll_by(pixels, rect, &metrics);
            }
            Some(Content::Pane(Pane::Tags)) => {
                let rect = self.pane_rect(Pane::Tags);
                self.sidebar.tags.scroll_by(pixels, rect, &metrics);
            }
            Some(Content::Pane(Pane::MessageList)) => {
                let rect = self.pane_rect(Pane::MessageList);
                self.list.messages.scroll_wheel(
                    pixels,
                    sideways,
                    phase == TouchPhase::Started,
                    Instant::now(),
                    rect,
                    &metrics,
                    &self.text,
                );
            }
            Some(Content::Pane(Pane::Message)) => {
                let rect = self.pane_rect(Pane::Message);
                self.reader.body.scroll_by(pixels, rect, &metrics);
            }
            Some(Content::Dynamic(_)) => {
                let rect = self.dynamic_rect();
                match &mut self.reader.compose {
                    // The webview scrolls the preview itself; the wheel
                    // over the canvas only drives the body under it.
                    Some(composer) => {
                        let layout = compose::layout_in(
                            &composer.state,
                            &composer.editor,
                            rect,
                            &metrics,
                            &self.text,
                        );
                        if layout.body.contains(x, y) {
                            composer.editor.scroll_by(
                                pixels,
                                layout.body,
                                &metrics,
                                &self.text,
                            );
                        }
                    }
                    None => match (&mut self.reader.editors.inline, &mut self.reader.links) {
                        (Some(inline), _) => {
                            inline.editor.scroll_by(pixels, rect, &metrics, &self.text)
                        }
                        (None, Some(links)) => {
                            links.scroll_by(pixels, rect, &metrics, &self.text)
                        }
                        (None, None) => {}
                    },
                }
            }
            None => return,
        }
        self.request_redraw();
    }

    /// The diagnostics the app has written this session, oldest first.
    /// Read-only, and refreshed from the buffer as more arrive.
    /// Takes the next frame the window paints and writes it to a file.
    ///
    /// The frame already on the canvas would be quicker to write, but it is
    /// the frame before whatever moved the window last — asking for a
    /// repaint costs a few milliseconds and gets the frame that was meant.
    /// The pointer moved to `position`, in physical pixels.
    ///
    /// Split from the window event so the control socket can put the
    /// pointer somewhere before it presses, and so a scripted hover is the
    /// hover a hand makes rather than a second reading of the same
    /// geometry.
    pub(crate) fn cursor_moved(&mut self, position: winit::dpi::PhysicalPosition<f64>) {
            self.input.pointer.at = (position.x, position.y);
            if let Some(splitter) = self.input.pointer.splitter {
                let (width, height) = self.frame_size();
                let scale = self.surface.scale;
                self.layout.drag_to(splitter, position.x, position.y, width, height, scale);
                self.request_redraw();
            }
            if self.reader.compose.as_ref().is_some_and(|c| c.state.dragging_split()) {
                let metrics = self.metrics();
                let rect = self.dynamic_rect();
                let composer = self.reader.compose.as_mut().expect("checked above");
                if composer.state.drag_split_to(position.x, rect, &metrics) {
                    self.request_redraw();
                }
            }
            if self.list.messages.dragging_column() {
                let metrics = self.metrics();
                let rect = self.pane_rect(Pane::MessageList);
                self.list.messages.column_dragged(position.x, rect, &metrics, &self.text);
                self.request_redraw();
            }
            if let Some(content) = self.input.pointer.scrollbar {
                let metrics = self.metrics();
                let rect = self.content_rect(content);
                match content {
                    Content::Pane(Pane::Folders) => {
                        self.sidebar.folders.scrollbar_dragged(position.y, rect, &metrics)
                    }
                    Content::Pane(Pane::Tags) => {
                        self.sidebar.tags.scrollbar_dragged(position.y, rect, &metrics)
                    }
                    Content::Pane(Pane::MessageList) => {
                        self.list.messages.scrollbar_dragged(position.y, rect, &metrics)
                    }
                    Content::Pane(Pane::Message) => {
                        self.reader.body.scrollbar_dragged(position.y, rect, &metrics)
                    }
                    Content::Dynamic(_) => match (&mut self.reader.compose, &mut self.reader.editors.inline) {
                        (Some(composer), _) => {
                            let body = compose::layout_in(
                                &composer.state,
                                &composer.editor,
                                rect,
                                &metrics,
                                &self.text,
                            )
                            .body;
                            composer.editor.scrollbar_dragged(
                                position.y,
                                body,
                                &metrics,
                                &self.text,
                            );
                        }
                        (None, Some(inline)) => inline.editor.scrollbar_dragged(
                            position.y,
                            rect,
                            &metrics,
                            &self.text,
                        ),
                        (None, None) => if let Some(links) = &mut self.reader.links {
                            links.scrollbar_dragged(
                                position.y,
                                rect,
                                &metrics,
                                &self.text,
                            )
                        },
                    },
                }
                self.request_redraw();
            }
            if self.reader.compose.as_ref().is_some_and(|c| c.editor.selecting()) {
                let metrics = self.metrics();
                let rect = self.dynamic_rect();
                let composer = self.reader.compose.as_mut().expect("checked above");
                let body = compose::layout_in(
                    &composer.state,
                    &composer.editor,
                    rect,
                    &metrics,
                    &self.text,
                )
                .body;
                if composer.editor.drag_to(position.x, position.y, body, &metrics, &self.text)
                {
                    self.request_redraw();
                }
            } else if self.reader.editors.inline.as_ref().is_some_and(|inline| inline.editor.selecting()) {
                let metrics = self.metrics();
                let rect = self.dynamic_rect();
                let inline = self.reader.editors.inline.as_mut().expect("checked above");
                if inline.editor.drag_to(position.x, position.y, rect, &metrics, &self.text) {
                    self.request_redraw();
                }
            } else if self.reader.body.selecting() {
                let metrics = self.metrics();
                let rect = self.pane_rect(Pane::Message);
                if self.reader.body.text_dragged(position.x, position.y, rect, &metrics, &self.text) {
                    self.request_redraw();
                }
            } else if self.input.pointer.splitter.is_none()
                && self.input.pointer.scrollbar.is_none()
                && !self.list.messages.dragging_column()
                && self.input.selection.drag_to(position.x, position.y)
            {
                self.request_redraw();
            }
            self.update_cursor_icon();
    }

    /// The left button went down over the main window.
    pub(crate) fn left_pressed(&mut self) -> Result<(), Box<dyn Error>> {
        self.pressed()
    }

    /// The left button came up over the main window: whatever was being
    /// dragged is put down, and whatever the release landed on is opened.
    /// Split from the window event for the same reason as
    /// [`Self::cursor_moved`].
    pub(crate) fn left_released(&mut self) {
        let moved_splitter = self.input.pointer.splitter.take().is_some();
        let moved_column = self.list.messages.column_released();
        if moved_column {
            self.request_redraw();
        }
        if moved_splitter || moved_column {
            self.save_layout_state();
        }
        if let Some(content) = self.input.pointer.scrollbar.take() {
            match content {
                Content::Pane(Pane::Folders) => self.sidebar.folders.scrollbar_released(),
                Content::Pane(Pane::Tags) => self.sidebar.tags.scrollbar_released(),
                Content::Pane(Pane::MessageList) => {
                    self.list.messages.scrollbar_released()
                }
                Content::Pane(Pane::Message) => self.reader.body.scrollbar_released(),
                Content::Dynamic(_) => {
                    match (&mut self.reader.compose, &mut self.reader.editors.inline) {
                        (Some(composer), _) => composer.editor.scrollbar_released(),
                        (None, Some(inline)) => inline.editor.scrollbar_released(),
                        (None, None) => if let Some(links) = &mut self.reader.links { links.scrollbar_released() },
                    }
                }
            }
            self.request_redraw();
        }
        if let Some(composer) = &mut self.reader.compose {
            composer.editor.mouse_released();
            // Where the reader left the splitter is where the
            // next composer opens it.
            if composer.state.end_split_drag() {
                remember_composer(&composer.state);
            }
        }
        if let Some(inline) = &mut self.reader.editors.inline {
            inline.editor.mouse_released();
        }
        {
            let metrics = self.metrics();
            // The links view is drawn over the message pane and is the one
            // thing here measured against its own rect; the message's own
            // targets are measured against the pane, the way the press that
            // opened them was.
            let rect = self.content_rect(released_over(self.reader.links.is_some()));
            let (x, y) = self.input.pointer.at;
            if let Some(links) = &mut self.reader.links {
                let opened = links
                    .released(x, y, rect, &metrics, &self.text)
                    .map(str::to_string);
                // The row was the reason the pane was open, so
                // handing its address over is the end of it:
                // the message comes back under the browser.
                if let Some(url) = opened {
                    platform::open_external(&url);
                    self.close_links();
                }
            } else if let Some(index) =
                self.reader.body.button_released(x, y, rect, &metrics, &self.text)
            {
                self.press_button(index);
            } else if let Some(target) =
                self.reader.body.attachment_released(x, y, rect, &metrics, &self.text)
            {
                self.save_attachment(target);
            } else if self.reader.body.selecting()
                && let Some(url) =
                    self.reader.body.text_released(x, y, rect, &metrics, &self.text)
            {
                platform::open_external(&url);
            }
        }
        self.input.selection.released();
        self.update_cursor_icon();
    }

    /// A file dropped on a window is attached to the composer that window
    /// holds. Nothing else in the app takes a dropped file, and a message
    /// already on the wire takes none: what is going out is settled.
    pub(crate) fn dropped_file(&mut self, at: ComposerAt, path: &std::path::Path) {
        let Some((compose, _)) = self.composer_at(at) else { return };
        if compose.sending() || !compose.attach_path(path) {
            return;
        }
        self.redraw_composer(at);
    }
}

/// What a release over the message pane lands in: the links view while it
/// stands open over the pane, and the pane itself the rest of the time.
/// The attachment names and the addresses in the body are laid out in the
/// pane's rect, so a release read against any other rect misses them and
/// the click is lost.
pub(crate) fn released_over(links_open: bool) -> Content {
    if links_open { Content::Dynamic(Dynamic::Links) } else { Content::Pane(Pane::Message) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A press on an attachment name is measured against the message
    /// pane, so the release that completes it must be measured against the
    /// same rect. Reading it against the view opened over the pane loses
    /// every attachment and body-link click while no such view is open.
    #[test]
    fn a_release_over_the_message_falls_to_the_pane_unless_the_links_view_is_open() {
        assert_eq!(released_over(false), Content::Pane(Pane::Message));
        assert_eq!(released_over(true), Content::Dynamic(Dynamic::Links));
    }
}
