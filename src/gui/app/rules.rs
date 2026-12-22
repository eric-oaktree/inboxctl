use super::*;

/// The display rules, and how much of the list they have been run over.
pub(crate) struct Rewrites {
    /// The active display rules (From/subject restyling); re-evaluated over the
    /// loaded rows whenever the rows or the rules change.
    pub(crate) rules: DisplayRules,
    /// Identifies the latest rewrite request so stale styling is ignored.
    pub(crate) generation: u64,
    /// The band of lines the rewrites in hand were asked for, or `None`
    /// when the rows, the rules or the view moved and the next frame has to
    /// ask again. Display rules are evaluated over what the pane can draw,
    /// so scrolling into unrewritten rows is what asks for more.
    pub(crate) band: Option<Range<usize>>,
}

impl App {
    /// Puts a parsed display ruleset into effect: re-evaluates it over
    /// the loaded rows and repaints.
    pub(crate) fn apply_display_rules(&mut self, rules: DisplayRules) {
        // The rules themselves changed, so what the programs answered under
        // the old ones is no longer their answer. A row refresh does not
        // come through here, which is why it no longer re-runs them.
        self.forget_actions();
        self.rules.rewrites.rules = rules.clone();
        if self.workers.code.send(CodeCommand::Rules(rules.clone())).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_codes_not_offered("the worker has stopped"));
        }
        if self.workers.rewrite.send(RewriteCommand::Rules(rules)).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rewrite_worker_stopped());
        }
        self.recompute_display_rewrites();
        self.request_redraw();
    }

    /// Asks the badge worker for the Dock badge the current rules imply.
    /// Called whenever the rules change and whenever the sidebar counts are
    /// refreshed — the same moments the stored mail can have moved.
    pub(crate) fn queue_badge(&self) {
        if self.workers.badge.send(self.rules.badge.clone()).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_dock_badge_worker_stopped());
        }
    }

    /// Puts a parsed ruleset's `dot`/`count` rules and the colors its
    /// `file` actions give their folders into effect. The rest of the
    /// ruleset is applied by the rules worker (reclassification).
    pub(crate) fn apply_rules_badge(&mut self, rules: &RuleSet) {
        self.rules.badge = BadgeRules::from_rule_set(rules);
        let paintings = crate::rules::rules_engine::folder_paintings(rules);
        if paintings != self.sidebar.paintings {
            self.sidebar.paintings = paintings;
            self.repaint_folder_entries();
        }
        self.queue_badge();
        self.queue_sidebar_counts();
    }

    /// Puts rules text written outside the Rules window — by the watcher's
    /// reading of an external edit, or by the editor the `editor` key names
    /// — into effect. Text that is already applied (our own Cmd-S writes
    /// come back through the watcher) is dropped.
    pub(crate) fn apply_rules_text(&mut self, text: String) {
        if text == self.rules.applied.rules {
            return;
        }
        // A line that does not parse is reported and left out; the rest
        // of the file applies.
        let (mut rules, errors) =
            crate::rules::rules_engine::parse::parse_rules_lenient(&text, &self.known_folders());
        if !errors.is_empty() {
            crate::debug_log!("{}", crate::labels::diagnostics::rules_file_changed_disk_but_invalid(&errors));
        }
        if let Err(error) = crate::rules::rules_engine::resolve_address_lists(&mut rules) {
            crate::debug_log!("{}", crate::labels::diagnostics::cannot_read_address_lists(&error));
        }
        self.apply_rules_badge(&rules);
        self.send_rules_job(RulesJob::Full {
            rules,
            priority: self.visible_message_ids(),
        });
        self.follow_disk_edit(&EditedFile::Rules, &text, error_lines(&errors));
        self.rules.applied.rules = text;
    }

    /// Puts display-rules text written outside the Display Rules window —
    /// by the watcher's reading of an external edit, or by the editor the
    /// `editor` key names — into effect. Text that is already applied (our
    /// own Cmd-S writes come back through the watcher) is dropped, and a
    /// line that does not parse is reported and left out: the rest of the
    /// file applies.
    pub(crate) fn apply_display_rules_text(&mut self, text: String) {
        if text == self.rules.applied.display_rules {
            return;
        }
        let (rules, errors) = display_rules::parse_display_rules_lenient(&text);
        if !errors.is_empty() {
            crate::debug_log!("{}", crate::labels::diagnostics::display_rules_changed_disk_but_invalid(&errors));
        }
        self.follow_disk_edit(&EditedFile::DisplayRules, &text, Vec::new());
        self.rules.applied.display_rules = text;
        self.apply_display_rules(rules);
    }

    /// Runs the rules and the display rules again after an address list
    /// changed. Neither file moved, but what `addresslist:<NAME>` matches
    /// did, so both are read again with the lists as they now stand.
    pub(crate) fn reapply_for_address_lists(&mut self) {
        let rules = self.current_rules();
        self.apply_rules_badge(&rules);
        self.send_rules_job(RulesJob::Full {
            rules,
            priority: self.visible_message_ids(),
        });
        // A fresh parse, so the display rules resolve their lists again
        // instead of keeping the ones they were prepared with.
        let (rules, errors) = display_rules::parse_display_rules_lenient(&self.rules.applied.display_rules);
        if !errors.is_empty() {
            crate::debug_log!("{}", crate::labels::diagnostics::display_rules_invalid_n(&errors));
        }
        self.apply_display_rules(rules);
    }

    /// The rules of the applied rules text that parse, with the address
    /// lists they name read off disk. The lines that do not parse are
    /// reported where they were written.
    pub(crate) fn current_rules(&self) -> RuleSet {
        let (mut rules, _) = crate::rules::rules_engine::parse::parse_rules_lenient(
            &self.rules.applied.rules,
            &crate::rules::rules_engine::parse::KnownFolders::unchecked(),
        );
        if let Err(error) = crate::rules::rules_engine::resolve_address_lists(&mut rules) {
            crate::debug_log!("{}", crate::labels::diagnostics::cannot_read_address_lists(&error));
        }
        rules
    }

    /// Re-runs the applied ruleset over the store. A rule reads message
    /// state (`is:unread`, `in:`, dates), so whatever it derives — tags,
    /// placements, the folders those placements create — only follows the
    /// mail once classification runs again. Marking, moving and syncing all
    /// change that state, so each of them asks for a run. The worker is
    /// latest-wins, so a burst of changes costs one pass.
    pub(crate) fn queue_reclassify(&self) {
        let rules = self.current_rules();
        // Which messages changed is already recorded in the store, by the
        // writers that changed them; the worker drains that queue.
        self.send_rules_job(RulesJob::Delta { rules });
    }

    /// Hands a job to the rules worker, reporting a worker that has stopped.
    pub(crate) fn send_rules_job(&self, job: RulesJob) {
        if self.workers.rules.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_rules_apply_worker_stopped());
        }
    }

    /// Re-evaluates the display rules over the loaded rows (plus the
    /// shown message) and hands the rewrites to the panes that paint
    /// senders. Rules are normal message queries; only these ids are
    /// evaluated, never the whole corpus.
    pub(crate) fn recompute_display_rewrites(&mut self) {
        // Bumped even on the empty-ruleset path, so a result already in
        // flight cannot land after the rules were cleared.
        self.rules.rewrites.generation = self.rules.rewrites.generation.wrapping_add(1);
        if self.rules.rewrites.rules.is_empty() {
            self.list.messages.set_rewrites(HashMap::new());
            self.reader.body.rewrite = None;
            self.reader.body.apply_safe_images();
            return;
        }
        // Which rows to evaluate is a question about the pane's geometry,
        // which the frame answers: the band is taken there and the job goes
        // out from it. Every caller here asks for a repaint.
        self.rules.rewrites.band = None;
    }

    /// Asks the rules worker for the band the message list is about to draw
    /// from, when that is not the band the rewrites in hand were asked for.
    /// A scroll of a row or two stays inside the band and sends nothing; one
    /// that carries the pane onto rows nobody has evaluated sends a job.
    pub(crate) fn request_band_rewrites(&mut self, rect: draw::Rect, m: &UiMetrics) {
        if self.rules.rewrites.rules.is_empty() {
            return;
        }
        // The band carries a screenful of slack past each edge of the pane,
        // so a scroll asks for nothing until it has taken the rows on screen
        // out of what was evaluated. That is one job per screenful crossed
        // rather than one per wheel tick.
        let visible = self.list.messages.visible_band(rect, m);
        let covered = self
            .rules.rewrites.band
            .as_ref()
            .is_some_and(|band| band.start <= visible.start && visible.end <= band.end);
        if covered {
            return;
        }
        let band = self.list.messages.context_band(rect, m);
        self.rules.rewrites.band = Some(band.clone());
        self.rules.rewrites.generation = self.rules.rewrites.generation.wrapping_add(1);
        let mut ids = self.list.messages.band_ids(band);
        // The open message is styled by the same rules and is not always a
        // row in the band, or a row in the list at all.
        if let Some(message) = &self.reader.body.message
            && !ids.contains(&message.id)
        {
            ids.push(message.id);
        }
        let job = RewriteCommand::Compute {
            generation: self.rules.rewrites.generation,
            ids,
            views: self.list.scope.view_names(),
        };
        if self.workers.rewrite.send(job).is_err() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rewrite_worker_stopped());
        }
    }

    pub(crate) fn apply_rewrite_result(&mut self, result: RewriteResult) {
        if result.generation != self.rules.rewrites.generation {
            return;
        }
        let shown_before = self.reader.body.rewrite.as_ref().and_then(|rewrite| rewrite.show);
        self.reader.body.rewrite = self
            .reader.body
            .message
            .as_ref()
            .and_then(|message| result.rewrites.get(&message.id).cloned());
        // A changed `show` preference (a rules edit, or the rewrite landing
        // after the message) takes effect; an unchanged one leaves the
        // reader's own toggle alone.
        if self.reader.body.rewrite.as_ref().and_then(|rewrite| rewrite.show) != shown_before {
            self.reader.body.apply_shown_format();
        }
        // `safe` is re-answered outright: a rule that stopped matching puts
        // the button back, unless the reader already pressed it.
        self.reader.body.apply_safe_images();
        self.list.messages.set_rewrites(result.rewrites);
        // The row is where the programs are named, so a rewrite landing
        // after the message is the first moment this can be asked. It is a
        // no-op when the names have not moved.
        if let Some(id) = self.list.messages.selected {
            self.ask_for_actions(id);
        }
        self.request_redraw();
    }
}
