//! The window's state, and what every part of it shares.

use super::*;

mod actions;
mod aux;
mod chord;
mod collection;
mod dialog;
mod composer;
mod editors;
mod external_editor;
mod folders;
mod handler;
mod inline_editor;
mod keyboard;
mod marks;
mod message;
mod paint;
mod pickers;
mod pointer;
mod remote;
mod rules;
mod search;
mod settings;
mod sidebar;
mod state_files;
mod wizard;

pub(crate) use actions::*;
pub(crate) use aux::*;
pub(crate) use chord::*;
pub(crate) use dialog::*;
pub(crate) use editors::*;
pub(crate) use paint::*;
pub(crate) use pointer::*;
pub(crate) use rules::*;
pub(crate) use search::*;
pub(crate) use sidebar::*;
pub(crate) use state_files::*;
pub(crate) use composer::*;
pub(crate) use message::*;
#[cfg(demo)]
pub(crate) use remote::*;
pub(crate) use settings::*;

pub(crate) fn unix_now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |since| since.as_secs() as i64)
}

/// The message pane and whatever stands over it: the body, the links
/// list, a composer, an editor, the native HTML view.
pub(crate) struct Reader {
    /// Identifies the selected message so stale body results are ignored.
    pub(crate) generation: u64,
    pub(crate) body: BodyView,
    /// The open message's links, listed over the message pane; `None`
    /// whenever the pane is showing something else.
    pub(crate) links: Option<LinksView>,
    /// The message being written in the message pane, under
    /// `compose_mail = "pane"`; `None` whenever nothing is being written
    /// there.
    pub(crate) compose: Option<PaneComposer>,
    /// A message set aside with `stash_draft`, whole: the pane and the
    /// keyboard are the window's again until the same key brings it back.
    pub(crate) stashed: Option<PaneComposer>,
    pub(crate) editors: Editors,
    pub(crate) html: HtmlPane,
}

/// The main window and what is drawn into it.
pub(crate) struct Surface {
    /// Geometry recovered from the previous run, applied when the main
    /// window is first created.
    pub(crate) restored: Option<window_state::WindowGeometry>,
    pub(crate) window: Option<Arc<Window>>,
    pub(crate) presenter: Option<Presenter>,
    pub(crate) canvas: Canvas,
    pub(crate) scale: f64,
    /// Windows owed a frame, painted once the event queue is drained.
    pub(crate) owed: OwedFrames,
    /// When a scrollbar thumb that is fading out wants its next frame.
    /// Nothing else asks for those, the scroll they follow being over.
    pub(crate) scrollbar_frame: Option<Instant>,
    /// Where the next painted frame is to be written, if anything asked.
    /// Answered after the frame reaches the screen rather than when the
    /// request arrives, so what lands in the file is a frame the window
    /// actually showed.
    pub(crate) capture_to: Option<Capture>,
}

/// The message list: what it shows, the search over it, and the reads it is owed.
pub(crate) struct ListState {
    /// Collection represented by the message pane when search is inactive.
    pub(crate) scope: MessageScope,
    pub(crate) messages: MessagesList,
    pub(crate) search: SearchBar,
    /// A read of the list the incoming changes have asked for and which
    /// waits for them to stop; `None` whenever nothing is owed. See
    /// [`UPDATE_SETTLE`].
    pub(crate) settling: Option<SettlingRead>,
    /// Identifies the latest collection request so rapid clicks are
    /// latest-wins. Shared with the worker, which abandons a scan the moment
    /// this moves past the job it is reading for.
    pub(crate) generation: Arc<AtomicU64>,
    /// A message an undo or a redo selects once the rows that hold it
    /// arrive: the restored message is listed only after its write commits.
    /// Any other change of list or selection drops it.
    pub(crate) reveal: Option<i64>,
}

/// What the rule files last said: the badge rules, the display rules,
/// and each file's applied text.
pub(crate) struct RulesState {
    /// The rules file's `dot`/`count` rules; the display rules' are added
    /// on the way to the worker, and together they badge the one icon.
    pub(crate) badge: BadgeRules,
    pub(crate) applied: AppliedTexts,
    pub(crate) rewrites: Rewrites,
}

/// The keyboard and the pointer: the keymap, a chord in progress, held
/// modifiers, and the selection a drag makes over the screen.
pub(crate) struct Input {
    /// Selection over whatever the window drew, for the text no widget
    /// holds a selection of its own: list rows, folder names, pane titles,
    /// the headers above a webview.
    pub(crate) selection: ScreenSelection,
    /// The active keymap; components resolve their bindings against it.
    pub(crate) keymap: keys::Keymap,
    pub(crate) chord: Option<Chord>,
    /// The modifier keys held, as the window last focused reported them.
    /// One field for every window: winit tracks modifiers per window,
    /// and a window only reports a change it saw itself. A window that
    /// closes under a held chord (Cmd-W) takes the release with it, so
    /// the field is cleared whenever focus moves; see [`Self::focus_moved`].
    pub(crate) modifiers: Modifiers,
    pub(crate) pointer: Pointer,
}

pub(crate) struct App {
    pub(crate) config: Config,
    /// Read-only, and on the event-loop thread. A reader is never made to
    /// wait for a writer in WAL, so nothing the window draws can be held up
    /// by a synchronization pass or a mark; anything the window changes goes
    /// to `store_write` instead.
    pub(crate) store: EmailStore,
    pub(crate) workers: Workers,
    pub(crate) text: TextRenderer,
    /// Lets the UI thread spawn replacement workers after a settings apply.
    pub(crate) proxy: EventLoopProxy<UserEvent>,
    /// Current sync-worker generation; bumping it retires the running set.
    pub(crate) sync_epoch: Arc<AtomicU64>,
    pub(crate) surface: Surface,
    pub(crate) layout: Layouts,
    pub(crate) input: Input,
    pub(crate) sidebar: Sidebar,
    pub(crate) list: ListState,
    /// The picker, prompt or question standing over the panes.
    pub(crate) dialog: Option<Dialog>,
    pub(crate) sheets: Sheets,
    pub(crate) reader: Reader,
    pub(crate) clock: TitleClock,
    pub(crate) rules: RulesState,
    /// The arrangement an older version's `o 3` was left on, kept so
    /// layout.toml goes on holding it while `[ui] layout` says nothing.
    pub(crate) chosen_layout: Option<String>,
    /// The chord whose next key is awaited, while its cheatsheet shows.
    pub(crate) actions: ActionsState,
    pub(crate) undo: UndoStack,
    /// The debug log revision the open Debug window last showed.
    pub(crate) debug_revision: u64,
    /// Secondary system windows (Help, New Message composers).
    pub(crate) aux: HashMap<WindowId, AuxWindow>,
    pub(crate) views: Views,
    /// The handlers can't return errors; the first one stops the loop and
    /// is surfaced after `run_app` returns.
    pub(crate) error: Option<Box<dyn Error>>,
    #[cfg(demo)]
    pub(crate) demo: Demo,
}

/// A frame somebody asked to have written out, and whoever is waiting on
/// it. The benchmark's file watcher waits by watching the directory and
/// leaves the reply empty; the control socket holds its connection open
/// until the frame is on screen and takes the answer here.
pub(crate) struct Capture {
    pub(crate) path: PathBuf,
    pub(crate) reply: Option<control::Reply>,
}

/// The windows owed a frame.
///
/// Presenting blocks on the display's vertical blank, so painting straight
/// out of the event handler puts one such wait between consecutive key
/// presses. A held key repeats faster than that, the presses queue up, and
/// the cursor keeps moving after the key is released. Marking here and
/// painting from `about_to_wait` — after every pending press has been
/// applied — costs one frame per batch instead of one per press.
#[derive(Default)]
pub(crate) struct OwedFrames {
    pub(crate) main: bool,
    pub(crate) aux: Vec<WindowId>,
}

impl OwedFrames {
    pub(crate) fn mark_main(&mut self) {
        self.main = true;
    }

    pub(crate) fn mark_aux(&mut self, window_id: WindowId) {
        if !self.aux.contains(&window_id) {
            self.aux.push(window_id);
        }
    }

    /// The owed frames, clearing them: the main window, then the aux ones.
    pub(crate) fn take(&mut self) -> (bool, Vec<WindowId>) {
        (std::mem::take(&mut self.main), std::mem::take(&mut self.aux))
    }
}

/// What a state file held, or what the window opens on when it cannot be
/// read: a lost window position is a warning, never a reason not to start.
fn restored<T: Default>(
    loaded: Result<T, Box<dyn Error>>,
    warning: impl Fn(&dyn std::fmt::Display) -> String,
) -> T {
    loaded.unwrap_or_else(|error| {
        crate::debug_log!("{}", warning(&*error));
        T::default()
    })
}

impl App {
    /// The window's state as a start finds it: the workers running, and
    /// what the last run left in the state files put back.
    pub(crate) fn new(
        config: Config,
        store: EmailStore,
        text: TextRenderer,
        proxy: EventLoopProxy<UserEvent>,
    ) -> Result<Self, Box<dyn Error>> {
        let Spawned { workers, collection_generation, action_epoch } = Workers::spawn(&proxy, &config);
        let applied_rules_text = crate::rules::rules_engine::load_rules_text()?;
        let applied_config_text =
            std::fs::read_to_string(config::user_config_path()?).unwrap_or_default();
        let applied_display_rules_text =
            std::fs::read_to_string(display_rules::display_rules_file_path()?).unwrap_or_default();

        let restored_window = restored(window_state::load_default(), |error| {
            crate::labels::diagnostics::warning_could_not_restore_window_geometry(error)
        });

        let restored_views = restored(view_state::load_default(), |error| {
            crate::labels::diagnostics::warning_could_not_restore_view_positions(error)
        });

        let restored_folder_state = restored(folder_state::load_default(), |error| {
            crate::labels::diagnostics::warning_could_not_restore_folder_state(error)
        });
        let mut folders = TreeView::new("Folders", lb::SIDEBAR_NO_FOLDERS);
        folders.set_state(&restored_folder_state.collapsed, &restored_folder_state.order);

        let restored_layout = restored(layout_state::load_default(), |error| {
            crate::labels::diagnostics::warning_could_not_restore_layout_state(error)
        });
        let mut messages = MessagesList::new();
        let (date_column, from_column) = restored_layout.columns();
        // The arrangement is configuration; where its boundaries were dragged
        // to is not. A reader who never wrote `[ui] layout` but chose one in a
        // version that had `o 3` keeps what they chose.
        let chosen_layout = restored_layout.chosen_layout().map(str::to_string);
        let restored_layouts = {
            let mut layouts = Layouts::new(layout_spec_for(&config, chosen_layout.as_deref()));
            layouts.apply_dragged(&restored_layout.splits);
            layouts
        };
        messages.set_column_fractions(date_column, from_column);
        messages.set_threaded(restored_layout.threaded());
        messages.configure(&config.ui);

        let block_images = config.ui.block_images;
        let keymap = keys::Keymap::from_config(&config);
        let clock_format = config.ui.clock_format.clone();
        let sync_epoch = Arc::new(AtomicU64::new(0));
        Ok(App {
            config,
            store,
            workers,
            text,
            proxy,
            sync_epoch: Arc::clone(&sync_epoch),
            surface: Surface {
                restored: restored_window,
                window: None,
                presenter: None,
                canvas: Canvas::new(0, 0),
                scale: 1.0,
                owed: OwedFrames::default(),
                scrollbar_frame: None,
                capture_to: None,
            },
            layout: restored_layouts,
            input: Input {
                selection: ScreenSelection::new(),
                keymap,
                chord: None,
                modifiers: Modifiers::default(),
                pointer: Pointer {
                    at: (0.0, 0.0),
                    icon: CursorIcon::Default,
                    splitter: None,
                    scrollbar: None,
                },
            },
            reader: Reader {
                generation: 0,
                body: BodyView::new(block_images),
                links: None,
                compose: None,
                stashed: None,
                editors: Editors {
                    inline: None,
                    #[cfg(feature = "external-editors")]
                    backend: None,
                    #[cfg(feature = "external-editors")]
                    composer_backend: None,
                    #[cfg(feature = "external-editors")]
                    ime_windows: std::collections::HashSet::new(),
                },
                html: HtmlPane {
                    view: None,
                    pending: None,
                    awaiting: false,
                },
            },
            sidebar: Sidebar {
                folders,
                counts: SidebarFolders::default(),
                ranked: Vec::new(),
                tags: TreeView::new("Tags", lb::SIDEBAR_NO_TAGS),
                focus: SidebarFocus::Folders,
                state: restored_folder_state,
                paintings: Vec::new(),
                count_epoch: 0,
                recount_owed: false,
            },
            list: ListState {
                scope: MessageScope::Recent,
                messages,
                search: SearchBar {
                    input: None,
                    origin: None,
                    base: None,
                    history: QueryHistory::default(),
                    generation: 0,
                    last_edit: None,
                    held: None,
                    send_focused: false,
                },
                settling: None,
                generation: collection_generation,
                reveal: None,
            },
            dialog: None,
            clock: TitleClock {
                format: Clock::new(&clock_format),
                ticker: None,
            },
            rules: RulesState {
                badge: BadgeRules::default(),
                applied: AppliedTexts {
                    rules: applied_rules_text,
                    config: applied_config_text,
                    display_rules: applied_display_rules_text,
                },
                rewrites: Rewrites { rules: DisplayRules::default(), generation: 0, band: None },
            },
            chosen_layout,
            actions: ActionsState {
                epoch: action_epoch,
                generation: 0,
                shown_for: None,
                command_generation: 0,
                cache: ActionCache::default(),
                recheck: None,
                delivered_codes: HashSet::new(),
            },
            undo: UndoStack::default(),
            debug_revision: 0,
            sheets: Sheets {
                wizard: None,
                notice: None,
                message_box: None,
            },
            aux: HashMap::new(),
            views: Views {
                state: restored_views,
                dirty: false,
            },
            error: None,
            #[cfg(demo)]
            demo: Demo::default(),
        })
    }

    /// What a start does once the state exists: fills the sidebar, applies
    /// both rule files, and shows the newest mail.
    pub(crate) fn start(&mut self) -> Result<(), Box<dyn Error>> {
        self.apply_folder_choices();
        self.apply_folder_visibility()?;
        self.reload_sidebar()?;
        self.reload_address_colors()?;
        match display_rules::load_display_rules_file() {
            Ok(rules) => self.apply_display_rules(rules),
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning_display_rules_not_applied(&error)),
        }
        // An unparsable rules file costs the badge, not the session: the Rules
        // editor still opens over it so the mistake can be fixed.
        match crate::rules::rules_engine::load_rules_file() {
            Ok(rules) => self.apply_rules_badge(&rules),
            Err(error) => crate::debug_log!("{}", crate::labels::diagnostics::warning(&error)),
        }
        self.sync_clock();
        self.show_recent()?;
        Ok(())
    }

    pub(crate) fn fail(&mut self, event_loop: &ActiveEventLoop, error: Box<dyn Error>) {
        if self.error.is_none() {
            self.error = Some(error);
        }
        event_loop.exit();
    }

    pub(crate) fn metrics(&self) -> UiMetrics {
        UiMetrics::new(&self.text, self.config.ui.font.size, self.surface.scale)
    }

    pub(crate) fn frame_size(&self) -> (f64, f64) {
        (self.surface.canvas.width as f64, self.surface.canvas.height as f64)
    }

    pub(crate) fn request_redraw(&self) {
        if let Some(window) = &self.surface.window {
            window.request_redraw();
        }
    }

    /// True while one of the window's modals stands over the panes. They
    /// own the keyboard and the wheel, and they are drawn on the canvas,
    /// which the native webview floats above.
    pub(crate) fn modal_up(&self) -> bool {
        self.dialog.is_some()
            || self.sheets.notice.is_some()
            || self.sheets.message_box.is_some()
    }

    /// Where every pane and open view is drawn on the window as it now is.
    pub(crate) fn frame(&self) -> Frame {
        let (width, height) = self.frame_size();
        let open: Vec<Dynamic> = self.open_dynamic().into_iter().collect();
        let resolved = self.layout.resolve(&open);
        let mut frame = self.layout.frame(&resolved, width, height, self.surface.scale);
        if self.list.messages.sync.failure_banner().is_some() {
            frame.reserve_banner(self.metrics().row_height);
        }
        frame
    }

    /// Where something is drawn; nothing on screen has no room, which is
    /// what a pane the arrangement leaves out comes back as.
    pub(crate) fn content_rect(&self, content: Content) -> draw::Rect {
        self.frame().rect_of(content).unwrap_or(NO_ROOM)
    }

    pub(crate) fn pane_rect(&self, pane: Pane) -> draw::Rect {
        self.content_rect(Content::Pane(pane))
    }

    /// Where the view open over a pane is drawn, and no room when none is.
    pub(crate) fn dynamic_rect(&self) -> draw::Rect {
        match self.open_dynamic() {
            Some(dynamic) => self.content_rect(Content::Dynamic(dynamic)),
            None => NO_ROOM,
        }
    }

    pub(crate) fn content_at(&self, x: f64, y: f64) -> Option<Content> {
        self.frame().content_at(x, y)
    }

    /// Whether the pointer is over the view open over a pane.
    pub(crate) fn over_dynamic(&self, x: f64, y: f64) -> bool {
        matches!(self.content_at(x, y), Some(Content::Dynamic(_)))
    }

    /// True while the pointer rests on one of the message list's column
    /// boundaries.
    pub(crate) fn over_message_column(&self) -> bool {
        let (x, y) = self.input.pointer.at;
        let rect = self.pane_rect(Pane::MessageList);
        let metrics = self.metrics();
        self.list.messages.column_at(x, y, rect, &metrics, &self.text).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_burst_of_requests_owes_one_frame_per_window() {
        let mut owed = OwedFrames::default();
        let composer = WindowId::from(1);
        let rules = WindowId::from(2);

        // A held key: many presses, each asking its window to repaint.
        for _ in 0..30 {
            owed.mark_main();
            owed.mark_aux(composer);
        }
        owed.mark_aux(rules);

        let (main, aux) = owed.take();
        assert!(main);
        assert_eq!(aux, [composer, rules]);
    }

    #[test]
    fn paid_frames_are_not_owed_again() {
        let mut owed = OwedFrames::default();
        owed.mark_main();
        owed.mark_aux(WindowId::from(1));
        owed.take();

        assert_eq!(owed.take(), (false, Vec::new()));
    }
}
