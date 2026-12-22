use super::*;

/// What the open message's programs offered, and the bookkeeping that
/// keeps a stale answer from landing on another message.
pub(crate) struct ActionsState {
    /// Identifies the message whose actions are wanted. Shared with the
    /// worker so a program still running for a message the reader has left
    /// is stopped rather than waited out.
    pub(crate) epoch: Arc<AtomicU64>,
    pub(crate) generation: u64,
    /// The message the pane's block belongs to, and the programs it came
    /// from. A row refresh that names the same programs asks nothing, which
    /// is what stops the block being torn down and rebuilt on every list
    /// update.
    pub(crate) shown_for: Option<(i64, Vec<String>)>,
    /// Identifies the latest press, so an answer for one the reader has
    /// moved past is dropped.
    pub(crate) command_generation: u64,
    pub(crate) cache: ActionCache,
    /// When the open message's programs are next looked at on disk. Set
    /// only while the open message names any, so a session sitting on a
    /// message without them wakes for nothing.
    pub(crate) recheck: Option<Instant>,
    /// The codes already handed over this session, as `<id>:<code>`.
    /// The same message is read on arrival and again when it is opened,
    /// and one code is worth one notification.
    pub(crate) delivered_codes: HashSet<String>,
}

/// What each message's programs offered, kept so coming back to a message
/// costs nothing and shows what a press produced. Holds the last
/// `REMEMBERED_ACTIONS` messages asked about.
#[derive(Default)]
pub(crate) struct ActionCache {
    held: HashMap<i64, CachedActions>,
    /// Held ids in the order they were first asked about, oldest first.
    order: VecDeque<i64>,
}

impl ActionCache {
    pub(crate) fn get(&self, id: i64) -> Option<&CachedActions> {
        self.held.get(&id)
    }

    pub(crate) fn get_mut(&mut self, id: i64) -> Option<&mut CachedActions> {
        self.held.get_mut(&id)
    }

    /// Keeps one message's answer, letting the oldest go once full.
    pub(crate) fn remember(&mut self, id: i64, answer: CachedActions) {
        if self.held.insert(id, answer).is_none() {
            self.order.push_back(id);
        }
        while self.order.len() > REMEMBERED_ACTIONS {
            if let Some(oldest) = self.order.pop_front() {
                self.held.remove(&oldest);
            }
        }
    }

    pub(crate) fn forget(&mut self, id: i64) {
        if self.held.remove(&id).is_some() {
            self.order.retain(|held| *held != id);
        }
    }

    pub(crate) fn clear(&mut self) {
        self.held.clear();
        self.order.clear();
    }
}

impl App {
    /// Puts the message's block in the pane, from the cache when it has it
    /// and from its programs when it does not.
    ///
    /// The names come from the row, which the rewrite worker already
    /// answered, so this knows before the body is drawn whether a block is
    /// coming and the body can wait for it instead of being pushed aside a
    /// moment later.
    pub(crate) fn ask_for_actions(&mut self, id: i64) {
        let names: Vec<String> = self
            .list.messages
            .rewrite(id)
            .map(|rewrite| rewrite.actions().to_vec())
            .unwrap_or_default();
        // Already holding, or already waiting for, exactly this. Asking
        // again would run the programs a second time and blink the block
        // out and back while they did.
        if self.actions.shown_for.as_ref().is_some_and(|held| held.0 == id && held.1 == names) {
            return;
        }
        self.actions.shown_for = Some((id, names.clone()));
        self.actions.generation = self.actions.generation.wrapping_add(1);
        self.actions.epoch.store(self.actions.generation, Ordering::Relaxed);
        if names.is_empty() {
            // Nothing to wait for, so the body is the body.
            self.reader.body.clear_actions();
            return;
        }
        // Read before the run, so a program written while it runs stamps
        // as the old one and is asked again rather than settling into the
        // cache as current.
        let stamps = self.action_stamps(&names);
        if let Some(cached) = self.actions.cache.get(id)
            && cached.names == names
            && cached.stamps == stamps
        {
            self.reader.body.set_actions(cached.actions.clone());
            if !cached.body.is_empty() {
                self.reader.body.set_action_output(cached.body.clone());
            }
            return;
        }
        // The block stands in for the body, so the body is held back until
        // the programs answer instead of being drawn and then replaced.
        self.reader.body.expect_actions();
        let job = ActionCommand { generation: self.actions.generation, id, names, stamps };
        if self.workers.action.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_message_action_worker_stopped());
        }
    }

    pub(crate) fn apply_actions_result(&mut self, result: ActionsResult) {
        // Kept whatever the reader has moved on to: the answer is this
        // message's, and coming back to it should cost nothing. A run that
        // was given up on is not an answer and is never remembered.
        if result.complete {
            self.actions.cache.remember(
                result.id,
                CachedActions {
                    names: result.names,
                    stamps: result.stamps,
                    actions: result.actions.clone(),
                    body: Vec::new(),
                },
            );
        }
        if result.generation != self.actions.generation
            || self.list.messages.selected != Some(result.id)
        {
            return;
        }
        for code in result.actions.codes.clone() {
            let from = self
                .list.messages
                .rows
                .iter()
                .find(|row| row.id == result.id)
                .map(|row| row.from_name.clone().unwrap_or_else(|| row.from_addr.clone()))
                .unwrap_or_default();
            self.offer_code(result.id, &from, &code);
        }
        self.reader.body.set_actions(result.actions);
        self.request_redraw();
    }

    /// Hands one code to the system, where a browser asking for it can
    /// offer it. Posted once per message and code: mail is read for codes
    /// as it arrives and again when the reader opens it, and two of the
    /// same notification would be two of the same code to choose between.
    pub(crate) fn offer_code(
        &mut self,
        id: i64,
        from: &str,
        code: &crate::rules::message_actions::VerificationCode,
    ) {
        if !self.config.general.verification_codes {
            return;
        }
        let once = format!("{id}:{}", code.value);
        if !self.actions.delivered_codes.insert(once) {
            return;
        }
        let body = match &code.domain {
            Some(domain) => crate::labels::verification_codes::bound_body(&code.value, domain),
            None => crate::labels::verification_codes::body(&code.value),
        };
        platform::codes::deliver(
            &crate::labels::verification_codes::title(from),
            &body,
            &format!("{}-{id}-{}", crate::shared::APP_NAME, code.value),
        );
    }

    pub(crate) fn apply_action_command(&mut self, result: ActionCommandResult) {
        if result.generation != self.actions.command_generation
            || self.list.messages.selected != Some(result.id)
        {
            return;
        }
        // The button that was running is the one this answers for; a press
        // on another one has already replaced the block.
        if self.reader.body.action_running() != Some(result.index) {
            return;
        }
        self.reader.body.set_action_output(result.lines.clone());
        if let Some(cached) = self.actions.cache.get_mut(result.id) {
            // A stand-in for a command that printed nothing is not kept: it
            // would stand in the program's own block's place on every
            // return to the message. It also drops whatever an earlier
            // press left, which the reader has now replaced.
            cached.body = match result.remember {
                true => result.lines,
                false => Vec::new(),
            };
        }
        self.request_redraw();
    }

    /// Runs the command behind a button the reader pressed.
    pub(crate) fn press_button(&mut self, index: usize) {
        let Some(button) = self.reader.body.buttons().get(index).cloned() else { return };
        let Some(id) = self.list.messages.selected else { return };
        self.actions.command_generation = self.actions.command_generation.wrapping_add(1);
        self.reader.body.set_action_running(index);
        let job = ActionCommandJob {
            generation: self.actions.command_generation,
            id,
            index,
            command: button.command,
        };
        if self.workers.action_command.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_action_command_worker_stopped());
        }
        self.request_redraw();
    }

    /// The write times of the programs `names` name, or a stamp per name
    /// that matches nothing when the actions directory cannot be found —
    /// which never equals a later reading, so an answer is asked for again
    /// rather than held against a directory nobody can see.
    pub(crate) fn action_stamps(&self, names: &[String]) -> Vec<Option<SystemTime>> {
        match crate::rules::message_actions::actions_dir_path() {
            Ok(directory) => crate::rules::message_actions::stamps(names, &directory),
            Err(_) => vec![None; names.len()],
        }
    }

    /// Drops one message's remembered answer, so the next ask runs its
    /// programs again instead of reading the cache.
    pub(crate) fn forget_message_actions(&mut self, id: i64) {
        self.actions.cache.forget(id);
        if self.actions.shown_for.as_ref().is_some_and(|held| held.0 == id) {
            self.actions.shown_for = None;
        }
    }

    /// Looks at the programs the open message names and asks them again if
    /// any has been written since it answered. Run from the idle handler,
    /// so an edit lands in an open message on its own.
    pub(crate) fn recheck_action_programs(&mut self) {
        let Some(id) = self.list.messages.selected else { return };
        let Some(cached) = self.actions.cache.get(id) else { return };
        if self.action_stamps(&cached.names) == cached.stamps {
            return;
        }
        self.forget_message_actions(id);
        self.ask_for_actions(id);
        self.request_redraw();
    }

    /// Drops every remembered answer and asks again for the open message.
    /// Editing the rules must not leave buttons standing that the rules no
    /// longer offer.
    pub(crate) fn forget_actions(&mut self) {
        self.actions.cache.clear();
        self.actions.shown_for = None;
        match self.list.messages.selected {
            Some(id) => self.ask_for_actions(id),
            None => self.reader.body.clear_actions(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn answer(name: &str) -> CachedActions {
        CachedActions {
            names: vec![name.to_string()],
            stamps: vec![None],
            actions: crate::rules::message_actions::MessageActions::default(),
            body: Vec::new(),
        }
    }

    #[test]
    fn a_full_cache_lets_go_of_the_message_asked_about_first() {
        let mut cache = ActionCache::default();
        for id in 0..=(REMEMBERED_ACTIONS as i64) {
            cache.remember(id, answer("a"));
        }
        assert!(cache.get(0).is_none());
        assert!(cache.get(1).is_some());
        assert!(cache.get(REMEMBERED_ACTIONS as i64).is_some());
    }

    #[test]
    fn remembering_a_message_again_replaces_its_answer_and_keeps_its_place() {
        let mut cache = ActionCache::default();
        cache.remember(1, answer("old"));
        cache.remember(1, answer("new"));
        assert_eq!(cache.get(1).map(|held| held.names.clone()), Some(vec!["new".to_string()]));
        // One slot, not two: the rest of the room is still there.
        for id in 2..=(REMEMBERED_ACTIONS as i64) {
            cache.remember(id, answer("a"));
        }
        assert!(cache.get(1).is_some());
    }

    #[test]
    fn a_forgotten_message_frees_its_slot() {
        let mut cache = ActionCache::default();
        cache.remember(1, answer("a"));
        cache.forget(1);
        assert!(cache.get(1).is_none());
        for id in 2..=(REMEMBERED_ACTIONS as i64 + 1) {
            cache.remember(id, answer("a"));
        }
        assert!(cache.get(2).is_some());
    }
}
