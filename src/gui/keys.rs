//! Component-scoped keyboard input.
//!
//! A `KeyPress` is one decoded press. Bindings attach to the component
//! that owns them: the innermost component sees the press first and
//! returns `Handled` for keys it consumes; `Pass` lets the enclosing
//! component (ultimately the app) try next. App-wide chords (Cmd-,) and
//! sequences (`c r`, `n n`) therefore live at the app level, while `j`/`k` live
//! on the message list.

use crate::settings::config::AltGr;
use crate::gui::platform;
use crate::gui::reply::ReplyKind;
use winit::event::{KeyEvent, Modifiers};
use winit::keyboard::NamedKey;

use crate::settings::keybindings::{Bindings, Chord, ChordKey, Command, Named, Scope, COMMANDS};
use crate::labels::gui as lb;
use crate::labels::keys as lk;

pub use crate::shared::keys::{KeyFlow, KeyPress};

/// One press as this platform reads it: Option composition undone where
/// the keyboard settings say Option is Alt, and what the layout types in
/// its place where the event lost it. `typed` holds that text for the
/// press to borrow.
///
/// The first press, when there is one, goes ahead of the second: a dead
/// key waiting for this press types its accent, and the press (Enter, an
/// arrow) then acts as itself.
pub fn decode<'a>(
    event: &'a KeyEvent,
    modifiers: &Modifiers,
    altgr: AltGr,
    typed: &'a mut Option<platform::keys::Typed>,
) -> (Option<KeyPress<'a>>, KeyPress<'a>) {
    let alt = platform::keys::alt_is_meta(event, modifiers, altgr);
    *typed = platform::keys::layout_text(event, modifiers, alt);
    let typed: &'a Option<platform::keys::Typed> = typed;
    let as_reported = || {
        let key_unmodified = platform::keys::key_without_option(event, modifiers, alt);
        KeyPress::decoded(event, modifiers, alt, key_unmodified)
    };
    match typed {
        Some(typed) if typed.leading => (Some(KeyPress::typed(&typed.key, &typed.text, modifiers)), as_reported()),
        Some(typed) => (None, KeyPress::typed(&typed.key, &typed.text, modifiers)),
        None => (None, as_reported()),
    }
}

/// Semantic actions list-like components understand; keymaps translate
/// presses into these.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListAction {
    NextRow,
    PrevRow,
    PageForward,
    PageBack,
    FirstRow,
    LastRow,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderAction {
    Navigate(ListAction),
    Move(ListAction),
    Fold,
    Unfold,
}

/// The second key in an `F` (folder) sequence: what happens to the folder
/// the pane has selected, or to the pane's view of the hidden ones.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FolderCommand {
    /// Asks for a name and creates that folder on the server.
    New,
    /// Asks for a new name for the selected folder.
    Rename,
    /// Asks first, then removes the selected folder and its mail from the
    /// server.
    Delete,
    /// Takes the selected folder out of the pane, or puts a hidden one
    /// back. It keeps synchronizing either way, so its mail still answers
    /// a search and still counts in the account-wide views.
    Hide,
    /// Takes the selected folder out of synchronization, so its mail never
    /// reaches the store, or puts it back. It leaves the pane as well.
    Ignore,
    /// Draws the hidden folders in the pane, or stops drawing them. While
    /// they are drawn, `F h` on one puts it back for good.
    ShowHidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkTarget {
    /// The selected message, or every Space-marked message when any are
    /// marked.
    Selected,
    /// Every message the list is showing, whatever is marked.
    View,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkAction {
    Read,
    Unread,
    Flagged,
    /// One of the numbered flags, from a digit pressed straight after
    /// `m f`. 0 clears the flag along with its number.
    FlagColor(u8),
    /// Opens the folder picker to move the message to a server folder.
    Move,
    /// Moves the message to its account's trash folder.
    Delete,
    /// Moves the message to its account's archive folder.
    Archive,
    /// Opens the tag picker: an existing tag by fuzzy name, or the typed
    /// text as a new manual tag.
    Tag,
    /// Asks for a folder for the messages, then one for the files they
    /// carry, and writes each message as it arrived beside its attachments.
    Save,
    /// Removes every manual tag; the tags rules derive are left alone.
    EditTags,
    /// Opens a line for the message's note, drawn dimmed after its
    /// subject. An empty line takes the note off.
    Note,
    /// Shows the open message's raw source in the body pane, in place of
    /// the message the pane renders. Pressed again, it puts the message
    /// back.
    Inspect,
    /// Lists the addresses the open message points at in the body pane, in
    /// place of the message. Pressed again, it puts the message back.
    Links,
    /// Switches the open message between its text and HTML parts, when
    /// it carries both. A message with one part is left as it is.
    Format,
}

/// The second key in an `o` (option) sequence — a view setting, not a
/// change to any message.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OptionAction {
    /// Groups the message list into conversations.
    Threading,
    /// Starts a developer sequence; a third key picks the window.
    Developer,
}

/// The third key in an `o d` (developer) sequence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeveloperAction {
    /// The messages the app writes while it runs, read-only.
    Debug,
    /// What the store holds and works out about the open message, in the
    /// message pane. Pressed again, it puts the message back.
    Message,
    /// The statements that ran slowly, read-only.
    SlowQueries,
    /// Builds the full-text index again from the stored text.
    RebuildSearchIndex,
}

/// The second key in a `z` (fold) sequence, as vim names its folds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldAction {
    /// Opens the selected fold when it is closed, and otherwise closes
    /// what `Close` would.
    Toggle,
    /// Closes the fold the selected message heads, or the one it sits in.
    Close,
    /// Opens the closed fold the selected message heads.
    Open,
    /// Opens one more level of folds in every thread.
    Reduce,
    /// Closes one more level of folds in every thread, deepest first.
    More,
}

/// The second key in a `?` (help) sequence — the window it opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HelpAction {
    /// The help browser: topics on the left, the topic rendered on the right.
    Browser,
    /// The key list, as one page of aligned text.
    Shortcuts,
    /// A composer addressed to the maintainers, its body carrying what
    /// the copy knows about itself.
    BugReport,
    /// What this copy is: version, license, and what it is built on.
    About,
}

/// The second key in a `c` (configuration) sequence — the file it opens
/// for editing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigAction {
    /// The address lists the rules name: a menu of them, then the file.
    AddressLists,
    /// The rules file: what tags, dots and counts messages get.
    Rules,
    /// The display rules file: how From and subject are restyled.
    DisplayRules,
    /// `config.toml`: the settings the app reads at startup.
    Settings,
    /// The Connection Wizard, which writes an account into that file.
    Account,
    /// The MCP server's passphrases.
    Passphrases,
}

/// The second key in an `n` (new) sequence — what gets created.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NewAction {
    /// A composer window, empty apart from the sending address.
    Message,
    /// A composer answering the selected message: to its sender, to
    /// everyone it reached, or to nobody yet (a forward).
    Reply(ReplyKind),
    /// A composer holding the open message again, for a draft that was
    /// saved and not sent.
    Edit,
    /// The same composer over a draft kept as a template: saving writes a
    /// new draft and sending leaves the template where it is.
    Template,
}

/// What an `s` sequence does with the query it builds. `s` runs it on
/// its own; `S` adds it to the search the list is already showing, the
/// way `m` and `M` divide the message actions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchMode {
    /// The query is the term alone.
    Replace,
    /// The term joins what the list is already showing, so the rows can
    /// only get fewer.
    Narrow,
}

/// The second key in an `s` (search) sequence: which part of the
/// message under the cursor the query is built from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SearchAction {
    /// Messages whose subject holds this one's.
    Subject,
    /// Messages from this sender.
    From,
    /// Messages dated the same calendar day.
    Date,
    /// The conversation this message belongs to.
    Thread,
    /// Messages the sender's address is on either side of: what they
    /// sent, and what was sent to them.
    Contact,
}

/// The main window's keys: the `[keys]` bindings, and the hint bar each
/// prefix shows, spelled from them once, not on every frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keymap {
    bindings: Bindings,
    hints: Hints,
}

/// The line the bar along the foot of the message list shows while a
/// prefix waits for its second key. The two that show a setting's state
/// are kept for either state, indexed by it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
struct Hints {
    mark: String,
    mark_view: String,
    options: [String; 2],
    developer: String,
    fold: String,
    help: String,
    config: String,
    folder: [String; 2],
    new: String,
    search: String,
    search_narrow: String,
}

/// Which prefix the hint bar is standing in for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HintFor {
    Mark(MarkTarget),
    /// Threading on or off.
    Options(bool),
    Developer,
    Fold,
    Help,
    Config,
    /// Hidden folders drawn or not.
    Folder(bool),
    New,
    Search(SearchMode),
}

impl Default for Keymap {
    /// The keys `config.toml` ships with.
    fn default() -> Self {
        Keymap::new(Bindings::shipped().clone())
    }
}

impl Keymap {
    pub fn new(bindings: Bindings) -> Self {
        let mut keymap = Keymap { bindings, hints: Hints::default() };
        keymap.hints = keymap.spell_hints();
        keymap
    }

    /// The keymap `[keys]` in the configuration writes. What it cannot
    /// use was reported when the file was read.
    pub fn from_config(config: &crate::settings::config::Config) -> Self {
        Keymap::new(Bindings::from_table(&config.keys).0)
    }

    pub fn bindings(&self) -> &Bindings {
        &self.bindings
    }

    /// Every sequence that reaches `command`, as the key list writes them:
    /// `["m r"]`, `["Ctrl-F", "PgDn"]`.
    pub fn sequences(&self, command: Command) -> Vec<String> {
        self.bindings.sequences(command, |chord, _| chord.text(platform::ACCEL))
    }

    /// The first sequence that reaches `command`, in a menu's symbols.
    pub fn menu_hint(&self, command: Command) -> Option<String> {
        self.bindings.sequences(command, |chord, alone| chord.glyphs(alone)).into_iter().next()
    }

    pub fn hint(&self, prefix: HintFor) -> &str {
        let hints = &self.hints;
        match prefix {
            HintFor::Mark(MarkTarget::Selected) => &hints.mark,
            HintFor::Mark(MarkTarget::View) => &hints.mark_view,
            HintFor::Options(on) => &hints.options[usize::from(on)],
            HintFor::Developer => &hints.developer,
            HintFor::Fold => &hints.fold,
            HintFor::Help => &hints.help,
            HintFor::Config => &hints.config,
            HintFor::Folder(on) => &hints.folder[usize::from(on)],
            HintFor::New => &hints.new,
            HintFor::Search(SearchMode::Replace) => &hints.search,
            HintFor::Search(SearchMode::Narrow) => &hints.search_narrow,
        }
    }

    fn spell_hints(&self) -> Hints {
        let line = |title: &str, scope: Scope, state: Option<(Command, bool)>| {
            let offered: Vec<String> = COMMANDS
                .iter()
                .filter(|entry| entry.scope == scope)
                .filter_map(|entry| {
                    let chord = self.bindings.first(entry.command)?;
                    let name = crate::labels::keys::hint(entry.command)?;
                    let name = match state {
                        Some((command, on)) if command == entry.command => {
                            lk::hint_state(name, if on { lb::ON } else { lb::OFF })
                        }
                        _ => name.to_string(),
                    };
                    Some(lk::hint_entry(&chord.text(platform::ACCEL), &name))
                })
                .collect();
            lk::hint_line(title, &offered)
        };
        let both = |title: &str, scope: Scope, command: Command| {
            [false, true].map(|on| line(title, scope, Some((command, on))))
        };
        Hints {
            mark: line(lk::TITLE_MARK, Scope::Mark, None),
            mark_view: line(lk::TITLE_MARK_VIEW, Scope::Mark, None),
            options: both(lk::TITLE_OPTIONS, Scope::Options, Command::OptionThreading),
            developer: line(lk::TITLE_DEVELOPER, Scope::Developer, None),
            fold: line(lk::TITLE_FOLD, Scope::Fold, None),
            help: line(lk::TITLE_HELP, Scope::Help, None),
            config: line(lk::TITLE_CONFIGURE, Scope::Config, None),
            folder: both(lk::TITLE_FOLDER, Scope::Folder, Command::FolderShowHidden),
            new: line(lk::TITLE_NEW, Scope::New, None),
            search: line(lk::TITLE_SEARCH, Scope::Search, None),
            search_narrow: line(lk::TITLE_SEARCH_NARROW, Scope::Search, None),
        }
    }

    /// The first command in `scope` whose key this is, of those `pick`
    /// answers for, and what `pick` makes of it.
    fn find<T>(&self, press: &KeyPress, scope: Scope, pick: impl Fn(Command) -> Option<T>) -> Option<T> {
        self.bindings
            .in_scope(scope)
            .filter(|(_, chord)| answers(chord, press))
            .find_map(|(command, _)| pick(command))
    }

    fn is(&self, press: &KeyPress, command: Command) -> bool {
        self.find(press, command.scope(), |candidate| (candidate == command).then_some(())).is_some()
    }

    pub fn list_action(&self, press: &KeyPress) -> Option<ListAction> {
        // The page keys say what they do, so no configuration reassigns them.
        if press.plain() {
            match press.named() {
                Some(NamedKey::PageDown) => return Some(ListAction::PageForward),
                Some(NamedKey::PageUp) => return Some(ListAction::PageBack),
                _ => {}
            }
        }
        self.find(press, Scope::Top, |command| match command {
            Command::NextMessage => Some(ListAction::NextRow),
            Command::PreviousMessage => Some(ListAction::PrevRow),
            Command::PageForward => Some(ListAction::PageForward),
            Command::PageBack => Some(ListAction::PageBack),
            Command::FirstMessage => Some(ListAction::FirstRow),
            Command::LastMessage => Some(ListAction::LastRow),
            _ => None,
        })
    }

    pub fn folder_action(&self, press: &KeyPress) -> Option<FolderAction> {
        self.find(press, Scope::Top, |command| match command {
            Command::NextFolder => Some(FolderAction::Navigate(ListAction::NextRow)),
            Command::PreviousFolder => Some(FolderAction::Navigate(ListAction::PrevRow)),
            Command::MoveFolderDown => Some(FolderAction::Move(ListAction::NextRow)),
            Command::MoveFolderUp => Some(FolderAction::Move(ListAction::PrevRow)),
            Command::FoldFolder => Some(FolderAction::Fold),
            Command::UnfoldFolder => Some(FolderAction::Unfold),
            _ => None,
        })
    }

    /// Scrolls the message body without moving the selection.
    pub fn body_scroll(&self, press: &KeyPress) -> Option<ListAction> {
        self.find(press, Scope::Top, |command| match command {
            Command::ScrollDown => Some(ListAction::NextRow),
            Command::ScrollUp => Some(ListAction::PrevRow),
            _ => None,
        })
    }

    /// Opens the search line.
    pub fn opens_query(&self, press: &KeyPress) -> bool {
        self.is(press, Command::Search)
    }

    /// Opens the folder picker.
    pub fn opens_folder_picker(&self, press: &KeyPress) -> bool {
        self.is(press, Command::GoTo)
    }

    /// Starts a help sequence.
    pub fn opens_help(&self, press: &KeyPress) -> bool {
        self.is(press, Command::HelpPrefix)
    }

    /// The second key in a help sequence.
    pub fn help_action(&self, press: &KeyPress) -> Option<HelpAction> {
        self.find(press, Scope::Help, |command| match command {
            Command::HelpBrowser => Some(HelpAction::Browser),
            Command::HelpShortcuts => Some(HelpAction::Shortcuts),
            Command::HelpBugReport => Some(HelpAction::BugReport),
            Command::HelpAbout => Some(HelpAction::About),
            _ => None,
        })
    }

    /// Takes back the last message action; so does the undo accelerator
    /// a text field answers, for a hand that reaches for it out of habit.
    pub fn undoes(&self, press: &KeyPress) -> bool {
        self.is(press, Command::Undo) || press.accel('z')
    }

    /// Puts back what the last undo took back; so does the redo
    /// accelerator a text field answers.
    pub fn redoes(&self, press: &KeyPress) -> bool {
        self.is(press, Command::Redo) || press.accel('Z')
    }

    /// Sets the message being written in the pane aside, or brings the one
    /// set aside back.
    pub fn stashes(&self, press: &KeyPress) -> bool {
        self.is(press, Command::StashDraft)
    }

    /// Starts an action for the selected message (or for the Space-marked
    /// ones), or for every message in the current list view.
    pub fn mark_target(&self, press: &KeyPress) -> Option<MarkTarget> {
        self.find(press, Scope::Top, |command| match command {
            Command::MarkPrefix => Some(MarkTarget::Selected),
            Command::MarkViewPrefix => Some(MarkTarget::View),
            _ => None,
        })
    }

    /// The second key in a mark sequence.
    pub fn mark_action(&self, press: &KeyPress) -> Option<MarkAction> {
        self.find(press, Scope::Mark, |command| match command {
            Command::MarkRead => Some(MarkAction::Read),
            Command::MarkUnread => Some(MarkAction::Unread),
            Command::MarkFlag => Some(MarkAction::Flagged),
            Command::MarkTag => Some(MarkAction::Tag),
            Command::MarkEditTags => Some(MarkAction::EditTags),
            Command::MarkNote => Some(MarkAction::Note),
            Command::MarkMove => Some(MarkAction::Move),
            Command::MarkArchive => Some(MarkAction::Archive),
            Command::MarkDelete => Some(MarkAction::Delete),
            Command::MarkSave => Some(MarkAction::Save),
            Command::MarkInspect => Some(MarkAction::Inspect),
            Command::MarkLinks => Some(MarkAction::Links),
            Command::MarkFormat => Some(MarkAction::Format),
            _ => None,
        })
    }

    /// The digit that may follow the flag key of a mark sequence. The
    /// message is flagged by the time this is asked: a digit here recolors
    /// it, and anything else is left for the ordinary handlers.
    pub fn flag_color(&self, press: &KeyPress) -> Option<u8> {
        Self::digit(press, '0').filter(|color| *color <= crate::content::email::FLAG_COLORS)
    }

    /// The row a digit names in the Links pane: 1 for the first of them,
    /// through 9. A 0 names none, so the press falls through to whatever
    /// else answers it.
    /// Read by the Links pane for its rows and by the actions prefix for
    /// its buttons: both number what they offer from one.
    pub fn link_number(&self, press: &KeyPress) -> Option<u8> {
        Self::digit(press, '1')
    }

    /// The digit typed, from `first` through 9. A layout that puts the
    /// digits under Shift (French) types them the same as one that
    /// does not.
    fn digit(press: &KeyPress, first: char) -> Option<u8> {
        (first..='9').find(|digit| press.types(*digit)).map(|digit| digit as u8 - b'0')
    }

    /// Opens the actions prefix, where a digit presses one of the buttons
    /// an action program put on the open message.
    pub fn opens_actions(&self, press: &KeyPress) -> bool {
        self.is(press, Command::ActionsPrefix)
    }

    /// Starts a view option sequence.
    pub fn opens_options(&self, press: &KeyPress) -> bool {
        self.is(press, Command::OptionsPrefix)
    }

    /// The second key in an option sequence.
    pub fn option_action(&self, press: &KeyPress) -> Option<OptionAction> {
        self.find(press, Scope::Options, |command| match command {
            Command::OptionThreading => Some(OptionAction::Threading),
            Command::OptionDeveloper => Some(OptionAction::Developer),
            _ => None,
        })
    }

    /// The third key in a developer sequence.
    pub fn developer_action(&self, press: &KeyPress) -> Option<DeveloperAction> {
        self.find(press, Scope::Developer, |command| {
            match command {
                Command::DeveloperDebug => Some(DeveloperAction::Debug),
                Command::DeveloperMessage => Some(DeveloperAction::Message),
                Command::DeveloperSlowQueries => Some(DeveloperAction::SlowQueries),
                Command::DeveloperRebuildSearchIndex => Some(DeveloperAction::RebuildSearchIndex),
                _ => None,
            }
        })
    }

    /// Starts a fold sequence.
    pub fn opens_fold(&self, press: &KeyPress) -> bool {
        self.is(press, Command::FoldPrefix)
    }

    /// The second key in a fold sequence.
    pub fn fold_action(&self, press: &KeyPress) -> Option<FoldAction> {
        self.find(press, Scope::Fold, |command| match command {
            Command::FoldToggle => Some(FoldAction::Toggle),
            Command::FoldClose => Some(FoldAction::Close),
            Command::FoldOpen => Some(FoldAction::Open),
            Command::FoldReduce => Some(FoldAction::Reduce),
            Command::FoldMore => Some(FoldAction::More),
            _ => None,
        })
    }

    /// Starts a configuration sequence.
    pub fn opens_config(&self, press: &KeyPress) -> bool {
        self.is(press, Command::ConfigPrefix)
    }

    /// The second key in a configuration sequence.
    pub fn config_action(&self, press: &KeyPress) -> Option<ConfigAction> {
        self.find(press, Scope::Config, |command| match command {
            Command::ConfigAccount => Some(ConfigAction::Account),
            Command::ConfigRules => Some(ConfigAction::Rules),
            Command::ConfigAddressLists => Some(ConfigAction::AddressLists),
            Command::ConfigDisplayRules => Some(ConfigAction::DisplayRules),
            Command::ConfigSettings => Some(ConfigAction::Settings),
            Command::ConfigPassphrases => Some(ConfigAction::Passphrases),
            _ => None,
        })
    }

    /// Starts a folder sequence, acting on the folder the pane has
    /// selected.
    pub fn opens_folder(&self, press: &KeyPress) -> bool {
        self.is(press, Command::FolderPrefix)
    }

    /// The second key in a folder sequence.
    pub fn folder_command(&self, press: &KeyPress) -> Option<FolderCommand> {
        self.find(press, Scope::Folder, |command| match command {
            Command::FolderDelete => Some(FolderCommand::Delete),
            Command::FolderNew => Some(FolderCommand::New),
            Command::FolderRename => Some(FolderCommand::Rename),
            Command::FolderHide => Some(FolderCommand::Hide),
            Command::FolderIgnore => Some(FolderCommand::Ignore),
            Command::FolderShowHidden => Some(FolderCommand::ShowHidden),
            _ => None,
        })
    }

    /// Starts a new-thing sequence.
    pub fn opens_new(&self, press: &KeyPress) -> bool {
        self.is(press, Command::NewPrefix)
    }

    /// The second key in a new sequence.
    pub fn new_action(&self, press: &KeyPress) -> Option<NewAction> {
        self.find(press, Scope::New, |command| match command {
            Command::NewReplyAll => Some(NewAction::Reply(ReplyKind::ReplyAll)),
            Command::NewTemplate => Some(NewAction::Template),
            Command::NewMessage => Some(NewAction::Message),
            Command::NewReply => Some(NewAction::Reply(ReplyKind::Reply)),
            Command::NewForward => Some(NewAction::Reply(ReplyKind::Forward)),
            Command::NewEdit => Some(NewAction::Edit),
            _ => None,
        })
    }

    /// Starts a search sequence over the message under the cursor, or one
    /// that narrows the search already showing.
    pub fn opens_search(&self, press: &KeyPress) -> Option<SearchMode> {
        self.find(press, Scope::Top, |command| match command {
            Command::SearchPrefix => Some(SearchMode::Replace),
            Command::SearchNarrowPrefix => Some(SearchMode::Narrow),
            _ => None,
        })
    }

    /// The second key in a search sequence.
    pub fn search_action(&self, press: &KeyPress) -> Option<SearchAction> {
        self.find(press, Scope::Search, |command| match command {
            Command::SearchSubject => Some(SearchAction::Subject),
            Command::SearchFrom => Some(SearchAction::From),
            Command::SearchDate => Some(SearchAction::Date),
            Command::SearchThread => Some(SearchAction::Thread),
            Command::SearchContact => Some(SearchAction::Contact),
            _ => None,
        })
    }

    /// Toggles the selected message's mark; marked messages narrow the
    /// view-wide actions from the whole view to them.
    pub fn toggles_mark(&self, press: &KeyPress) -> bool {
        self.is(press, Command::ToggleMark)
    }

    /// Toggles the marks of the selected message's conversation.
    pub fn toggles_thread_mark(&self, press: &KeyPress) -> bool {
        self.is(press, Command::ToggleThreadMark)
    }
}

/// Whether `press` is `chord`. A letter's case is Shift; any other
/// character is matched as the layout types it, whatever Shift took.
/// An arrow is the letter of vi's motion it points: Down is `j`, so
/// Shift-Down is `J` and Ctrl-Down is Ctrl-J.
pub fn answers(chord: &Chord, press: &KeyPress) -> bool {
    if !chord.takes_modifiers(press.ctrl, press.alt, press.cmd) {
        return false;
    }
    let key = match chord.key {
        ChordKey::Char(character) => {
            press.key_is(character) || press.named().is_some_and(|named| arrow_letter(named) == Some(character))
        }
        ChordKey::Named(Named::Space) => press.key_is(' '),
        ChordKey::Named(named) => press.named() == Some(named_key(named)),
    };
    key && (!chord.shift_counts() || press.shift == chord.shift)
}

fn arrow_letter(named: NamedKey) -> Option<char> {
    match named {
        NamedKey::ArrowLeft => Some('h'),
        NamedKey::ArrowDown => Some('j'),
        NamedKey::ArrowUp => Some('k'),
        NamedKey::ArrowRight => Some('l'),
        _ => None,
    }
}

fn named_key(named: Named) -> NamedKey {
    match named {
        Named::Space => NamedKey::Space,
        Named::Escape => NamedKey::Escape,
        Named::Enter => NamedKey::Enter,
        Named::Tab => NamedKey::Tab,
        Named::Backspace => NamedKey::Backspace,
        Named::Delete => NamedKey::Delete,
        Named::Home => NamedKey::Home,
        Named::End => NamedKey::End,
        Named::PageUp => NamedKey::PageUp,
        Named::PageDown => NamedKey::PageDown,
        Named::Up => NamedKey::ArrowUp,
        Named::Down => NamedKey::ArrowDown,
        Named::Left => NamedKey::ArrowLeft,
        Named::Right => NamedKey::ArrowRight,
    }
}

#[cfg(test)]
mod tests {
    use winit::keyboard::Key;
    use super::*;

    fn press(key: &Key, shift: bool) -> KeyPress<'_> {
        KeyPress {
            key,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift,
            ctrl: false,
            alt: false,
        }
    }

    fn chord(key: &Key, cmd: bool, shift: bool, ctrl: bool) -> KeyPress<'_> {
        KeyPress {
            key,
            key_unmodified: None,
            text: None,
            cmd,
            shift,
            ctrl,
            alt: false,
        }
    }

    #[test]
    fn the_actions_prefix_is_a_bare_a() {
        let keymap = Keymap::default();
        let a = Key::Character("a".into());
        assert!(keymap.opens_actions(&press(&a, false)));
        assert!(!keymap.opens_actions(&press(&a, true)), "Shift-A is not the prefix");
        assert!(!keymap.opens_actions(&chord(&a, true, false, false)), "Cmd-A selects all");
        assert!(!keymap.opens_actions(&chord(&a, false, false, true)), "Ctrl-A is not it");
        let b = Key::Character("b".into());
        assert!(!keymap.opens_actions(&press(&b, false)));
    }

    #[test]
    fn the_button_digits_are_the_link_digits() {
        let keymap = Keymap::default();
        for (character, expected) in [("1", 1u8), ("9", 9)] {
            let key = Key::Character(character.into());
            assert_eq!(keymap.link_number(&press(&key, false)), Some(expected));
        }
        // Zero numbers nothing, so it stays free for the flag colors.
        let zero = Key::Character("0".into());
        assert_eq!(keymap.link_number(&press(&zero, false)), None);
    }

    #[test]
    fn alt_chords_match_the_unmodified_key() {
        // macOS Option-b arrives as the composed "∫" with the plain key
        // supplied separately.
        let composed = Key::Character("∫".into());
        let press = KeyPress {
            key: &composed,
            key_unmodified: Some(Key::Character("b".into())),
            text: Some("∫"),
            cmd: false,
            shift: false,
            ctrl: false,
            alt: true,
        };
        assert!(press.key_is('b'));
        assert!(!press.key_is('f'));
    }

    #[test]
    fn the_page_keys_page_the_list() {
        let keymap = Keymap::default();
        let down = Key::Named(NamedKey::PageDown);
        let up = Key::Named(NamedKey::PageUp);
        assert_eq!(keymap.list_action(&press(&down, false)), Some(ListAction::PageForward));
        assert_eq!(keymap.list_action(&press(&up, false)), Some(ListAction::PageBack));
        // Held with a modifier the press belongs to whatever binds it.
        assert_eq!(keymap.list_action(&chord(&down, true, false, false)), None);
    }

    #[test]
    fn mark_prefix_selects_message_or_view() {
        let keymap = Keymap::default();
        let key = Key::Character("m".into());
        assert_eq!(
            keymap.mark_target(&press(&key, false)),
            Some(MarkTarget::Selected)
        );
        assert_eq!(
            keymap.mark_target(&press(&key, true)),
            Some(MarkTarget::View)
        );
    }

    #[test]
    fn redo_answers_shift_u_and_the_shifted_accelerator() {
        let keymap = Keymap::default();
        let u = Key::Character("u".into());
        let z = Key::Character("z".into());
        assert!(keymap.redoes(&press(&u, true)));
        assert!(keymap.redoes(&chord(&z, false, true, true)));
        assert!(!keymap.redoes(&press(&u, false)));
        assert!(!keymap.redoes(&chord(&z, false, false, true)));
        assert!(!keymap.undoes(&press(&u, true)));
    }

    #[test]
    fn undo_answers_the_bare_key_and_the_accelerator() {
        let keymap = Keymap::default();
        let u = Key::Character("u".into());
        let z = Key::Character("z".into());
        assert!(keymap.undoes(&press(&u, false)));
        assert!(keymap.undoes(&chord(&z, false, false, true)));
        assert!(keymap.undoes(&chord(&z, true, false, false)));
        // Shift is the redo half of the chord elsewhere, and Shift-U is
        // not this key either.
        assert!(!keymap.undoes(&press(&u, true)));
        assert!(!keymap.undoes(&chord(&z, false, true, true)));
        // The bare key only: the accelerator on it belongs to text fields.
        assert!(!keymap.undoes(&chord(&u, true, false, false)));
        // A different letter reaches a different command.
        let other = Key::Character("r".into());
        assert!(!keymap.undoes(&press(&other, false)));
    }

    #[test]
    fn mark_suffixes_map_to_flag_changes() {
        let keymap = Keymap::default();
        let action = |key: &str| {
            let key = Key::Character(key.into());
            keymap.mark_action(&press(&key, false))
        };
        assert_eq!(action("r"), Some(MarkAction::Read));
        assert_eq!(action("u"), Some(MarkAction::Unread));
        assert_eq!(action("f"), Some(MarkAction::Flagged));
        // The digit is not a mark action of its own: it is only read in the
        // one keypress after `m f`.
        assert_eq!(action("4"), None);
        assert_eq!(action("v"), Some(MarkAction::Move));
        assert_eq!(action("a"), Some(MarkAction::Archive));
        assert_eq!(action("t"), Some(MarkAction::Tag));
        assert_eq!(action("i"), Some(MarkAction::Inspect));
        assert_eq!(action("l"), Some(MarkAction::Links));
        assert_eq!(action("h"), Some(MarkAction::Format));
        assert_eq!(action("d"), None);
        assert_eq!(action("x"), None);
    }

    /// Space is the list's own mark key; after the `m` prefix it names no
    /// action, so the prefix simply ends.
    #[test]
    fn space_after_the_mark_prefix_is_no_action() {
        let keymap = Keymap::default();
        let space = Key::Named(NamedKey::Space);
        assert_eq!(keymap.mark_action(&press(&space, false)), None);
        let typed = Key::Character(" ".into());
        assert_eq!(keymap.mark_action(&press(&typed, false)), None);
    }

    /// A modifier held on its way to the second key of a sequence is a
    /// press of its own; the sequence waits through it.
    #[test]
    fn a_modifier_alone_is_not_a_key() {
        let shift = Key::Named(NamedKey::Shift);
        assert!(press(&shift, true).is_modifier());
        let cmd = Key::Named(NamedKey::Super);
        assert!(chord(&cmd, true, false, false).is_modifier());
        let m = Key::Character("m".into());
        assert!(!press(&m, false).is_modifier());
        let space = Key::Named(NamedKey::Space);
        assert!(!press(&space, false).is_modifier());
    }

    #[test]
    fn n_after_the_mark_prefix_edits_the_note() {
        let keymap = Keymap::default();
        let n = Key::Character("n".into());
        assert_eq!(keymap.mark_action(&press(&n, false)), Some(MarkAction::Note));
        // Shift is its own key here: `m N` is not the note.
        let shifted = Key::Character("N".into());
        assert_eq!(keymap.mark_action(&press(&shifted, true)), None);
    }

    #[test]
    fn shifted_t_edits_tags_and_shifted_d_deletes() {
        let keymap = Keymap::default();
        let shifted = |key: &str| {
            let key = Key::Character(key.into());
            keymap.mark_action(&press(&key, true))
        };
        assert_eq!(shifted("t"), Some(MarkAction::EditTags));
        assert_eq!(shifted("T"), Some(MarkAction::EditTags));
        assert_eq!(shifted("d"), Some(MarkAction::Delete));
        assert_eq!(shifted("D"), Some(MarkAction::Delete));
        for key in ["r", "u", "f", "v", "a", "l"] {
            assert_eq!(shifted(key), None, "{key} takes no shifted form");
        }
    }

    #[test]
    fn the_digits_name_the_first_nine_link_rows() {
        let keymap = Keymap::default();
        let number = |key: &str| {
            let key = Key::Character(key.into());
            keymap.link_number(&press(&key, false))
        };
        assert_eq!(number("1"), Some(1));
        assert_eq!(number("9"), Some(9));
        // A zero names no row, and neither does a letter.
        assert_eq!(number("0"), None);
        assert_eq!(number("x"), None);
        let key = Key::Character("1".into());
        assert_eq!(keymap.link_number(&chord(&key, true, false, false)), None);
    }

    #[test]
    fn o_opens_the_view_options_and_t_picks_threading() {
        let keymap = Keymap::default();
        let o = Key::Character("o".into());
        assert!(keymap.opens_options(&press(&o, false)));
        assert!(!keymap.opens_options(&press(&o, true)));
        assert!(!keymap.opens_options(&chord(&o, true, false, false)));

        let t = Key::Character("t".into());
        assert_eq!(
            keymap.option_action(&press(&t, false)),
            Some(OptionAction::Threading)
        );
        let x = Key::Character("x".into());
        assert_eq!(keymap.option_action(&press(&x, false)), None);
    }

    /// The panes are arranged in `config.toml`, so no digit means anything
    /// after `o`.
    #[test]
    fn a_digit_after_o_is_not_a_view_option() {
        let keymap = Keymap::default();
        for digit in ["2", "3", "4"] {
            let key = Key::Character(digit.into());
            assert_eq!(keymap.option_action(&press(&key, false)), None, "o {digit}");
        }
    }

    #[test]
    fn o_d_d_reaches_the_debug_window() {
        let keymap = Keymap::default();
        let d = Key::Character("d".into());
        assert_eq!(
            keymap.option_action(&press(&d, false)),
            Some(OptionAction::Developer)
        );
        assert_eq!(keymap.option_action(&press(&d, true)), None);
        assert_eq!(
            keymap.developer_action(&press(&d, false)),
            Some(DeveloperAction::Debug)
        );
        assert_eq!(keymap.developer_action(&press(&d, true)), None);
        let m = Key::Character("m".into());
        assert_eq!(keymap.developer_action(&press(&m, false)), Some(DeveloperAction::Message));
        let s = Key::Character("s".into());
        assert_eq!(keymap.developer_action(&press(&s, true)), Some(DeveloperAction::SlowQueries));
        assert_eq!(keymap.developer_action(&press(&s, false)), None);
        let r = Key::Character("r".into());
        assert_eq!(
            keymap.developer_action(&press(&r, true)),
            Some(DeveloperAction::RebuildSearchIndex)
        );
        assert_eq!(keymap.developer_action(&press(&r, false)), None);
        let x =Key::Character("x".into());
        assert_eq!(keymap.developer_action(&press(&x, false)), None);
    }

    #[test]
    fn z_folds_threads_the_way_vim_folds_lines() {
        let keymap = Keymap::default();
        let z = Key::Character("z".into());
        assert!(keymap.opens_fold(&press(&z, false)));
        assert!(!keymap.opens_fold(&press(&z, true)));
        assert!(!keymap.opens_fold(&chord(&z, true, false, false)), "Cmd-Z undoes");
        for (letter, action) in [
            ("z", FoldAction::Toggle),
            ("c", FoldAction::Close),
            ("o", FoldAction::Open),
            ("r", FoldAction::Reduce),
            ("m", FoldAction::More),
        ] {
            let key = Key::Character(letter.into());
            assert_eq!(keymap.fold_action(&press(&key, false)), Some(action), "z {letter}");
        }
        let x = Key::Character("x".into());
        assert_eq!(keymap.fold_action(&press(&x, false)), None);
    }

    #[test]
    fn c_opens_the_configuration_windows() {
        let keymap = Keymap::default();
        let c = Key::Character("c".into());
        assert!(keymap.opens_config(&press(&c, false)));
        assert!(!keymap.opens_config(&press(&c, true)));
        assert!(!keymap.opens_config(&chord(&c, true, false, false)));

        let r = Key::Character("r".into());
        let d = Key::Character("d".into());
        assert_eq!(keymap.config_action(&press(&r, false)), Some(ConfigAction::Rules));
        assert_eq!(
            keymap.config_action(&press(&d, false)),
            Some(ConfigAction::DisplayRules)
        );
        assert_eq!(keymap.config_action(&press(&c, false)), Some(ConfigAction::Settings));
        // The wizard writes an account into the file the others edit, so it
        // is the shifted one.
        let a = Key::Character("a".into());
        assert_eq!(keymap.config_action(&press(&a, true)), Some(ConfigAction::Account));
        assert_eq!(
            keymap.config_action(&press(&a, false)),
            Some(ConfigAction::AddressLists)
        );
        assert_eq!(keymap.config_action(&press(&r, true)), None);
        let x = Key::Character("x".into());
        assert_eq!(keymap.config_action(&press(&x, false)), None);
    }

    #[test]
    fn s_searches_from_the_message_under_the_cursor() {
        let keymap = Keymap::default();
        let s = Key::Character("s".into());
        assert_eq!(keymap.opens_search(&press(&s, false)), Some(SearchMode::Replace));
        // Shift is what tells the two apart, so `S` starts the same
        // sequence and keeps the search the list is showing.
        assert_eq!(keymap.opens_search(&press(&s, true)), Some(SearchMode::Narrow));
        assert_eq!(keymap.opens_search(&chord(&s, true, false, false)), None);

        for (letter, action) in [
            ("s", SearchAction::Subject),
            ("f", SearchAction::From),
            ("d", SearchAction::Date),
            ("t", SearchAction::Thread),
            ("c", SearchAction::Contact),
        ] {
            let key = Key::Character(letter.into());
            assert_eq!(keymap.search_action(&press(&key, false)), Some(action), "s {letter}");
            // None of them takes shift, the way `m D` and `n R` do.
            assert_eq!(keymap.search_action(&press(&key, true)), None, "s {letter} shifted");
        }
        let x = Key::Character("x".into());
        assert_eq!(keymap.search_action(&press(&x, false)), None);
    }

    #[test]
    fn n_opens_the_composer() {
        let keymap = Keymap::default();
        let n = Key::Character("n".into());
        assert!(keymap.opens_new(&press(&n, false)));
        assert!(!keymap.opens_new(&press(&n, true)));
        assert!(!keymap.opens_new(&chord(&n, true, false, false)));

        assert_eq!(keymap.new_action(&press(&n, false)), Some(NewAction::Message));
        assert_eq!(keymap.new_action(&press(&n, true)), None);
        let x = Key::Character("x".into());
        assert_eq!(keymap.new_action(&press(&x, false)), None);
    }

    #[test]
    fn n_answers_the_selected_message() {
        let keymap = Keymap::default();
        let r = Key::Character("r".into());
        let f = Key::Character("f".into());
        assert_eq!(
            keymap.new_action(&press(&r, false)),
            Some(NewAction::Reply(ReplyKind::Reply))
        );
        assert_eq!(
            keymap.new_action(&press(&r, true)),
            Some(NewAction::Reply(ReplyKind::ReplyAll))
        );
        assert_eq!(
            keymap.new_action(&press(&f, false)),
            Some(NewAction::Reply(ReplyKind::Forward))
        );
        // Shift is the reply-all modifier and nothing else's.
        assert_eq!(keymap.new_action(&press(&f, true)), None);
        assert_eq!(keymap.new_action(&chord(&r, true, false, false)), None);
    }

    #[test]
    fn n_e_reopens_a_saved_draft() {
        let keymap = Keymap::default();
        let e = Key::Character("e".into());
        assert_eq!(keymap.new_action(&press(&e, false)), Some(NewAction::Edit));
        assert_eq!(keymap.new_action(&press(&e, true)), Some(NewAction::Template));
        let upper = Key::Character("E".into());
        assert_eq!(keymap.new_action(&press(&upper, true)), Some(NewAction::Template));
        assert_eq!(keymap.new_action(&chord(&e, true, true, false)), None);
    }

    #[test]
    fn space_toggles_the_mark() {
        let keymap = Keymap::default();
        let space = Key::Named(NamedKey::Space);
        assert!(keymap.toggles_mark(&press(&space, false)));
        assert!(!keymap.toggles_mark(&press(&space, true)));
        assert!(!keymap.toggles_mark(&chord(&space, true, false, false)));
        // Some platforms report the space bar as the character it types.
        let space_char = Key::Character(" ".into());
        assert!(keymap.toggles_mark(&press(&space_char, false)));
    }

    #[test]
    fn shift_space_toggles_the_conversation_mark() {
        let keymap = Keymap::default();
        let space = Key::Named(NamedKey::Space);
        assert!(keymap.toggles_thread_mark(&press(&space, true)));
        assert!(!keymap.toggles_thread_mark(&press(&space, false)));
        let space_char = Key::Character(" ".into());
        assert!(keymap.toggles_thread_mark(&press(&space_char, true)));
    }

    #[test]
    fn control_j_and_k_map_to_folder_navigation() {
        let keymap = Keymap::default();
        let j = Key::Character("j".into());
        let k = Key::Character("k".into());
        assert_eq!(
            keymap.folder_action(&chord(&j, false, false, true)),
            Some(FolderAction::Navigate(ListAction::NextRow))
        );
        assert_eq!(
            keymap.folder_action(&chord(&k, false, false, true)),
            Some(FolderAction::Navigate(ListAction::PrevRow))
        );
        assert_eq!(keymap.folder_action(&press(&j, false)), None);
    }

    #[test]
    fn shift_control_j_and_k_reorder_folders() {
        let keymap = Keymap::default();
        let j = Key::Character("j".into());
        let k = Key::Character("k".into());
        assert_eq!(
            keymap.folder_action(&chord(&j, false, true, true)),
            Some(FolderAction::Move(ListAction::NextRow))
        );
        assert_eq!(
            keymap.folder_action(&chord(&k, false, true, true)),
            Some(FolderAction::Move(ListAction::PrevRow))
        );
    }

    #[test]
    fn shift_f_starts_the_folder_sequence_and_nothing_else_does() {
        let keymap = Keymap::default();
        let f = Key::Character("f".into());
        assert!(keymap.opens_folder(&press(&f, true)));
        // Unshifted `f` is the forward key of the new sequence, and a
        // chord is the message list's page key.
        assert!(!keymap.opens_folder(&press(&f, false)));
        assert!(!keymap.opens_folder(&chord(&f, false, true, true)));
    }

    #[test]
    fn the_folder_sequence_creates_renames_and_deletes() {
        let keymap = Keymap::default();
        let n = Key::Character("n".into());
        let r = Key::Character("r".into());
        let d = Key::Character("d".into());
        assert_eq!(keymap.folder_command(&press(&n, false)), Some(FolderCommand::New));
        assert_eq!(keymap.folder_command(&press(&r, false)), Some(FolderCommand::Rename));
        assert_eq!(keymap.folder_command(&press(&d, true)), Some(FolderCommand::Delete));
        // Deleting takes the shift; unshifted `d` says nothing.
        assert_eq!(keymap.folder_command(&press(&d, false)), None);
        assert_eq!(keymap.folder_command(&press(&n, true)), None);
    }

    #[test]
    fn the_folder_sequence_hides_ignores_and_shows_the_hidden() {
        let keymap = Keymap::default();
        let h = Key::Character("h".into());
        let i = Key::Character("i".into());
        let dot = Key::Character(".".into());
        assert_eq!(keymap.folder_command(&press(&h, false)), Some(FolderCommand::Hide));
        assert_eq!(keymap.folder_command(&press(&i, false)), Some(FolderCommand::Ignore));
        assert_eq!(keymap.folder_command(&press(&dot, false)), Some(FolderCommand::ShowHidden));
        assert_eq!(keymap.folder_command(&chord(&h, false, false, true)), None);
    }

    #[test]
    fn the_folder_keys_are_free_of_the_navigation_chords() {
        let keymap = Keymap::default();
        for character in ["n", "r", "h", "i", "."] {
            let key = Key::Character(character.into());
            assert_eq!(keymap.folder_action(&press(&key, false)), None, "{character}");
        }
        let h = Key::Character("h".into());
        assert_eq!(keymap.folder_action(&chord(&h, false, false, true)), Some(FolderAction::Fold));
    }

    #[test]
    fn control_h_folds_and_control_l_unfolds() {
        let keymap = Keymap::default();
        let h = Key::Character("h".into());
        let l = Key::Character("l".into());
        assert_eq!(
            keymap.folder_action(&chord(&h, false, false, true)),
            Some(FolderAction::Fold)
        );
        assert_eq!(
            keymap.folder_action(&chord(&l, false, false, true)),
            Some(FolderAction::Unfold)
        );
    }

    #[test]
    fn control_f_and_b_page_the_list() {
        let keymap = Keymap::default();
        let f = Key::Character("f".into());
        let b = Key::Character("b".into());
        assert_eq!(
            keymap.list_action(&chord(&f, false, false, true)),
            Some(ListAction::PageForward)
        );
        assert_eq!(
            keymap.list_action(&chord(&b, false, false, true)),
            Some(ListAction::PageBack)
        );
        // Plain f/b are mark keys / typing, not paging.
        assert_eq!(keymap.list_action(&press(&f, false)), None);
        assert_eq!(keymap.list_action(&press(&b, false)), None);
    }

    fn alt_press(key: &Key) -> KeyPress<'_> {
        KeyPress {
            key,
            key_unmodified: None,
            text: None,
            cmd: false,
            shift: false,
            ctrl: false,
            alt: true,
        }
    }

    #[test]
    fn alt_j_and_k_scroll_the_body() {
        let keymap = Keymap::default();
        let j = Key::Character("j".into());
        let k = Key::Character("k".into());
        assert_eq!(keymap.body_scroll(&alt_press(&j)), Some(ListAction::NextRow));
        assert_eq!(keymap.body_scroll(&alt_press(&k)), Some(ListAction::PrevRow));
        // Plain j/k move the list selection instead.
        assert_eq!(keymap.body_scroll(&press(&j, false)), None);
        // Shift-J jumps to the last message, not the body.
        assert_eq!(keymap.body_scroll(&press(&j, true)), None);
        // Chords stay with their own bindings.
        assert_eq!(keymap.body_scroll(&chord(&j, false, true, true)), None);
    }

    #[test]
    fn shift_j_and_k_jump_to_the_ends_of_the_list() {
        let keymap = Keymap::default();
        let j = Key::Character("J".into());
        let k = Key::Character("K".into());
        assert_eq!(keymap.list_action(&press(&j, true)), Some(ListAction::LastRow));
        assert_eq!(keymap.list_action(&press(&k, true)), Some(ListAction::FirstRow));
        assert_eq!(keymap.list_action(&press(&j, false)), Some(ListAction::NextRow));
        // Chords stay with their own bindings.
        assert_eq!(keymap.list_action(&chord(&j, false, true, true)), None);
    }

    #[test]
    fn question_mark_opens_help_on_whichever_key_the_layout_puts_it() {
        let keymap = Keymap::default();
        let question = Key::Character("?".into());
        // Shift-/ on US, Shift-ß on German: both type "?".
        assert!(keymap.opens_help(&press(&question, true)));
        assert!(!keymap.opens_help(&chord(&question, true, true, false)));
    }

    #[test]
    fn slash_searches_on_us_and_german_layouts() {
        let keymap = Keymap::default();
        let slash = Key::Character("/".into());
        // US: the unshifted key. German: Shift-7.
        for shift in [false, true] {
            assert!(keymap.opens_query(&press(&slash, shift)), "shift {shift}");
            assert!(!keymap.opens_help(&press(&slash, shift)), "shift {shift}");
        }
        assert!(!keymap.opens_query(&chord(&slash, true, false, false)));
    }

    #[test]
    fn caps_lock_does_not_turn_a_letter_into_its_shifted_binding() {
        let keymap = Keymap::default();
        // Caps Lock reports "J" with no Shift held.
        let j = Key::Character("J".into());
        assert_eq!(keymap.list_action(&press(&j, false)), Some(ListAction::NextRow));
        assert_eq!(keymap.list_action(&press(&j, true)), Some(ListAction::LastRow));
    }

    #[test]
    fn digits_count_however_the_layout_reaches_them() {
        let keymap = Keymap::default();
        // French AZERTY types digits with Shift.
        let one = Key::Character("1".into());
        assert_eq!(keymap.link_number(&press(&one, true)), Some(1));
        // US Shift-1 types "!", which is no digit.
        let bang = Key::Character("!".into());
        assert_eq!(keymap.link_number(&press(&bang, true)), None);
    }

    #[test]
    fn punctuation_after_a_prefix_is_bound_by_character() {
        let keymap = Keymap::default();
        let dot = Key::Character(".".into());
        // A layout that puts "." under Shift still reaches the command.
        assert_eq!(keymap.folder_command(&press(&dot, true)), Some(FolderCommand::ShowHidden));
    }

    #[test]
    fn the_help_sequence_reaches_the_browser_and_the_key_list() {
        let keymap = Keymap::default();
        let question = Key::Character("?".into());
        let k = Key::Character("k".into());
        assert_eq!(keymap.help_action(&press(&question, true)), Some(HelpAction::Browser));
        assert_eq!(keymap.help_action(&press(&k, false)), Some(HelpAction::Shortcuts));
        assert_eq!(keymap.help_action(&press(&k, true)), None);
        let b = Key::Character("b".into());
        assert_eq!(keymap.help_action(&press(&b, true)), Some(HelpAction::BugReport));
        assert_eq!(keymap.help_action(&press(&b, false)), None);
        let a = Key::Character("a".into());
        assert_eq!(keymap.help_action(&press(&a, false)), Some(HelpAction::About));
        assert_eq!(keymap.help_action(&press(&a, true)), None);
        let x = Key::Character("x".into());
        assert_eq!(keymap.help_action(&press(&x, false)), None);
    }

    #[test]
    fn an_arrow_answers_whatever_its_letter_is_bound_to() {
        let keymap = Keymap::default();
        let down = Key::Named(NamedKey::ArrowDown);
        let up = Key::Named(NamedKey::ArrowUp);
        let left = Key::Named(NamedKey::ArrowLeft);
        let right = Key::Named(NamedKey::ArrowRight);
        assert_eq!(keymap.list_action(&press(&down, false)), Some(ListAction::NextRow));
        assert_eq!(keymap.list_action(&press(&up, false)), Some(ListAction::PrevRow));
        assert_eq!(keymap.list_action(&press(&down, true)), Some(ListAction::LastRow));
        assert_eq!(
            keymap.folder_action(&chord(&down, false, false, true)),
            Some(FolderAction::Navigate(ListAction::NextRow))
        );
        assert_eq!(
            keymap.folder_action(&chord(&up, false, true, true)),
            Some(FolderAction::Move(ListAction::PrevRow))
        );
        assert_eq!(keymap.folder_action(&chord(&left, false, false, true)), Some(FolderAction::Fold));
        assert_eq!(keymap.folder_action(&chord(&right, false, false, true)), Some(FolderAction::Unfold));
        let alt_down = KeyPress { alt: true, ..press(&down, false) };
        assert_eq!(keymap.body_scroll(&alt_down), Some(ListAction::NextRow));
        assert_eq!(keymap.list_action(&press(&up, true)), Some(ListAction::FirstRow));
        // Held with Command, the arrow is Cmd-J, bound to nothing.
        assert_eq!(keymap.list_action(&chord(&down, true, false, false)), None);
    }

    #[test]
    fn an_arrow_follows_its_letter_when_the_letter_moves() {
        let keymap = configured("[keys]\nnext_message = \"x\"\nprevious_message = \"y\"\n");
        let down = Key::Named(NamedKey::ArrowDown);
        assert_eq!(keymap.list_action(&press(&down, false)), None);
    }

    fn configured(keys: &str) -> Keymap {
        Keymap::from_config(&crate::settings::config::Config::from_user_toml(keys).expect("test settings"))
    }

    #[test]
    fn a_rebound_command_answers_its_new_key_and_not_its_old_one() {
        let keymap = configured("[keys]\nnext_message = \"Down\"\n[keys.mark]\nprefix = \"x\"\nread = \"Ctrl-R\"\n");
        let down = Key::Named(NamedKey::ArrowDown);
        let j = Key::Character("j".into());
        assert_eq!(keymap.list_action(&press(&down, false)), Some(ListAction::NextRow));
        assert_eq!(keymap.list_action(&press(&j, false)), None);

        let x = Key::Character("x".into());
        let m = Key::Character("m".into());
        assert_eq!(keymap.mark_target(&press(&x, false)), Some(MarkTarget::Selected));
        assert_eq!(keymap.mark_target(&press(&m, false)), None);
        let r = Key::Character("r".into());
        assert_eq!(keymap.mark_action(&chord(&r, false, false, true)), Some(MarkAction::Read));
        assert_eq!(keymap.mark_action(&press(&r, false)), None);
    }

    #[test]
    fn a_command_bound_to_nothing_answers_nothing() {
        let keymap = configured("[keys]\nundo = \"\"\n");
        let u = Key::Character("u".into());
        assert!(!keymap.undoes(&press(&u, false)));
    }

    #[test]
    fn the_hint_bar_names_the_keys_the_configuration_binds() {
        let keymap = configured("[keys.mark]\nread = \"x\"\nunread = \"\"\n");
        let hint = keymap.hint(HintFor::Mark(MarkTarget::Selected));
        assert!(hint.contains("x read"), "{hint}");
        assert!(!hint.contains("r read"), "{hint}");
        assert!(!hint.contains("unread"), "{hint}");
    }

    #[test]
    fn the_hint_bar_offers_every_command_its_prefix_leads_to() {
        let keymap = Keymap::default();
        // `m h` and `n e` were missing from the bars written out in labels.
        assert!(keymap.hint(HintFor::Mark(MarkTarget::Selected)).contains("h "));
        assert!(keymap.hint(HintFor::New).contains("e "));
        let on = keymap.hint(HintFor::Options(true));
        let off = keymap.hint(HintFor::Options(false));
        assert_ne!(on, off, "the bar shows the threading state");
    }
}
