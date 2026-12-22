//! Two-key commands: the key that opens one, the cheatsheet shown while
//! it waits, and the key that finishes it.

use super::*;

/// The chord whose second key is awaited. One at a time: the key that
/// follows either finishes it or is consumed, so no second chord can open
/// under the first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Chord {
    /// `m`/`M`, and what the mark will land on.
    Mark(MarkTarget),
    /// The one keypress after `m f`, when a digit recolors the flag the
    /// mark just set. Any other key is an ordinary key.
    FlagDigit(MarkTarget),
    /// `a`, awaiting the digit naming a button.
    Action,
    Options,
    /// `o d`, a prefix of its own: the third key picks the window.
    Developer,
    /// `z`, awaiting what to do to the thread folds.
    Fold,
    Config,
    Help,
    Folder,
    New,
    Search(SearchMode),
}

impl Chord {
    /// Whether a cheatsheet is drawn while this chord waits.
    pub(crate) fn hinted(self) -> bool {
        !matches!(self, Chord::FlagDigit(_))
    }
}

impl App {
    /// The chord `press` opens, if it opens one.
    pub(crate) fn chord_opened_by(&self, press: &KeyPress) -> Option<Chord> {
        if let Some(target) = self.input.keymap.mark_target(press) {
            return Some(Chord::Mark(target));
        }
        // Only where there is something to press: `a` is otherwise free
        // for whatever the reader's next keystroke meant.
        if self.input.keymap.opens_actions(press) && !self.reader.body.buttons().is_empty() {
            return Some(Chord::Action);
        }
        if self.input.keymap.opens_options(press) {
            return Some(Chord::Options);
        }
        if self.input.keymap.opens_fold(press) {
            return Some(Chord::Fold);
        }
        if self.input.keymap.opens_config(press) {
            return Some(Chord::Config);
        }
        if self.input.keymap.opens_new(press) {
            return Some(Chord::New);
        }
        if self.input.keymap.opens_folder(press) {
            return Some(Chord::Folder);
        }
        if let Some(mode) = self.input.keymap.opens_search(press) {
            return Some(Chord::Search(mode));
        }
        // Before the search key: a layout that reports Shift-/ as the bare
        // `/` would otherwise open the search input on `?`.
        if self.input.keymap.opens_help(press) {
            return Some(Chord::Help);
        }
        None
    }

    /// Gives a waiting chord its next key. Answers whether the key was
    /// used up; an unknown suffix is, so it cannot trigger another command.
    pub(crate) fn finish_chord(
        &mut self,
        event_loop: &ActiveEventLoop,
        chord: Chord,
        press: &KeyPress,
    ) -> Result<bool, Box<dyn Error>> {
        match chord {
            Chord::FlagDigit(target) => {
                let Some(color) = self.input.keymap.flag_color(press) else { return Ok(false) };
                self.undo.coalesce_next();
                self.mark_messages(target, MarkAction::FlagColor(color))?;
                return Ok(true);
            }
            Chord::Mark(target) => {
                if let Some(action) = self.input.keymap.mark_action(press) {
                    self.mark_messages(target, action)?;
                    return Ok(true);
                }
            }
            Chord::Help => match self.input.keymap.help_action(press) {
                Some(HelpAction::Browser) => self.open_help_window(event_loop)?,
                Some(HelpAction::Shortcuts) => self.open_shortcuts_window(event_loop)?,
                Some(HelpAction::BugReport) => self.open_bug_report_window(event_loop)?,
                Some(HelpAction::About) => self.open_about_window(event_loop)?,
                None => {}
            },
            Chord::Folder => {
                if let Some(command) = self.input.keymap.folder_command(press) {
                    self.folder_sequence(command)?;
                }
            }
            Chord::New => match self.input.keymap.new_action(press) {
                Some(NewAction::Message) => self.open_compose_window(event_loop)?,
                Some(NewAction::Reply(kind)) => self.open_reply_window(event_loop, kind)?,
                Some(NewAction::Edit) => self.open_draft_window(event_loop, false)?,
                Some(NewAction::Template) => self.open_draft_window(event_loop, true)?,
                None => {}
            },
            Chord::Search(mode) => {
                if let Some(action) = self.input.keymap.search_action(press) {
                    self.search_from_message(mode, action);
                }
            }
            Chord::Developer => match self.input.keymap.developer_action(press) {
                Some(DeveloperAction::Debug) => self.open_debug_window(event_loop)?,
                Some(DeveloperAction::Message) => self.toggle_details(),
                Some(DeveloperAction::SlowQueries) => self.open_slow_query_window(event_loop)?,
                Some(DeveloperAction::RebuildSearchIndex) => self.rebuild_search_index(),
                None => {}
            },
            Chord::Fold => {
                if let Some(action) = self.input.keymap.fold_action(press) {
                    self.fold_threads(action);
                }
            }
            Chord::Action => {
                if let Some(digit) = self.input.keymap.link_number(press) {
                    self.press_button(usize::from(digit) - 1);
                }
            }
            Chord::Options => match self.input.keymap.option_action(press) {
                Some(OptionAction::Threading) => {
                    let rect = self.pane_rect(Pane::MessageList);
                    let metrics = self.metrics();
                    self.list.messages.toggle_threading(rect, &metrics);
                    self.save_layout_state();
                }
                Some(OptionAction::Developer) => self.input.chord = Some(Chord::Developer),
                None => {}
            },
            Chord::Config => match self.input.keymap.config_action(press) {
                Some(ConfigAction::AddressLists) => self.open_addresslist_picker()?,
                Some(ConfigAction::Rules) => self.open_rules_editor()?,
                Some(ConfigAction::DisplayRules) => self.open_display_rules_editor()?,
                Some(ConfigAction::Settings) => self.open_settings_editor()?,
                Some(ConfigAction::Account) => self.open_connection_wizard(),
                Some(ConfigAction::Passphrases) => self.open_file_editor(EditedFile::Passphrases)?,
                None => {}
            },
        }
        self.request_redraw();
        Ok(true)
    }

    /// The cheatsheet along the foot of the message list while a chord
    /// waits for its second key.
    pub(crate) fn draw_chord_hint(&mut self, frame: &Frame, metrics: &UiMetrics) {
        let Some(chord) = self.input.chord.filter(|chord| chord.hinted()) else { return };
        let pane = frame.rect_of_pane(Pane::MessageList).unwrap_or(NO_ROOM);
        let sheet = draw::Rect {
            x: pane.x,
            y: (pane.bottom() - metrics.header_height).max(pane.y),
            w: pane.w,
            h: metrics.header_height.min(pane.h),
        };
        self.surface.canvas.fill_rect(sheet, style().selected_bg);
        let baseline = sheet.y + (sheet.h - metrics.line_height) / 2.0 + metrics.ascent;
        let buttons;
        let hint = match chord {
            Chord::Mark(target) | Chord::FlagDigit(target) => self.input.keymap.hint(HintFor::Mark(target)),
            Chord::Action => {
                let offered: Vec<String> = self
                    .reader.body
                    .buttons()
                    .iter()
                    .take(9)
                    .enumerate()
                    .map(|(index, button)| lb::hint_button(index + 1, &button.label))
                    .collect();
                buttons = lb::hint_buttons(&offered.join("    "));
                &buttons
            }
            Chord::Config => self.input.keymap.hint(HintFor::Config),
            Chord::Developer => self.input.keymap.hint(HintFor::Developer),
            Chord::Fold => self.input.keymap.hint(HintFor::Fold),
            Chord::Help => self.input.keymap.hint(HintFor::Help),
            Chord::New => self.input.keymap.hint(HintFor::New),
            Chord::Search(mode) => self.input.keymap.hint(HintFor::Search(mode)),
            Chord::Folder => self.input.keymap.hint(HintFor::Folder(self.sidebar.state.show_hidden)),
            Chord::Options => self.input.keymap.hint(HintFor::Options(self.list.messages.threaded)),
        };
        self.text.draw_text(
            &mut self.surface.canvas,
            hint,
            sheet.x + metrics.pad,
            baseline,
            metrics.font_size,
            style().selected_text,
            sheet,
        );
    }
}
