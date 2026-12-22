use super::*;

impl App {
    pub(crate) fn mark_messages(
        &mut self,
        target: MarkTarget,
        action: MarkAction,
    ) -> Result<(), Box<dyn Error>> {
        // Cleared here rather than where it is read, so a mark that stops
        // short of recording anything does not leave it standing for the
        // next one.
        let coalesce = self.undo.take_coalesce();
        // Inspect reads the message the pane holds rather than a set of
        // ids, so a scope narrows nothing: `M i` inspects the open message
        // the same as `m i`.
        if action == MarkAction::Inspect {
            self.toggle_inspect();
            return Ok(());
        }
        // The links are the open message's too, so `M l` lists the same
        // ones `m l` does.
        if action == MarkAction::Links {
            self.toggle_links();
            return Ok(());
        }
        // The format is the pane's too: `m h` switches the open message
        // between its text and HTML parts, whatever the scope.
        if action == MarkAction::Format {
            if self.reader.body.toggle_format() {
                self.request_redraw();
            }
            return Ok(());
        }
        let ids = marked_ids(
            target,
            &self.list.messages.rows,
            self.list.messages.selected,
            &self.list.messages.marked,
        );
        if ids.is_empty() {
            return Ok(());
        }
        // Recorded before the write, so `u` puts back what the messages
        // held rather than what this mark leaves them holding. Move, Tag
        // and Edit Tags record when their picker is answered: one that is
        // cancelled changes nothing to take back.
        match action {
            MarkAction::Read
            | MarkAction::Unread
            | MarkAction::Flagged
            | MarkAction::FlagColor(_) if !coalesce => self.record_flag_undo(&ids),
            MarkAction::Archive | MarkAction::Delete => self.record_location_undo(&ids),
            _ => {}
        }
        let (read, flagged, toggle_flagged, color) = match action {
            MarkAction::Read => (Some(true), None, false, None),
            MarkAction::Unread => (Some(false), None, false, None),
            MarkAction::Flagged => {
                // Acting now and holding the door open for a digit: one
                // pressed straight after recolors what this just flagged.
                self.input.chord = Some(Chord::FlagDigit(target));
                (None, None, true, None)
            }
            // 0 is the plain flag, and asking for the plain flag on a
            // message that has none is how the flag comes off.
            MarkAction::FlagColor(0) => (None, Some(false), false, Some(0)),
            MarkAction::FlagColor(color) => (None, Some(true), false, Some(color)),
            MarkAction::Move => {
                self.open_move_picker(ids);
                return Ok(());
            }
            MarkAction::Tag => {
                self.open_tag_picker(ids);
                return Ok(());
            }
            MarkAction::Save => {
                self.save_messages(&ids);
                return Ok(());
            }
            MarkAction::EditTags => {
                self.open_tag_editor(ids);
                return Ok(());
            }
            MarkAction::Note => {
                self.open_note_editor(ids);
                return Ok(());
            }
            MarkAction::Delete => {
                self.delete_messages(ids)?;
                return Ok(());
            }
            // No optimistic row removal: archived messages stay visible in
            // the recent/account views; the post-commit refresh updates the
            // folder view.
            MarkAction::Archive => {
                self.workers.mark
                    .send(MarkCommand::Archive { message_ids: ids })?;
                return Ok(());
            }
            MarkAction::Inspect | MarkAction::Links | MarkAction::Format => {
                unreachable!("answered above, without ids")
            }
        };
        // The counts move with the row, not with the commit and the recount
        // behind it.
        let shift = read.and_then(|read| self.unread_shift(&ids, read));
        // Held with the write it describes: rows read from the store before
        // it commits predate the mark, and the reader is looking at them.
        let paint = FlagPaint::resolved(
            &self.list.messages.rows,
            &ids,
            read,
            flagged,
            toggle_flagged,
            color,
        );
        self.workers.mark
            .send_marking(
                MarkCommand::Flags {
                    message_ids: ids.clone(),
                    read,
                    flagged,
                    toggle_flagged,
                    color,
                },
                QueuedMark { shift: shift.clone(), paint: Some(paint.clone()), removed: HashSet::new() },
            )?;
        if let Some(shift) = shift {
            shift_folder_counts(&mut self.sidebar.counts, &shift.sites, shift.read);
            self.repaint_folder_entries();
        }

        // Reflect the requested change immediately; the worker refreshes the
        // collection after SQLite commits (or restores it after an error).
        paint.apply(&mut self.list.messages.rows);
        self.request_redraw();
        Ok(())
    }

    /// What this mark does to the sidebar counts, so the folder tree can
    /// answer the keystroke rather than the write behind it. `None` when it
    /// moves nothing.
    pub(crate) fn unread_shift(&mut self, ids: &[i64], read: bool) -> Option<UnreadShift> {
        // Only counters that count unread mail move with a read/unread
        // mark. Anything else the rules count is left to the recount rather
        // than shifted to a number it never had.
        if !self.rules.badge.folder_counts_follow_unread() {
            return None;
        }
        // The rows on screen say which messages this mark actually changes.
        // The store cannot: during a run of marks its flags still describe
        // the writes queued behind this one, so asking it would drop the
        // second half of every toggle and leave the counts off by that mark.
        // Marks are always made on listed rows, so an id with no row is one
        // whose state nothing here knows — it moves nothing.
        let painted: HashMap<i64, bool> =
            self.list.messages.rows.iter().map(|row| (row.id, row.unread)).collect();
        let ids = ids
            .iter()
            .copied()
            .filter(|id| painted.get(id).is_some_and(|unread| *unread == read))
            .collect::<Vec<_>>();
        if ids.is_empty() {
            return None;
        }
        let sites = match self.store.count_sites(&ids) {
            Ok(sites) => sites,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_sidebar_counts_not_moved(&error));
                return None;
            }
        };
        (!sites.is_empty()).then_some(UnreadShift { sites, read })
    }

    /// `m D` / `M D`: queues the trash move and drops the rows immediately;
    /// the worker's refresh corrects the list if the delete fails. Until the
    /// write commits, rows read from the store still list them, and the
    /// queued mark keeps them off.
    pub(crate) fn delete_messages(&mut self, ids: Vec<i64>) -> Result<(), Box<dyn Error>> {
        self.workers.mark.send_marking(
            MarkCommand::Delete { message_ids: ids.clone() },
            QueuedMark { removed: ids.iter().copied().collect(), ..QueuedMark::default() },
        )?;
        let previous = self.list.messages.selected;
        self.list.messages.remove_rows(&ids.into_iter().collect());
        if self.list.messages.selected != previous
            && let Some(id) = self.list.messages.selected
        {
            self.show_message(id);
        }
        self.request_redraw();
        Ok(())
    }

    /// Remembers the read and flag state these messages are in.
    pub(crate) fn record_flag_undo(&mut self, ids: &[i64]) {
        let prior = self.held_flags(ids);
        self.record_undo(prior, ids);
    }

    /// Remembers the folder each of these messages is stored in, before a
    /// move, a delete or an archive takes them out of it.
    pub(crate) fn record_location_undo(&mut self, ids: &[i64]) {
        let prior = self.held_locations(ids);
        self.record_undo(prior, ids);
    }

    /// Remembers the manual tag edits these messages carry, before a tag
    /// is added or the whole line is rewritten.
    pub(crate) fn record_tag_undo(&mut self, ids: &[i64]) {
        let prior = self.held_tags(ids);
        self.record_undo(prior, ids);
    }

    /// Puts a step on the undo stack, with the list on screen and the
    /// message the selection goes back to.
    fn record_undo(&mut self, prior: Option<Prior>, ids: &[i64]) {
        let Some(prior) = prior else { return };
        let selected = self.list.messages.selected.filter(|id| ids.contains(id));
        let Some(focus) = selected.or_else(|| ids.first().copied()) else { return };
        let place = Place { scope: self.list.scope.clone(), focus };
        self.undo.push(UndoStep { prior, place });
    }

    /// The read and flag state these messages are in. The rows on screen
    /// are the record, not the store: during a run of marks the store
    /// still describes the writes queued behind this one, while the rows
    /// carry what the reader is looking at. A message with no row, which
    /// is what an undo made from another list meets, is read from the
    /// store.
    fn held_flags(&self, ids: &[i64]) -> Option<Prior> {
        let mut held: HashMap<i64, FlagState> = self
            .list.messages
            .rows
            .iter()
            .filter(|row| ids.contains(&row.id))
            .map(|row| {
                let state =
                    FlagState { read: !row.unread, flagged: row.flagged, color: row.flag_color };
                (row.id, state)
            })
            .collect();
        let unlisted: Vec<i64> = ids.iter().copied().filter(|id| !held.contains_key(id)).collect();
        if !unlisted.is_empty() {
            match self.store.message_flag_states(&unlisted) {
                Ok(stored) => held.extend(stored.into_iter().map(|(id, read, flagged, color)| {
                    (id, FlagState { read, flagged, color })
                })),
                Err(error) => crate::debug_log!(
                    "{}",
                    crate::labels::diagnostics::warning_this_flag_change_cannot_taken_back(&error)
                ),
            }
        }
        let states: Vec<(i64, FlagState)> = ids
            .iter()
            .filter_map(|id| held.get(id).map(|state| (*id, state.clone())))
            .collect();
        if states.is_empty() {
            return None;
        }
        Some(Prior::Flags(group_by_state(states, |ids, state| PriorFlags { ids, state })))
    }

    /// The folder each of these messages is stored in.
    fn held_locations(&self, ids: &[i64]) -> Option<Prior> {
        let locations = match self.store.message_locations(ids) {
            Ok(locations) => locations,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_this_move_cannot_taken_back(&error));
                return None;
            }
        };
        let groups = group_by_state(
            locations.into_iter().map(|(id, account, folder)| (id, (account, folder))),
            |ids, (account, folder)| PriorLocation { ids, account, folder },
        );
        (!groups.is_empty()).then_some(Prior::Location(groups))
    }

    /// The manual tag edits these messages carry.
    fn held_tags(&self, ids: &[i64]) -> Option<Prior> {
        let edits = match self.store.manual_tag_edits(ids) {
            Ok(edits) => edits,
            Err(error) => {
                crate::debug_log!("{}", crate::labels::diagnostics::warning_this_tag_change_cannot_taken(&error));
                return None;
            }
        };
        let groups = group_by_state(
            edits.into_iter().map(|(id, add, remove)| (id, (add, remove))),
            |ids, (add, remove)| PriorTags { ids, add, remove },
        );
        (!groups.is_empty()).then_some(Prior::Tags(groups))
    }

    /// The state the messages a step restores are in now, as the step
    /// that puts them back.
    fn held_state(&self, step: &UndoStep) -> Option<UndoStep> {
        let ids = step.prior.ids();
        let prior = match step.prior {
            Prior::Flags(_) => self.held_flags(&ids),
            Prior::Location(_) => self.held_locations(&ids),
            Prior::Tags(_) => self.held_tags(&ids),
        }?;
        Some(UndoStep { prior, place: step.place.clone() })
    }

    /// `u`: hands the state the last action took the messages out of back
    /// to the mark worker, which writes, pushes and refreshes it the way
    /// it does the action itself, and goes back to where the action was
    /// made. The state it replaces is kept for `U`.
    pub(crate) fn undo_last(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(step) = self.undo.pop() else { return Ok(()) };
        if let Some(current) = self.held_state(&step) {
            self.undo.push_redo(current);
        }
        self.replay_step(step)
    }

    /// `U`: puts back what the last undo took back.
    pub(crate) fn redo_last(&mut self) -> Result<(), Box<dyn Error>> {
        let Some(step) = self.undo.pop_redo() else { return Ok(()) };
        if let Some(current) = self.held_state(&step) {
            self.undo.push_after_redo(current);
        }
        self.replay_step(step)
    }

    /// Writes a step's state, then shows the list it was made in with its
    /// message selected. The writes go first: they read the rows on
    /// screen, which a change of list empties.
    fn replay_step(&mut self, step: UndoStep) -> Result<(), Box<dyn Error>> {
        match step.prior {
            Prior::Flags(groups) => {
                for group in groups {
                    self.restore_flags(&group)?;
                }
            }
            Prior::Location(groups) => {
                for group in groups {
                    self.workers.mark
                        .send(MarkCommand::Move {
                            message_ids: group.ids,
                            account: group.account,
                            target: group.folder,
                        })?;
                }
            }
            Prior::Tags(groups) => {
                for group in groups {
                    self.workers.mark
                        .send(MarkCommand::EditTags {
                            message_ids: group.ids,
                            add: group.add,
                            remove: group.remove,
                        })?;
                }
            }
        }
        if step.place.scope != self.list.scope {
            self.show_scope(step.place.scope)?;
        }
        self.reveal_message(step.place.focus);
        self.request_redraw();
        Ok(())
    }

    /// One group of an undone flag mark: the same queued write, count
    /// shift and immediate repaint the mark itself makes.
    pub(crate) fn restore_flags(&mut self, group: &PriorFlags) -> Result<(), Box<dyn Error>> {
        let PriorFlags { ids, state } = group;
        let shift = self.unread_shift(ids, state.read);
        let paint = FlagPaint::resolved(
            &self.list.messages.rows,
            ids,
            Some(state.read),
            Some(state.flagged),
            false,
            Some(state.color),
        );
        self.workers.mark
            .send_marking(
                MarkCommand::Flags {
                    message_ids: ids.clone(),
                    read: Some(state.read),
                    flagged: Some(state.flagged),
                    toggle_flagged: false,
                    color: Some(state.color),
                },
                QueuedMark { shift: shift.clone(), paint: Some(paint.clone()), removed: HashSet::new() },
            )?;
        if let Some(shift) = shift {
            shift_folder_counts(&mut self.sidebar.counts, &shift.sites, shift.read);
            self.repaint_folder_entries();
        }
        paint.apply(&mut self.list.messages.rows);
        Ok(())
    }

    /// Moves the message-list selection, opening whatever it lands on.
    /// Space: marks the selected message, then moves on to the next one so
    /// a run of messages is marked with repeated presses. The last row has
    /// nowhere to go and keeps the selection.
    pub(crate) fn toggle_mark_and_advance(&mut self) {
        if self.list.messages.toggle_marked() {
            self.request_redraw();
            self.select_message(ListAction::NextRow);
        }
    }

    /// Shift-Space: marks the selected conversation, then moves past it.
    pub(crate) fn toggle_thread_mark_and_advance(&mut self) {
        if self.list.messages.toggle_thread_marked() {
            self.request_redraw();
            let rect = self.pane_rect(Pane::MessageList);
            let metrics = self.metrics();
            if self.list.messages.select_past_thread(rect, &metrics) == KeyFlow::Handled
                && let Some(id) = self.list.messages.selected
            {
                self.show_message(id);
            }
        }
    }
}
