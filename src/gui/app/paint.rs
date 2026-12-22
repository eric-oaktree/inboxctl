use super::*;

/// The native webview an HTML body is rendered in, and the page it is owed.
pub(crate) struct HtmlPane {
    /// Native webview rendering HTML bodies; `None` until the window
    /// exists (or where unsupported — text fallback covers that).
    pub(crate) view: Option<webview::HtmlView>,
    /// The page the body pane wants, and when it may be handed to WebKit;
    /// see `HTML_SETTLE`.
    pub(crate) pending: Option<((i64, webview::Blocking), Instant)>,
    /// Whether a page load was still in flight at the last idle, so the one
    /// redraw that reveals it can be asked for when it lands.
    pub(crate) awaiting: bool,
}

impl App {
    /// Asks WebKit for a picture of the message as it stands, for the
    /// frames a modal covers the pane: the live view has to be hidden for
    /// a modal drawn on the canvas to be seen at all, and the picture
    /// stands in for it, so opening a picker no longer empties the pane.
    /// Called as the modal opens, while the view is still on screen.
    pub(crate) fn capture_html_still(&self) {
        if let (Some(view), Some(window)) = (&self.reader.html.view, &self.surface.window) {
            view.capture_still(window);
        }
    }

    /// Whether a take is being recorded. Only a demo build records, and
    /// only that build pays for the pictures a recording needs.
    pub(crate) fn recording(&self) -> bool {
        #[cfg(demo)]
        {
            self.demo.recorder.is_some()
        }
        #[cfg(not(demo))]
        {
            false
        }
    }

    /// Asks WebKit for fresh pictures of what a take has on screen, no
    /// oftener than [`HTML_STILL_INTERVAL`]: a snapshot of a pane this
    /// size costs more than a frame does, and a page scrolling under it
    /// stays readable at a dozen a second.
    #[cfg(demo)]
    pub(crate) fn refresh_recording_stills(&mut self) {
        let now = Instant::now();
        if !html_still_due(self.demo.html_still_at, now) {
            return;
        }
        self.demo.html_still_at = Some(now);
        let Some(window) = self.surface.window.clone() else { return };
        // Both views a take can have on screen: the message pane, and the
        // preview beside a composer writing Markdown.
        if let Some(view) = &self.reader.html.view {
            view.capture_still(&window);
        }
        if let Some(composer) = &self.reader.compose {
            composer.state.capture_preview_still(&window);
        }
        // The pictures arrive from WebKit later; the frame they reach is
        // the next one, which this asks for.
        self.request_redraw();
    }

    pub(crate) fn capture_frame(&mut self, path: PathBuf) {
        self.surface.capture_to = Some(Capture { path, reply: None });
        self.request_redraw();
    }

    /// What the Body pane's page holds back: the images this message is
    /// still waiting on, and the tracking pixels the configuration blocks
    /// for every message whatever the reader pressed.
    pub(crate) fn page_blocking(&self) -> webview::Blocking {
        webview::Blocking {
            images: self.reader.body.images_blocked(),
            pixels: self.config.ui.block_1px,
        }
    }

    /// Positions the webview over the html area and reveals it once WebKit
    /// has the current message's page on screen; hides it when the message
    /// renders as text, and asks for the page it does not have yet.
    pub(crate) fn sync_html_view(&mut self, html_rect: Option<draw::Rect>) {
        let blocked = self.page_blocking();
        let Some(view) = &mut self.reader.html.view else { return };
        let message = self.reader.body.message.as_ref();
        match (html_rect, message.and_then(|m| m.body_html.as_deref())) {
            (Some(rect), Some(_)) => {
                let wanted = (message.unwrap().id, blocked);
                view.set_frame(rect, self.surface.scale);
                if view.showing() == Some(wanted) {
                    self.reader.html.pending = None;
                    view.set_visible(true);
                    return;
                }
                // WebKit does not have this message's page yet, and the
                // view's visibility is left exactly as it stands. A pane
                // already showing a body keeps it: WebKit replaces the
                // document in a single frame, whereas emptying the pane in
                // the meantime is a flash of window background between two
                // messages. A pane showing none stays empty rather than
                // putting the last message's body under these headers.
                if view.loaded() != Some(wanted)
                    && self.reader.html.pending.map(|(page, _)| page) != Some(wanted)
                {
                    self.reader.html.pending = Some((wanted, Instant::now() + HTML_SETTLE));
                }
            }
            _ => {
                self.reader.html.pending = None;
                view.set_visible(false);
            }
        }
    }

    /// Hands the settled page to WebKit. The message is re-read here rather
    /// than carried on the request: while the timer ran the reader may have
    /// moved on, and only the message on screen is worth loading.
    pub(crate) fn load_pending_html(&mut self) {
        self.reader.html.pending = None;
        let _watch = stall::watch("handing a page to WebKit");
        let blocked = self.page_blocking();
        let Some(view) = &mut self.reader.html.view else { return };
        let Some(message) = self.reader.body.message.as_ref() else { return };
        let Some(html) = message.body_html.as_deref() else { return };
        view.load(message.id, html, blocked);
    }

    pub(crate) fn paint(&mut self) -> Result<(), Box<dyn Error>> {
        if self.surface.canvas.width == 0 || self.surface.canvas.height == 0 {
            return Ok(());
        }
        let _watch = stall::watch("painting a frame");
        let metrics = self.metrics();
        // Read before the panes borrow their halves of the window: the
        // views that float above the canvas are drawn as pictures while a
        // take runs.
        let recording = self.recording();
        let (width, height) = self.frame_size();
        self.text.begin_capture();
        self.surface.canvas.fill(style().window_bg);
        // The pill is drawn over the list's title bar; the bar keeps the
        // room for it, so a synchronization note is written clear of it.
        let mut reserve = if self.reader.stashed.is_some() {
            crate::gui::widgets::pill::reserve(lb::MESSAGE_STASHED, &metrics, &self.text)
        } else {
            0.0
        };
        let send_drafts = self.send_drafts_rect();
        let send_focused = self.list.search.input.is_some() && self.list.search.send_focused;
        if send_drafts.is_some() {
            reserve += crate::gui::widgets::pill::reserve(crate::labels::mcp_send::SEND_DRAFTS, &metrics, &self.text);
        }
        self.list.messages.reserve_header(reserve);
        let mut html_rect = None;
        let mut list_rect = None;
        let frame = self.frame();
        let mut fixed = panes::FixedPanes {
            folders: &mut self.sidebar.folders,
            tags: &mut self.sidebar.tags,
            messages: &mut self.list.messages,
            body: &mut self.reader.body,
            search_input: self.list.search.input.as_ref(),
            search_end: send_drafts.map(|button| button.x - metrics.pad),
            search_has_keys: !send_focused,
            focus: self.sidebar.focus,
        };
        for (content, rect) in frame.contents() {
            match content {
                Content::Pane(pane) => {
                    let drawn = fixed.draw(pane, rect, &mut self.surface.canvas, &mut self.text, &metrics);
                    match pane {
                        Pane::MessageList => list_rect = Some(rect),
                        Pane::Message => html_rect = drawn,
                        Pane::Folders | Pane::Tags => {}
                    }
                }
                // A composer, an open editor or the links list takes a
                // pane whole, and what was under it shows nothing.
                Content::Dynamic(Dynamic::NewMessage) => {
                    if let Some(composer) = &mut self.reader.compose {
                        let body = composer.editor.text();
                        let layout = compose::layout_in(
                            &composer.state,
                            &composer.editor,
                            rect,
                            &metrics,
                            &self.text,
                        );
                        let preview = composer.state.draw(
                            &mut self.surface.canvas,
                            &mut self.text,
                            &metrics,
                            &layout,
                        );
                        compose::draw_body(
                            &composer.state,
                            &mut composer.editor,
                            &mut self.surface.canvas,
                            &mut self.text,
                            &metrics,
                            &layout,
                        );
                        composer.state.draw_overlays(
                            &mut self.surface.canvas,
                            &mut self.text,
                            &metrics,
                            &layout,
                            rect,
                        );
                        // The preview webview floats above the canvas, so
                        // it gives way while a modal is up — the
                        // composer's own, or one of the window's pickers.
                        let modal = composer.state.picker.is_some()
                            || composer.state.closing.question.is_some()
                            || self.dialog.is_some()
                            || self.sheets.notice.is_some()
                            || self.sheets.message_box.is_some();
                        let preview = if modal { None } else { preview };
                        composer.state.sync_preview(
                            &body,
                            composer.editor.row,
                            preview,
                            self.surface.scale,
                        );
                        // The same trade the message pane makes: the
                        // recorder saves the canvas, and this view is
                        // composited over it.
                        if recording
                            && let (Some(rect), Some(still)) =
                                (preview, composer.state.preview_still())
                            {
                                self.surface.canvas.draw_rgba(
                                    rect,
                                    &still.rgba,
                                    still.width,
                                    still.height,
                                );
                            }
                    }
                }
                Content::Dynamic(Dynamic::Links) => {
                    if let Some(links) = &mut self.reader.links {
                        links.draw(&mut self.surface.canvas, &mut self.text, &metrics, rect);
                    }
                }
                Content::Dynamic(_) => {
                    if let Some(inline) = &mut self.reader.editors.inline {
                        inline.editor.draw(&mut self.surface.canvas, &mut self.text, &metrics, rect);
                    }
                }
            }
        }
        // The native webview floats above the canvas, so it must give way
        // while a picker modal is up. The still taken as the modal opened
        // is drawn where it stood, so the message stays on screen under
        // the picker rather than the pane going empty — and every click
        // outside the picker reaches the window, which is what closes it.
        if self.modal_up() {
            let rect = html_rect.take();
            let still = self.reader.html.view.as_ref().and_then(webview::HtmlView::still);
            if let (Some(rect), Some(still)) = (rect, still) {
                self.surface.canvas.draw_rgba(rect, &still.rgba, still.width, still.height);
            }
        } else if recording {
            // A recording is the canvas, and the native view is composited
            // over the canvas by the window server: a frame taken while an
            // HTML body is on screen has an empty pane where the message
            // was. The still WebKit hands over is drawn into the frame in
            // its place, and the live view stays up, both because the two
            // agree on screen and because WebKit will not picture a view
            // it has hidden.
            let still = self.reader.html.view.as_ref().and_then(webview::HtmlView::still);
            if let (Some(rect), Some(still)) = (html_rect, still) {
                self.surface.canvas.draw_rgba(rect, &still.rgba, still.width, still.height);
            }
        } else if let Some(view) = &self.reader.html.view {
            // What it pictures is only true of the moment it was taken.
            view.clear_still();
        }
        self.sync_html_view(html_rect);
        // The frame is the one place that knows which rows the list can
        // draw, so it is where the rules are asked for them. A frame whose
        // band the rewrites already cover sends nothing.
        if let Some(rect) = list_rect {
            self.request_band_rewrites(rect, &metrics);
        }
        for bar in frame.bars() {
            if bar.drawn {
                self.surface.canvas.fill_rect(bar.rect, style().splitter);
            }
        }
        if let (Some(rect), Some(note)) = (frame.banner(), self.list.messages.sync.failure_banner()) {
            crate::gui::widgets::sync_status::draw_failure_banner(
                &mut self.surface.canvas,
                &mut self.text,
                &metrics,
                rect,
                &note,
            );
        }
        self.draw_chord_hint(&frame, &metrics);
        if let Some(at) = send_drafts {
            crate::shared::widgets::modal::draw_button(
                &mut self.surface.canvas,
                &mut self.text,
                &metrics,
                at,
                crate::labels::mcp_send::SEND_DRAFTS,
                send_focused,
                true,
                &crate::gui::widgets::modal_style(),
            );
        }
        if let Some(at) = self.stash_pill_rect() {
            crate::gui::widgets::pill::draw(&mut self.surface.canvas, &mut self.text, &metrics, at, lb::MESSAGE_STASHED);
        }
        let window = draw::Rect { x: 0.0, y: 0.0, w: width, h: height };
        if let Some(dialog) = &self.dialog {
            dialog.draw(&mut self.surface.canvas, &mut self.text, &metrics, window);
        }
        self.sheets.draw(&mut self.surface.canvas, &mut self.text, &metrics, window);
        // Over everything the frame drew, since it selects across panes.
        self.input.selection.captured(&mut self.text);
        self.input.selection.draw(&mut self.surface.canvas, &self.text);
        // Over even that: what the frame shows is the window, and what a
        // scripted press left on it is a note about the window.
        #[cfg(demo)]
        {
            self.demo.overlay.draw(
                &mut self.surface.canvas,
                &mut self.text,
                &metrics,
                window,
                Instant::now(),
            );
        }
        if let Some(presenter) = &mut self.surface.presenter {
            presenter.present(
                &self.surface.canvas.pixels,
                self.surface.canvas.width as u32,
                self.surface.canvas.height as u32,
            )?;
        }
        // After the frame is on screen, so the file holds a frame that was
        // shown rather than one that was merely painted.
        if let Some(capture) = self.surface.capture_to.take() {
            let written = self.surface.canvas.save_png(&capture.path);
            match &written {
                Ok(()) => crate::debug_log!("{}", crate::labels::diagnostics::saved_x_frame(self.surface.canvas.width, self.surface.canvas.height, capture.path.display())),
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::saving_frame_failed(capture.path.display(), error)),
            }
            if let Some(reply) = capture.reply {
                match written {
                    Ok(()) => reply.ok(serde_json::json!({
                        "path": capture.path.display().to_string(),
                        "width": self.surface.canvas.width,
                        "height": self.surface.canvas.height,
                    })),
                    Err(error) => reply.failed(error.to_string()),
                }
            }
        }
        Ok(())
    }
}

/// How often a running take asks WebKit for a picture of the HTML pane.
/// A snapshot of a full-height pane costs more than a frame does, and a
/// page scrolling under it stays readable at a dozen a second.
#[cfg(any(demo, test))]
pub(crate) const HTML_STILL_INTERVAL: Duration = Duration::from_millis(80);

#[cfg(any(demo, test))]
pub(crate) fn html_still_due(last: Option<Instant>, now: Instant) -> bool {
    last.is_none_or(|at| now.duration_since(at) >= HTML_STILL_INTERVAL)
}

/// How long the selection must sit on an HTML message before its page is
/// handed to WebKit. A held j/k walks the list faster than WebKit can build
/// a document, and every message passed over would otherwise cost a page
/// load whose result is thrown away — so navigation is left alone and only
/// the message the reader stops on is rendered.
pub(crate) const HTML_SETTLE: Duration = Duration::from_millis(80);

/// How often to look for a page WebKit has finished. Its completion reaches
/// the navigation delegate and nothing the event loop wakes on, so the loop
/// checks back for as long as a load is in flight — and not after.
pub(crate) const HTML_COMMIT_POLL: Duration = Duration::from_millis(16);

/// What a pane the arrangement has no room for comes back as: the panes
/// are asked for their rects before anything checks whether they are on
/// screen, and a rect of no size takes no click and draws nothing.
pub(crate) const NO_ROOM: draw::Rect = draw::Rect { x: 0.0, y: 0.0, w: 0.0, h: 0.0 };

#[cfg(test)]
mod tests {
    use super::*;

    /// A take asks for the first picture of a page at once and the next
    /// one an interval later: without the interval the snapshot would run
    /// every frame, and it costs more than a frame does.
    #[test]
    fn a_running_take_pictures_the_html_pane_on_an_interval() {
        let now = Instant::now();
        assert!(html_still_due(None, now), "the first frame of a page");
        assert!(!html_still_due(Some(now), now + HTML_STILL_INTERVAL / 2));
        assert!(html_still_due(Some(now), now + HTML_STILL_INTERVAL));
    }
}
