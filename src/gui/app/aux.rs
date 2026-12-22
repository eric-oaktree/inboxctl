use super::*;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum AuxKind {
    Compose,
    Shortcuts,
    Debug,
    SlowQueries,
    Help,
    About,
}

impl AuxKind {
    /// What the remembered places file this window's editor under; `None`
    /// for the windows whose editor holds nothing to return to.
    pub(crate) fn view_key(self) -> Option<&'static str> {
        match self {
            Self::Shortcuts => Some("shortcuts"),
            Self::Debug => Some("debug"),
            Self::SlowQueries => Some("slow_queries"),
            Self::Compose | Self::Help | Self::About => None,
        }
    }

    /// What the remembered geometry files this window's size and place
    /// under; `None` for the windows that always open at their default
    /// size.
    pub(crate) fn geometry_key(self) -> Option<&'static str> {
        match self {
            Self::Compose => Some("compose"),
            Self::Help => Some("help"),
            Self::Shortcuts | Self::Debug | Self::SlowQueries | Self::About => None,
        }
    }
}

/// A secondary window: its own surface, canvas and scale, with an editor
/// as its sole content.
pub(crate) struct AuxWindow {
    pub(crate) kind: AuxKind,
    pub(crate) window: Arc<Window>,
    pub(crate) presenter: Presenter,
    pub(crate) canvas: Canvas,
    pub(crate) scale: f64,
    pub(crate) editor: EditorView,
    pub(crate) cursor: (f64, f64),
    /// What the pointer currently shows over this window.
    pub(crate) cursor_icon: CursorIcon,
    /// True while the editor's scrollbar thumb is being dragged.
    pub(crate) scroll_dragging: bool,
    /// Selection over whatever this window drew — its labels, its form
    /// rows, the text of a dialog — beside the editor's own.
    pub(crate) screen_text: ScreenSelection,
    /// The New Message form around the editor; `None` for every other kind.
    pub(crate) compose: Option<ComposeState>,
    /// The topic list and rendered topic; `None` for every other kind.
    pub(crate) help: Option<HelpView>,
}

impl AuxWindow {
    /// Puts the signature of a newly chosen identity into the body, in
    /// place of the one the identity before it left there. The form and
    /// the body are separate halves of this window — the form settles
    /// which identity is in force, the editor holds the text — so this is
    /// where the two meet. Does nothing until an identity changes.
    pub(crate) fn take_identity_signature(&mut self) {
        let Some(compose) = &mut self.compose else { return };
        compose::take_identity_signature(compose, &mut self.editor);
    }

    pub(crate) fn full_rect(&self) -> draw::Rect {
        draw::Rect {
            x: 0.0,
            y: 0.0,
            w: self.canvas.width as f64,
            h: self.canvas.height as f64,
        }
    }

    /// The composer's layout for this frame, or `None` in a window that is
    /// not a composer.
    pub(crate) fn compose_layout(
        &self,
        m: &UiMetrics,
        measure: &dyn widgets::editor::Measure,
    ) -> Option<ComposeLayout> {
        let compose = self.compose.as_ref()?;
        let rendering = compose.rendering(&self.editor.text());
        Some(ComposeLayout::new(self.full_rect(), m, measure, compose, rendering))
    }

    /// Where the window's `EditorView` draws: the whole window, except in
    /// a composer, where the form claims the space around the body.
    pub(crate) fn editor_rect(&self, m: &UiMetrics, measure: &dyn widgets::editor::Measure) -> draw::Rect {
        match self.compose_layout(m, measure) {
            Some(layout) => layout.body,
            None => self.full_rect(),
        }
    }

    /// Points the pointer at what it can grab: the composer's splitter
    /// resizes, everything else keeps the default. Only changes go to the
    /// platform; this runs on every pointer move.
    pub(crate) fn update_cursor_icon(&mut self, icon: CursorIcon) {
        if icon != self.cursor_icon {
            self.cursor_icon = icon;
            self.window.set_cursor(icon);
        }
    }
}

impl App {
    /// Builds the menu bar, its items naming the keys the keymap binds.
    /// Built again when `[keys]` changes, so the names stay true.
    pub(crate) fn install_menu(&self) {
        let proxy = self.proxy.clone();
        platform::menu::install(&self.input.keymap, move |command| {
            if proxy.send_event(UserEvent::Menu(command)).is_err() {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_menu_command_dropped_event_loop());
            }
        });
    }

    pub(crate) fn open_shortcuts_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(aux) = self.aux.values().find(|aux| aux.kind == AuxKind::Shortcuts) {
            aux.window.focus_window();
            return Ok(());
        }
        let mut editor = EditorView::new(lb::PANE_SHORTCUTS.to_string(), &help::shortcuts(&self.input.keymap))
            .read_only()
            .with_highlighter(widgets::shortcuts_syntax::spans)
            .with_badge(help::search_hint().to_string());
        if let Some(spot) = AuxKind::Shortcuts.view_key().and_then(|key| self.views.state.editor(key)) {
            editor.restore(spot.row, spot.col, spot.scroll);
        }
        self.open_aux(event_loop, AuxKind::Shortcuts, lb::WINDOW_SHORTCUTS, editor).map(|_| ())
    }

    /// The bundled documentation: topics on the left, the topic rendered
    /// on the right.
    pub(crate) fn open_help_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(aux) = self.aux.values().find(|aux| aux.kind == AuxKind::Help) {
            aux.window.focus_window();
            return Ok(());
        }
        // The window draws its own two panes; the editor every aux window
        // carries goes unused here.
        let editor = EditorView::new(String::new(), "").read_only();
        let id = self.open_aux(event_loop, AuxKind::Help, lb::WINDOW_HELP, editor)?;
        let mut view = HelpView::new(&self.input.keymap);
        if let Some(spot) = self.views.state.help() {
            view.restore(&spot.topic, spot.scroll);
        }
        self.aux.get_mut(&id).expect("just inserted").help = Some(view);
        Ok(())
    }

    /// What this copy is: the version, its license, and the licenses of
    /// what it is built on. The help browser over pages of
    /// its own.
    pub(crate) fn open_about_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(aux) = self.aux.values().find(|aux| aux.kind == AuxKind::About) {
            aux.window.focus_window();
            return Ok(());
        }
        let editor = EditorView::new(String::new(), "").read_only();
        let id = self.open_aux(event_loop, AuxKind::About, lb::WINDOW_ABOUT, editor)?;
        self.aux.get_mut(&id).expect("just inserted").help = Some(HelpView::with_topics(about::topics()));
        Ok(())
    }

    pub(crate) fn open_debug_window(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn Error>> {
        if let Some(aux) = self.aux.values().find(|aux| aux.kind == AuxKind::Debug) {
            aux.window.focus_window();
            return Ok(());
        }
        self.debug_revision = crate::debug_log::revision();
        let mut editor =
            EditorView::new(lb::PANE_DEBUG.to_string(), &crate::debug_log::text()).read_only();
        // A window opened for the first time this session shows the newest
        // messages; one opened again returns to the message being read.
        match AuxKind::Debug.view_key().and_then(|key| self.views.state.editor(key)) {
            Some(spot) => editor.restore(spot.row, spot.col, spot.scroll),
            None => editor.cursor_to_end(),
        }
        self.open_aux(event_loop, AuxKind::Debug, lb::WINDOW_DEBUG, editor).map(|_| ())
    }

/// The slow query log, read again each time the window is opened or
/// brought forward.
pub(crate) fn open_slow_query_window(
    &mut self,
    event_loop: &ActiveEventLoop,
) -> Result<(), Box<dyn Error>> {
    let text = self.slow_query_text();
    if let Some(aux) = self.aux.values_mut().find(|aux| aux.kind == AuxKind::SlowQueries) {
        aux.editor.set_text(&text);
        aux.window.focus_window();
        aux.window.request_redraw();
        return Ok(());
    }
    let mut editor = EditorView::new(lb::PANE_SLOW_QUERIES.to_string(), &text).read_only();
    if let Some(spot) = AuxKind::SlowQueries.view_key().and_then(|key| self.views.state.editor(key)) {
        editor.restore(spot.row, spot.col, spot.scroll);
    }
    self.open_aux(event_loop, AuxKind::SlowQueries, lb::WINDOW_SLOW_QUERIES, editor).map(|_| ())
}

fn slow_query_text(&self) -> String {
    match self.store.slow_queries() {
        Ok(entries) => crate::gui::slow_query_log::text(&entries),
        Err(error) => {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_read_slow_queries(&error));
            String::new()
        }
    }
}

    /// Hands the index rebuild to the write worker: the pass reads every
    /// stored message, which the event-loop thread must not wait on.
    pub(crate) fn rebuild_search_index(&mut self) {
        crate::debug_log!("{}", crate::labels::diagnostics::REBUILDING_SEARCH_INDEX);
        let _ = self.workers.store_write.send(StoreWrite::RebuildSearchIndex);
    }

    /// Reports the rebuild in the debug log and reads the open list again,
    /// so rows that matched only through stale entries drop out of it.
    pub(crate) fn search_index_rebuilt(&mut self, outcome: Result<Duration, String>) {
        match outcome {
            Ok(took) => {
                crate::debug_log!(
                    "{}",
                    crate::labels::diagnostics::search_index_rebuilt(took.as_secs_f64())
                );
                if let Err(error) = self.refresh_current_collection() {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_reload_sidebar(&error));
                }
            }
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_search_index_not_rebuilt(&error));
            }
        }
        self.request_redraw();
    }

    /// Pulls newly recorded messages into an open debug window. Called on
    /// the way back to idle, so a window left open keeps up with the log.
    pub(crate) fn refresh_debug_window(&mut self) {
        let revision = crate::debug_log::revision();
        if revision == self.debug_revision {
            return;
        }
        self.debug_revision = revision;
        let Some(aux) = self.aux.values_mut().find(|aux| aux.kind == AuxKind::Debug) else {
            return;
        };
        let at_end = aux.editor.cursor_at_last_line();
        aux.editor.set_text(&crate::debug_log::text());
        // A reader who had not scrolled away stays pinned to the newest
        // message; one who scrolled back keeps their place.
        if at_end {
            aux.editor.cursor_to_end();
        }
        aux.window.request_redraw();
    }

    pub(crate) fn open_aux(
        &mut self,
        event_loop: &ActiveEventLoop,
        kind: AuxKind,
        title: &str,
        editor: EditorView,
    ) -> Result<WindowId, Box<dyn Error>> {
        let geometry = kind
            .geometry_key()
            .and_then(|key| window_state::load_aux(key).unwrap_or_default());
        let attributes = Window::default_attributes()
            .with_title(title)
            .with_inner_size(LogicalSize::new(700.0, 500.0));
        let attributes = match geometry {
            Some(geometry) => attributes
                .with_inner_size(LogicalSize::new(geometry.width, geometry.height))
                .with_position(LogicalPosition::new(geometry.x, geometry.y)),
            None => attributes,
        };
        let attributes = platform::window_attributes(attributes, self.config.keyboard.altgr);
        let window = Arc::new(event_loop.create_window(attributes)?);
        platform::titlebar::tint(&window);
        let scale = window.scale_factor();
        let size = window.inner_size();
        let mut canvas = Canvas::new(0, 0);
        canvas.resize(size.width as usize, size.height as usize);
        let presenter = Presenter::new(Arc::clone(&window))?;
        window.request_redraw();
        let id = window.id();
        self.aux.insert(
            id,
            AuxWindow {
                kind,
                window,
                presenter,
                canvas,
                scale,
                editor,
                cursor: (0.0, 0.0),
                cursor_icon: CursorIcon::Default,
                scroll_dragging: false,
                screen_text: ScreenSelection::new(),
                compose: None,
                help: None,
            },
        );
        Ok(id)
    }

    /// Files where a satellite window was left, under the key its kind
    /// keeps — the last closed one of a kind wins, so the next composer
    /// opens where the previous message was written and Help reopens the
    /// size it was read at. Kinds without a key keep their fixed default.
    pub(crate) fn save_aux_geometry(aux: &AuxWindow) {
        let Some(key) = aux.kind.geometry_key() else { return };
        let Some(geometry) = logical_geometry(&aux.window) else { return };
        if let Err(error) = window_state::save_aux(key, geometry) {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_save_window_geometry_2(key, &error));
        }
    }

    /// Takes a satellite window down. A composer holds the only copy of the
    /// message written in it, so the first close puts the question up
    /// instead; a close asked for again while the question is up is taken
    /// as meant, and the window goes. A form with nothing written in it
    /// has no copy to hold, so it goes at the first close. Every close
    /// route: the menu's Close
    /// Window, a window's own Cmd-W, the title bar's button — comes through
    /// here, so no route can leave a composer unclosable.
    pub(crate) fn close_aux_window(&mut self, window_id: WindowId) {
        if let Some(aux) = self.aux.get_mut(&window_id)
            && aux.compose.is_some()
        {
            let body = aux.editor.text();
            if let Some(compose) = &mut aux.compose
                && !compose.close_requested(&body)
            {
                aux.window.request_redraw();
                return;
            }
        }
        if let Some(aux) = self.aux.remove(&window_id) {
            Self::save_aux_geometry(&aux);
            self.views.dirty |= Self::record_aux(&mut self.views.state, &aux);
            self.save_view_state();
            self.focus_moved();
        }
    }

    /// Focus has moved to another window, or the window that had it is
    /// gone. Modifiers are tracked per window by winit, and a window only
    /// reports the releases it sees: the Cmd of a Cmd-W that closed the
    /// Help window is released over the main window, whose view never saw
    /// it pressed and so reports nothing. Left as it was, the field would
    /// read every following key as a Cmd chord and no binding would match
    /// until focus left the application. The window taking focus starts
    /// from no modifiers, as its view does.
    pub(crate) fn focus_moved(&mut self) {
        self.input.modifiers = Modifiers::default();
    }

    /// Files where a satellite window was left — the Help window's topic
    /// and scroll, an editor window's cursor — so opening it again returns
    /// there. True when it filed something.
    pub(crate) fn record_aux(views: &mut view_state::ViewState, aux: &AuxWindow) -> bool {
        if aux.kind == AuxKind::Help {
            let Some(help) = &aux.help else { return false };
            views.set_help(help.topic().to_string(), help.scroll());
            return true;
        }
        let Some(key) = aux.kind.view_key() else { return false };
        views.set_editor(
            key,
            view_state::Spot {
                row: aux.editor.row,
                col: aux.editor.col,
                scroll: aux.editor.scroll,
            },
        );
        true
    }

    pub(crate) fn aux_key(
        &mut self,
        window_id: WindowId,
        event: &KeyEvent,
    ) -> Result<(), Box<dyn Error>> {
        let mut typed = None;
        let (leading, press) = keys::decode(event, &self.input.modifiers, self.config.keyboard.altgr, &mut typed);
        if let Some(leading) = leading {
            self.aux_key_press(window_id, leading)?;
        }
        self.aux_key_press(window_id, press)
    }

    /// One decoded press in a satellite window. The counterpart of
    /// [`Self::key_press`], and split from the window event for the same
    /// reason.
    pub(crate) fn aux_key_press(
        &mut self,
        window_id: WindowId,
        press: KeyPress<'_>,
    ) -> Result<(), Box<dyn Error>> {
        // Window-level binding: Cmd-W closes this window, the same as the
        // titlebar's close button. Satellite windows are disposable; the main
        // window is not, so it has no such binding. A composer holds a message
        // nothing else has a copy of, so it asks before it goes.
        if press.with_cmd('w') {
            self.close_aux_window(window_id);
            return Ok(());
        }

        if press.with_cmd(',') {
            return self.open_settings_editor();
        }
        let Some(aux) = self.aux.get(&window_id) else { return Ok(()) };
        let metrics = UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
        let aux = self.aux.get_mut(&window_id).expect("checked above");
        if let Some(help) = &mut aux.help {
            let full = draw::Rect {
                x: 0.0,
                y: 0.0,
                w: aux.canvas.width as f64,
                h: aux.canvas.height as f64,
            };
            // Window-level binding: Cmd-A selects the whole topic.
            if press.with_cmd('a') {
                if help.select_all() {
                    aux.window.request_redraw();
                }
                return Ok(());
            }
            // Window-level binding: Cmd-C (or Ctrl-C, or M-w) copies the
            // selected documentation.
            if EmacsMap.clip_action(&press) == Some(ClipAction::Copy) {
                // The topic's own selection, or a drag over anything else
                // the window drew — the topic list, the title, a heading.
                let selected = aux
                    .screen_text
                    .text(&self.text)
                    .or_else(|| help.selected_text());
                if let Some(text) = selected {
                    clipboard::write_text(&text);
                }
                return Ok(());
            }
            if help.key(&press, full, &metrics, &self.text) == KeyFlow::Handled {
                aux.window.request_redraw();
                return Ok(());
            }
            // Window-level binding: Escape closes the documentation, once
            // the view has nothing of its own left for it — a search bar,
            // a selection.
            if press.plain() && press.named() == Some(NamedKey::Escape) {
                self.close_aux_window(window_id);
            }
            return Ok(());
        }
        if aux.compose.is_some() {
            return self.compose_key(window_id, &press);
        }
        let rect = aux.full_rect();
        if aux.editor.command_pending() {
            aux.editor.key(&press, rect, &metrics, &self.text);
            aux.window.request_redraw();
            return Ok(());
        }
        // Window-level binding: Cmd-A selects the whole text, read-only
        // windows (Debug, Shortcuts) included — what follows it is Cmd-C.
        if press.with_cmd('a') {
            if aux.editor.select_all() {
                aux.window.request_redraw();
            }
            return Ok(());
        }
        // Window-level binding: Cmd-C (or Ctrl-C, or M-w) copies the
        // selection. A drag over the window's chrome is answered here; the
        // editor's own selection, and the rest of the clipboard keys, it
        // answers itself.
        if EmacsMap.clip_action(&press) == Some(ClipAction::Copy)
            && let Some(text) = aux.screen_text.text(&self.text)
        {
            clipboard::write_text(&text);
            return Ok(());
        }
        if aux.editor.key(&press, rect, &metrics, &self.text) == KeyFlow::Handled {
            aux.window.request_redraw();
            return Ok(());
        }
        // Window-level binding: Escape closes the Shortcuts window, as it
        // closes the Help window beside it. The editor answers Escape
        // first, so a search bar it has up goes before the window does.
        if aux.kind == AuxKind::Shortcuts
            && press.plain()
            && press.named() == Some(NamedKey::Escape)
        {
            self.close_aux_window(window_id);
        }
        Ok(())
    }

    pub(crate) fn paint_aux(&mut self, window_id: WindowId) -> Result<(), Box<dyn Error>> {
        let Some(aux) = self.aux.get_mut(&window_id) else { return Ok(()) };
        if aux.canvas.width == 0 || aux.canvas.height == 0 {
            return Ok(());
        }
        let metrics = UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
        let rect = aux.full_rect();
        self.text.begin_capture();
        aux.canvas.fill(style().window_bg);
        if let Some(help) = &mut aux.help {
            help.draw(&mut aux.canvas, &mut self.text, &metrics, rect);
        } else if let Some(compose) = &mut aux.compose {
            let body = aux.editor.text();
            let rendering = compose.rendering(&body);
            let layout = ComposeLayout::new(rect, &metrics, &self.text, compose, rendering);
            let preview_content =
                compose.draw(&mut aux.canvas, &mut self.text, &metrics, &layout);
            compose::draw_body(
                compose,
                &mut aux.editor,
                &mut aux.canvas,
                &mut self.text,
                &metrics,
                &layout,
            );
            compose.draw_overlays(&mut aux.canvas, &mut self.text, &metrics, &layout, rect);
            // The webview floats above the canvas; it gives way while a
            // modal is up.
            let modal = compose.picker.is_some() || compose.closing.question.is_some();
            let preview_content = if modal { None } else { preview_content };
            compose.sync_preview(&body, aux.editor.row, preview_content, aux.scale);
        } else {
            aux.editor.draw(&mut aux.canvas, &mut self.text, &metrics, rect);
        }
        aux.screen_text.captured(&mut self.text);
        aux.screen_text.draw(&mut aux.canvas, &self.text);
        aux.presenter.present(
            &aux.canvas.pixels,
            aux.canvas.width as u32,
            aux.canvas.height as u32,
        )?;
        Ok(())
    }

    pub(crate) fn aux_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => self.close_aux_window(window_id),
            WindowEvent::DroppedFile(path) => {
                self.dropped_file(ComposerAt::Window(window_id), &path);
            }
            WindowEvent::Resized(size) => {
                if let Some(aux) = self.aux.get_mut(&window_id) {
                    aux.presenter.resize(size.width, size.height);
                    aux.canvas.resize(size.width as usize, size.height as usize);
                    aux.window.request_redraw();
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                if let Some(aux) = self.aux.get_mut(&window_id) {
                    aux.scale = scale_factor;
                    aux.window.request_redraw();
                }
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.input.modifiers = modifiers;
            }
            WindowEvent::Focused(true) => self.focus_moved(),
            WindowEvent::MouseWheel { delta, .. } => {
                if let Some(aux) = self.aux.get_mut(&window_id) {
                    // See `scrolled`: the text moves out from under the
                    // points the selection marked.
                    aux.screen_text.clear();
                    let metrics =
                        UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
                    let pixels = match delta {
                        MouseScrollDelta::LineDelta(_, lines) => {
                            f64::from(lines) * metrics.row_height
                        }
                        MouseScrollDelta::PixelDelta(position) => position.y,
                    };
                    let (x, y) = aux.cursor;
                    let rect = aux.editor_rect(&metrics, &self.text);
                    let full = draw::Rect {
                        x: 0.0,
                        y: 0.0,
                        w: aux.canvas.width as f64,
                        h: aux.canvas.height as f64,
                    };
                    if let Some(help) = &mut aux.help {
                        help.scroll_by(pixels, full, &metrics, &self.text);
                    // The webview scrolls the preview itself; the canvas
                    // wheel only drives the body under the pointer.
                    } else if aux.compose.is_none() || rect.contains(x, y) {
                        aux.editor.scroll_by(pixels, rect, &metrics, &self.text);
                    }
                    aux.window.request_redraw();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                if let Some(aux) = self.aux.get_mut(&window_id) {
                    aux.cursor = (position.x, position.y);
                    let metrics =
                        UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
                    let compose_layout = aux.compose_layout(&metrics, &self.text);
                    let rect = match &compose_layout {
                        Some(layout) => layout.body,
                        None => aux.full_rect(),
                    };
                    let dragging_split =
                        aux.compose.as_ref().is_some_and(ComposeState::dragging_split);
                    let on_splitter = compose_layout
                        .as_ref()
                        .is_some_and(|layout| layout.on_splitter(position.x, position.y, &metrics));
                    if compose_layout.is_some() {
                        aux.update_cursor_icon(if dragging_split || on_splitter {
                            CursorIcon::ColResize
                        } else {
                            CursorIcon::Default
                        });
                    }
                    if dragging_split {
                        let full = aux.full_rect();
                        if let Some(compose) = &mut aux.compose
                            && compose.drag_split_to(position.x, full, &metrics)
                        {
                            aux.window.request_redraw();
                        }
                    } else if let Some(help) = &mut aux.help {
                        let full = draw::Rect {
                            x: 0.0,
                            y: 0.0,
                            w: aux.canvas.width as f64,
                            h: aux.canvas.height as f64,
                        };
                        if aux.scroll_dragging {
                            help.scrollbar_dragged(position.y, full, &metrics, &self.text);
                            aux.window.request_redraw();
                        } else if help.drag_to(position.x, position.y, full, &metrics, &self.text)
                            || aux.screen_text.drag_to(position.x, position.y)
                        {
                            aux.window.request_redraw();
                        }
                    } else if aux.scroll_dragging {
                        aux.editor.scrollbar_dragged(position.y, rect, &metrics, &self.text);
                        aux.window.request_redraw();
                    } else if aux.editor.drag_to(position.x, position.y, rect, &metrics, &self.text)
                        || aux.screen_text.drag_to(position.x, position.y)
                    {
                        aux.window.request_redraw();
                    }
                }
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                // Set by a click that answered a composer's question or took
                // one of the Send row's actions; carried out below, where the
                // window it disposes of is no longer borrowed.
                let mut finished = None;
                // Likewise the address a suggestion click took: noting it
                // is the app's business, and the window is borrowed here.
                let mut picked_address = None;
                let mut chosen_identity = None;
                // A link the documentation cannot answer itself: a URL.
                let mut link_followed: Option<String> = None;
                // A click can move the form's focus onto or off the body,
                // which starts or ends the editor running behind it.
                let mut moved_composer_focus = None;
                if let Some(aux) = self.aux.get_mut(&window_id) {
                    match state {
                        ElementState::Pressed => {
                            let metrics =
                                UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
                            let (x, y) = aux.cursor;
                            let full = aux.full_rect();
                            // Armed for a drag over anything this window
                            // drew; dropped below if a widget takes the
                            // press for a drag of its own.
                            if aux.screen_text.clear() {
                                aux.window.request_redraw();
                            }
                            aux.screen_text.armed_at(x, y);
                            if let Some(help) = &mut aux.help {
                                if help.scrollbar_pressed(x, y, full, &metrics, &self.text) {
                                    aux.scroll_dragging = true;
                                    aux.window.request_redraw();
                                } else if help.click(x, y, full, &metrics, &self.text)
                                    | help.press(x, y, full, &metrics, &self.text)
                                {
                                    aux.window.request_redraw();
                                }
                            } else if let Some(compose) = &mut aux.compose {
                                let handled = compose::press(
                                    compose,
                                    &mut aux.editor,
                                    x,
                                    y,
                                    full,
                                    &metrics,
                                    &self.text,
                                );
                                if handled.redraw {
                                    aux.window.request_redraw();
                                }
                                if handled.format_changed {
                                    remember_composer(compose);
                                }
                                aux.scroll_dragging |= handled.scroll_drag;
                                picked_address = handled.picked;
                                chosen_identity = handled.identity_chosen;
                                finished = handled.finished;
                                moved_composer_focus = Some(ComposerAt::Window(window_id));
                            } else {
                                let rect = aux.full_rect();
                                if aux.editor.scrollbar_pressed(x, y, rect, &metrics, &self.text)
                                {
                                    aux.scroll_dragging = true;
                                    aux.window.request_redraw();
                                } else if aux.editor.click(x, y, rect, &metrics, &self.text) {
                                    aux.window.request_redraw();
                                }
                            }
                            if aux.scroll_dragging
                                || aux.editor.selecting()
                                || aux.help.as_ref().is_some_and(HelpView::selecting)
                                || aux
                                    .compose
                                    .as_ref()
                                    .is_some_and(ComposeState::dragging_split)
                            {
                                aux.screen_text.clear();
                            }
                        }
                        ElementState::Released => {
                            // Where the reader left the splitter is where
                            // the next composer opens it.
                            if let Some(compose) = &mut aux.compose
                                && compose.end_split_drag()
                            {
                                remember_composer(compose);
                            }
                            let metrics =
                                UiMetrics::new(&self.text, self.config.ui.font.size, aux.scale);
                            let (x, y) = aux.cursor;
                            let full = aux.full_rect();
                            // A click on a cross-reference goes to the topic
                            // it names; one on anything else is answered
                            // once the window is no longer borrowed.
                            let mut followed = Followed::Nothing;
                            match &mut aux.help {
                                Some(help) => {
                                    help.scrollbar_released();
                                    followed =
                                        help.mouse_released(x, y, full, &metrics, &self.text);
                                }
                                None => aux.editor.mouse_released(),
                            }
                            if followed != Followed::Nothing {
                                aux.window.request_redraw();
                            }
                            if let Followed::Link(link) = &followed {
                                link_followed = Some(link.clone());
                            }
                            if aux.scroll_dragging {
                                aux.scroll_dragging = false;
                                if aux.help.is_none() {
                                    aux.editor.scrollbar_released();
                                }
                                aux.window.request_redraw();
                            }
                            aux.screen_text.released();
                        }
                    }
                }
                if let Some(link) = link_followed {
                    platform::open_external(&link);
                }
                if !self.composer_answered(ComposerAt::Window(window_id), picked_address, chosen_identity, finished)
                    && let Some(at) = moved_composer_focus
                {
                    self.follow_composer_focus(at);
                }
            }
            WindowEvent::KeyboardInput { event, is_synthetic: false, .. }
                if event.state == ElementState::Pressed =>
            {
                if let Err(error) = self.aux_key(window_id, &event) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::RedrawRequested => self.surface.owed.mark_aux(window_id),
            _ => {}
        }
    }
}
