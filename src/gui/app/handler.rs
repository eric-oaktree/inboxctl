//! The event loop's entry points.

use super::*;

impl ApplicationHandler<UserEvent> for App {
    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        let _watch = stall::watch(event.label());
        match event {
            UserEvent::SearchFinished(result) => self.apply_search_result(result),
            UserEvent::CollectionFinished(result) => self.apply_collection_result(result),
            UserEvent::SidebarRefreshed { epoch, sidebar } => {
                self.apply_sidebar_result(epoch, sidebar)
            }
            UserEvent::MessageFinished(result) => self.apply_message_result(*result),
            UserEvent::MarkCommitted { result, counts } => {
                // The store now carries this mark, so the screen no longer
                // has to hold it.
                let queued = self.workers.mark.committed();
                if let Err(error) = &result {
                    crate::debug_log!("{}", crate::labels::diagnostics::marking_messages_failed(error));
                }
                // The shift the keystroke made stood in for this write until
                // now; whether it still stands is the write's to say.
                let superseded = UnreadShift::superseded(result.is_ok(), counts.is_some());
                if let Some(shift) = queued.and_then(|queued| queued.shift).filter(|_| superseded) {
                    shift_folder_counts(&mut self.sidebar.counts, &shift.sites, !shift.read);
                    self.repaint_folder_entries();
                }
                let counted = counts.as_ref().is_some_and(|delta| self.apply_count_delta(delta));
                self.sidebar.recount_owed |= !counted;
                // Marks queued behind this one are about to change the same
                // store: reclassifying and refreshing for each of them costs
                // a corpus pass apiece — and holds the write lock the next
                // mark needs, which is what makes a run of them arrive
                // seconds late. The last commit of the run does the work.
                if self.workers.mark.queued() {
                    return;
                }
                // The flags the rules read have changed: a message just
                // marked unread has to reach `is:unread -> file Unread`.
                // The run's own refresh brings the new placements in. Run
                // even when this last commit failed — an earlier one in the
                // same run may have landed, and a pass over an unchanged
                // store derives what is already there.
                self.queue_reclassify();
                // Searches are planned SQL, so they see committed writes
                // without any corpus invalidation. The sidebar is counted
                // again only when a write in the run could not say what it
                // moved.
                let recount = std::mem::take(&mut self.sidebar.recount_owed);
                self.queue_settled_read(recount);
            }
            // The push leaves nothing visible behind on success — the commit
            // already refreshed. A failure keeps the change queued, so only
            // report it.
            UserEvent::MarkFinished(result) => {
                if let Err(error) = result {
                    crate::debug_log!("{}", crate::labels::diagnostics::pushing_marked_messages_failed(&error));
                }
            }
            UserEvent::Outbox(report) => self.outbox_reported(report),
            UserEvent::BadgeComputed(badge) => {
                platform::icon::set_badge(&badge.marks);
            }
            UserEvent::ClockTick => {
                self.sidebar.folders.set_badge(self.clock.format.label());
                self.request_redraw();
            }
            UserEvent::RewritesComputed(result) => self.apply_rewrite_result(result),
            UserEvent::MessageActionsComputed(result) => self.apply_actions_result(result),
            UserEvent::VerificationCode(found) => self.offer_code(found.id, &found.from, &found.code),
            UserEvent::ActionCommandFinished(result) => self.apply_action_command(result),
            UserEvent::Menu(command) => {
                if let Err(error) = self.menu_command(event_loop, command) {
                    self.fail(event_loop, error);
                }
            }
            UserEvent::OpenLink(link) => self.open_link(link),
            UserEvent::RulesApplied { result, counts } => {
                if let Err(error) = result {
                    crate::debug_log!("{}", crate::labels::diagnostics::applying_saved_rules_failed(&error));
                }
                let counted = counts.as_ref().is_some_and(|delta| self.apply_count_delta(delta));
                // The pass is over, and its physical moves went with the
                // last of it. The read queues sidebar and rows off-thread,
                // so the new classification appears without blocking here.
                // It is due now: this is the state the settle was waiting
                // for, and a mark's `file Unread` should not sit out another
                // settle window after its pass has landed.
                self.list.settling =
                    Some(SettlingRead::finished(self.list.settling, Instant::now(), !counted));
            }
            UserEvent::RulesProgress { done, total } => {
                crate::debug_log!("{}", crate::labels::diagnostics::classified_chunk(done, total));
                // Each chunk commits on its own, so the rows it covered can
                // be shown before the rest of the store has been reached.
                // The settle ceiling is what paces this: a pass reporting a
                // chunk every few milliseconds shows its progress once a
                // second instead of rebuilding the rows per chunk.
                self.queue_settled_read(true);
            }
            UserEvent::RulesFileChanged(text) => self.apply_rules_text(text),
            UserEvent::DisplayRulesFileChanged(text) => self.apply_display_rules_text(text),
            UserEvent::ConfigFileChanged(text) => {
                if let Err(error) = self.apply_config_text(text) {
                    self.fail(event_loop, error);
                }
            }
            UserEvent::CaptureRequested(path) => self.capture_frame(path),
            UserEvent::Control(envelope) => self.control(event_loop, envelope),
            UserEvent::EditorFinished(file) => {
                let name = file.name();
                if let Err(error) = self.apply_edited_file(file) {
                    crate::debug_log!("{}", crate::labels::diagnostics::message(lb::cannot_apply_edit(&name, error)));
                }
            }
            // A wizard closed while its test was running has nothing to
            // report to; the answer is dropped.
            UserEvent::WizardProbed(outcome) => {
                if let Some(wizard) = self.sheets.wizard.as_mut() {
                    wizard.probe_finished(outcome);
                    self.request_redraw();
                }
            }
            UserEvent::WizardDiscovered { address, found } => {
                if let Some(wizard) = self.sheets.wizard.as_mut() {
                    wizard.discovery_finished(&address, found.map(|found| *found));
                    self.request_redraw();
                }
            }
            UserEvent::FolderFinished(finished) => match finished {
                Ok(outcome) => {
                    if let Err(error) = self.folder_finished(outcome) {
                        crate::debug_log!("{}", crate::labels::diagnostics::folder_list_did_not_follow_change(&error));
                    }
                }
                Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::folder_command_failed(&error)),
            },
            #[cfg(feature = "external-editors")]
            UserEvent::EditorReported => self.read_editor_backend(),
            #[cfg(feature = "external-editors")]
            UserEvent::ComposerReported => self.read_composer_backend(),
            UserEvent::SyncUpdated { generation, account_name, scope, summary } => {
                // A worker retired by a settings apply may still flush a few
                // progress events; they describe the old account set.
                if generation != self.sync_epoch.load(Ordering::Relaxed) {
                    return;
                }
                crate::debug_log!("{}", crate::labels::diagnostics::synchronized_folder_s_message_s_refreshed(&account_name, summary.folders, summary.new_messages, summary.refreshed_flags, summary.removed_messages, if summary.full { " (full sync)" } else { "" }));
                // This account is reaching its server again, and the
                // window can say how far into the pass it has got.
                self.list.messages.sync.note(
                    &account_name,
                    scope,
                    SyncStage::downloading(summary),
                    chrono::Local::now(),
                );
                self.request_redraw();
                // Mail the rules have not seen: new messages, and flags
                // another client changed on the server.
                if summary.new_messages > 0
                    && self.workers.code.send(CodeCommand::Scan).is_err()
                {
                    crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered("the worker has stopped"));
                }
                if summary.new_messages > 0
                    || summary.refreshed_flags > 0
                    || summary.removed_messages > 0
                {
                    self.queue_reclassify();
                }
                // Progress can arrive once per downloaded batch, and the
                // rules that follow move some of what it brought. One read,
                // once the account has stopped reporting.
                self.queue_settled_read(true);
            }
            UserEvent::SyncStaged { generation, account_name, scope, stage } => {
                if generation != self.sync_epoch.load(Ordering::Relaxed) {
                    return;
                }
                self.list.messages.sync.note(&account_name, scope, stage, chrono::Local::now());
                self.request_redraw();
            }
            UserEvent::StoreWritten(written) => match written {
                StoreWritten::AddressPick { error } => {
                    if let Some(error) = error {
                        // A choice that cannot be written costs a little
                        // ranking, never the composer.
                        crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_record_address_choice(&error));
                    }
                }
                StoreWritten::DraftSaved { at, folder, error } => {
                    self.draft_saved(at, &folder, error);
                }
                StoreWritten::Queued { at, recipients, error } => {
                    self.letter_queued(at, recipients, error);
                }
                StoreWritten::McpDraftsQueued(outcome) => self.mcp_drafts_queued(outcome),
                StoreWritten::FolderVisibility { error } => match error {
                    Some(error) => {
                        crate::debug_log!("{}", crate::labels::diagnostics::warning_folder_visibility_not_written(&error));
                    }
                    None => {
                        // The flags are in the store now, so the tree can be
                        // drawn from them.
                        if let Err(error) = self.reload_sidebar() {
                            crate::debug_log!("{}", crate::labels::diagnostics::warning_could_not_reload_sidebar(&error));
                        }
                        self.request_redraw();
                    }
                },
                StoreWritten::SearchIndexRebuilt(outcome) => self.search_index_rebuilt(outcome),
            },
            UserEvent::SyncError { generation, account_name, scope, message } => {
                if generation != self.sync_epoch.load(Ordering::Relaxed) {
                    return;
                }
                crate::debug_log!("{}", crate::labels::diagnostics::mail_synchronization_failed_reconnecting(&account_name, &message));
                // A bundled app's stderr goes nowhere, so the line above only
                // reaches the debug window: without this the mailbox just
                // stops filling and looks like a quiet night's mail.
                self.list.messages
                    .sync
                    .note(&account_name, scope, SyncStage::Failed(message), chrono::Local::now());
                self.request_redraw();
            }
        }
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.surface.window.is_some() {
            return;
        }
        let attributes = Window::default_attributes()
            .with_title("inboxctl")
            .with_inner_size(LogicalSize::new(1200.0, 800.0));
        let attributes = platform::window_attributes(attributes, self.config.keyboard.altgr);
        let attributes = match self.surface.restored.take() {
            Some(geometry) => attributes
                .with_inner_size(LogicalSize::new(geometry.width, geometry.height))
                .with_position(LogicalPosition::new(geometry.x, geometry.y)),
            None => attributes,
        };
        let window = match event_loop.create_window(attributes) {
            Ok(window) => Arc::new(window),
            Err(error) => return self.fail(event_loop, error.into()),
        };
        platform::titlebar::tint(&window);
        platform::icon::apply_app_icon();
        self.install_menu();
        self.surface.scale = window.scale_factor();
        let size = window.inner_size();
        self.surface.canvas.resize(size.width as usize, size.height as usize);
        match Presenter::new(Arc::clone(&window)) {
            Ok(presenter) => self.surface.presenter = Some(presenter),
            Err(error) => return self.fail(event_loop, error),
        }
        self.reader.html.view = webview::HtmlView::new(&window);
        // The pane a reply quotes from, so it tracks what gets selected.
        if let Some(view) = &mut self.reader.html.view {
            view.watch_selection();
        }
        self.surface.window = Some(Arc::clone(&window));
        // macOS activation can finish switching Spaces before the new window
        // becomes key; order it to the front only after startup is complete.
        window.focus_window();
        self.request_redraw();
    }

    fn exiting(&mut self, _event_loop: &ActiveEventLoop) {
        // Covers exits not initiated by the title-bar close button (Cmd-Q,
        // event-loop errors, and platform shutdown).
        self.save_window_geometry();
        for aux in self.aux.values() {
            Self::save_aux_geometry(aux);
            self.views.dirty |= Self::record_aux(&mut self.views.state, aux);
        }
        // What is still open is where the reader was when they quit, and
        // what they typed into it is kept.
        self.autosave_inline_editor();
        self.record_inline_editor();
        self.record_body_scroll();
        self.save_view_state();
        self.workers.mark.shutdown();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        #[cfg(feature = "external-editors")]
        if let WindowEvent::Ime(winit::event::Ime::Commit(text)) = &event {
            let main = self.surface.window.as_ref().is_some_and(|window| window.id() == window_id);
            if main && let Some(running) = &self.reader.editors.backend {
                running.backend.type_text(text);
                return;
            }
            let at = if main { ComposerAt::Pane } else { ComposerAt::Window(window_id) };
            if self.composer_at(at).is_some_and(|(compose, _)| compose.focus == compose::Focus::Body)
                && let Some(running) = &self.reader.editors.composer_backend
                && running.at == at
            {
                running.backend.type_text(text);
                return;
            }
        }
        if self.surface.window.as_ref().map(|window| window.id()) != Some(window_id) {
            return self.aux_event(event_loop, window_id, event);
        }
        let _watch = stall::watch(window_event_label(&event));
        match event {
            WindowEvent::CloseRequested => {
                self.save_window_geometry();
                event_loop.exit();
            },
            WindowEvent::DroppedFile(path) => {
                self.dropped_file(ComposerAt::Pane, &path);
            }
            WindowEvent::ModifiersChanged(modifiers) => {
                self.input.modifiers = modifiers;
            }
            WindowEvent::Focused(true) => self.focus_moved(),
            WindowEvent::KeyboardInput { event, .. }
                if event.state == ElementState::Pressed =>
            {
                if let Err(error) = self.key_pressed(event_loop, &event) {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::Resized(size) => {
                if let Some(presenter) = &mut self.surface.presenter {
                    presenter.resize(size.width, size.height);
                }
                self.surface.canvas.resize(size.width as usize, size.height as usize);
                // Paint now, not at the end of the iteration: during a live
                // resize macOS stretches whatever frame is on screen until
                // one is presented at the new size, which reads as jitter.
                self.surface.owed.main = false;
                if let Err(error) = self.paint() {
                    self.fail(event_loop, error);
                }
            }
            WindowEvent::ScaleFactorChanged { scale_factor, .. } => {
                self.surface.scale = scale_factor;
                self.request_redraw();
            }
            WindowEvent::CursorMoved { position, .. } => self.cursor_moved(position),
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => match state {
                ElementState::Pressed => {
                    if let Err(error) = self.left_pressed() {
                        self.fail(event_loop, error);
                    }
                }
                ElementState::Released => self.left_released(),
            },
            WindowEvent::MouseWheel { delta, phase, .. } => self.scrolled(delta, phase),
            WindowEvent::RedrawRequested => self.surface.owed.mark_main(),
            _ => {}
        }
    }

    /// Every pending event has been handled: pay out the frames they asked
    /// for, one per window, before the loop goes back to waiting. This is
    /// also where the body pane's webview is driven, since neither of the
    /// two things it waits on produces an event — the settle timer before a
    /// page is loaded, and WebKit finishing the page it was given. The loop
    /// only stays awake while one of them is outstanding.
    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.sync_editor_controls();
        let _watch = stall::watch("between events");
        let now = Instant::now();
        if self.reader.html.pending.is_some_and(|(_, due)| now >= due) {
            self.load_pending_html();
        }
        if self.actions.recheck.is_some_and(|due| now >= due) {
            self.actions.recheck = None;
            self.recheck_action_programs();
        }
        if let Some(held) = self.list.settling.filter(|held| now >= held.due) {
            self.list.settling = None;
            if let Err(error) = self.refresh_collection(held.recount) {
                return self.fail(event_loop, error);
            }
        }
        self.release_held_search(now);
        if self.surface.scrollbar_frame.is_some_and(|due| now >= due) {
            // A fade runs on frames, and which window holds the fading
            // thumb is not recorded, so every window paints one.
            self.surface.scrollbar_frame = None;
            self.surface.owed.mark_main();
            for window_id in self.aux.keys().copied().collect::<Vec<_>>() {
                self.surface.owed.mark_aux(window_id);
            }
        }
        // A click on a link into the message's own parts asks for the
        // file; the page handed the app the address and woke it.
        if let Some(cid) = self.reader.html.view.as_ref().and_then(webview::HtmlView::take_linked_part) {
            self.save_linked_part(&cid);
        }
        let awaiting = self.reader.html.view.as_ref().is_some_and(webview::HtmlView::awaiting_page);
        if self.reader.html.awaiting && !awaiting {
            // The page landed; one frame reveals it.
            self.request_redraw();
        }
        self.reader.html.awaiting = awaiting;
        // Whatever the handled events logged reaches an open Debug window
        // before the frame that pays for them is painted.
        self.refresh_debug_window();

        // A fading key plate or click ring is on the frame, so it is a
        // frame that has to be repainted for as long as it is fading.
        #[cfg(demo)]
        let mut demo_wake = self.demo.overlay.next_frame(now);
        #[cfg(demo)]
        if demo_wake.is_some() {
            self.surface.owed.mark_main();
        }

        // A line of presses is worked through here, before the frame is
        // painted, so every press that has fallen due is on the one frame
        // that pays for them.
        #[cfg(demo)]
        if self.demo.run.is_some()
            && let Some(due) = self.drive_demo_run(event_loop, now)
        {
            demo_wake = Some(demo_wake.map_or(due, |at: Instant| at.min(due)));
        }

        let (main, aux) = self.surface.owed.take();
        if main && let Err(error) = self.paint() {
            return self.fail(event_loop, error);
        }
        for window_id in aux {
            if let Err(error) = self.paint_aux(window_id) {
                return self.fail(event_loop, error);
            }
        }

        // After the paint, so the frame handed to the recording is the one
        // the events just produced. A window nothing is happening to still
        // records: the canvas holds the last frame it showed.
        #[cfg(demo)]
        if self.demo.recorder.is_some() {
            self.refresh_recording_stills();
        }
        #[cfg(demo)]
        if let Some(recorder) = &mut self.demo.recorder {
            recorder.frame_due(
                &self.surface.canvas.pixels,
                self.surface.canvas.width,
                self.surface.canvas.height,
                Instant::now(),
            );
            let due = recorder.due;
            demo_wake = Some(demo_wake.map_or(due, |at: Instant| at.min(due)));
        }

        // The frame just painted is what asks for the next page, so read the
        // request after paying it. The same goes for the frame a fading
        // thumb wants next.
        if let Some(due) = widgets::scrollbar::next_frame() {
            self.surface.scrollbar_frame = Some(self.surface.scrollbar_frame.map_or(due, |at| at.min(due)));
        }
        // Scheduled after the recheck above has had its turn, and only for
        // a message that names programs: nothing else is waiting on this.
        self.actions.recheck = self
            .actions.shown_for
            .as_ref()
            .is_some_and(|held| !held.1.is_empty())
            .then(|| self.actions.recheck.unwrap_or(now + ACTIONS_RECHECK));
        let mut wake = self.reader.html.pending.map(|(_, due)| due);
        if let Some(due) = self.actions.recheck {
            wake = Some(wake.map_or(due, |at| at.min(due)));
        }
        if let Some(due) = self.surface.scrollbar_frame {
            wake = Some(wake.map_or(due, |at| at.min(due)));
        }
        if let Some(held) = &self.list.search.held {
            wake = Some(wake.map_or(held.due, |at| at.min(held.due)));
        }
        if let Some(held) = self.list.settling {
            wake = Some(wake.map_or(held.due, |at| at.min(held.due)));
        }
        if awaiting {
            let poll = now + HTML_COMMIT_POLL;
            wake = Some(wake.map_or(poll, |due| due.min(poll)));
        }
        #[cfg(demo)]
        if let Some(due) = demo_wake {
            wake = Some(wake.map_or(due, |at| at.min(due)));
        }
        event_loop.set_control_flow(match wake {
            Some(at) => ControlFlow::WaitUntil(at),
            None => ControlFlow::Wait,
        });
    }
}
