//! The keys the main window's commands answer to, as the `[keys]` section
//! of `config.toml` writes them.
//!
//! Every command has a name in that section and one chord, or `""` for
//! none. A chord is written the way the key list spells one: `j`, `J` (Shift-J),
//! `Ctrl-F`, `Ctrl-Shift-J`, `Alt-K`, `Accel-Z` (Command on macOS, Control
//! elsewhere), `PageDown`, `Space`. The commands a two-key sequence reaches
//! sit in a table of their own, whose `prefix` is the first key:
//! `[keys.mark]` holds `prefix = "m"` and `read = "r"`, so `m r` marks
//! a message read.
//!
//! Nothing here knows about a keyboard event. The window matches a
//! [`Chord`] against the press it decoded; this module reads the section,
//! reports what it cannot use, and names each binding for the hint bar, the
//! Shortcuts window and the menu.

use crate::labels::keys as lb;
use crate::shared::config_file::Step;

/// The keys a command is matched among: the first key of a press, or the
/// key after one of the prefixes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Scope {
    Top,
    Mark,
    Options,
    Developer,
    Fold,
    Help,
    Config,
    Folder,
    New,
    Search,
}

impl Scope {
    /// The commands whose keys lead to this scope, in the order they are
    /// pressed. Where two prefixes open it (`m` and `M`) the first stands
    /// for both.
    pub fn path(self) -> &'static [Command] {
        use Command::*;
        match self {
            Scope::Top => &[],
            Scope::Mark => &[MarkPrefix],
            Scope::Options => &[OptionsPrefix],
            Scope::Developer => &[OptionsPrefix, OptionDeveloper],
            Scope::Fold => &[FoldPrefix],
            Scope::Help => &[HelpPrefix],
            Scope::Config => &[ConfigPrefix],
            Scope::Folder => &[FolderPrefix],
            Scope::New => &[NewPrefix],
            Scope::Search => &[SearchPrefix],
        }
    }
}

/// Everything the main window does on a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    NextMessage,
    PreviousMessage,
    PageForward,
    PageBack,
    FirstMessage,
    LastMessage,
    NextFolder,
    PreviousFolder,
    MoveFolderDown,
    MoveFolderUp,
    FoldFolder,
    UnfoldFolder,
    ScrollDown,
    ScrollUp,
    Search,
    GoTo,
    Undo,
    Redo,
    StashDraft,
    ToggleMark,
    ToggleThreadMark,
    MarkPrefix,
    MarkViewPrefix,
    ActionsPrefix,
    OptionsPrefix,
    FoldPrefix,
    ConfigPrefix,
    NewPrefix,
    FolderPrefix,
    SearchPrefix,
    SearchNarrowPrefix,
    HelpPrefix,
    MarkRead,
    MarkUnread,
    MarkFlag,
    MarkTag,
    MarkEditTags,
    MarkNote,
    MarkMove,
    MarkArchive,
    MarkDelete,
    MarkSave,
    MarkInspect,
    MarkLinks,
    MarkFormat,
    OptionThreading,
    OptionDeveloper,
    DeveloperDebug,
    DeveloperMessage,
    DeveloperSlowQueries,
    DeveloperRebuildSearchIndex,
    FoldToggle,
    FoldClose,
    FoldOpen,
    FoldReduce,
    FoldMore,
    HelpBrowser,
    HelpShortcuts,
    HelpAbout,
    HelpBugReport,
    ConfigSettings,
    ConfigRules,
    ConfigDisplayRules,
    ConfigAddressLists,
    ConfigAccount,
    ConfigPassphrases,
    FolderNew,
    FolderRename,
    FolderDelete,
    FolderHide,
    FolderIgnore,
    FolderShowHidden,
    NewMessage,
    NewReply,
    NewReplyAll,
    NewForward,
    NewEdit,
    NewTemplate,
    SearchSubject,
    SearchFrom,
    SearchDate,
    SearchThread,
    SearchContact,
}

/// Where a command is written and where it is matched.
pub struct Entry {
    pub command: Command,
    /// The table under `[keys]` it is written in; empty for `[keys]` itself.
    pub section: &'static str,
    pub name: &'static str,
    pub scope: Scope,
}

const fn entry(command: Command, section: &'static str, name: &'static str, scope: Scope) -> Entry {
    Entry { command, section, name, scope }
}

/// Every command, in the order its keys are tried and listed.
pub const COMMANDS: &[Entry] = {
    use Command::*;
    use Scope::*;
    &[
        entry(NextMessage, "", "next_message", Top),
        entry(PreviousMessage, "", "previous_message", Top),
        entry(PageForward, "", "page_forward", Top),
        entry(PageBack, "", "page_back", Top),
        entry(FirstMessage, "", "first_message", Top),
        entry(LastMessage, "", "last_message", Top),
        entry(NextFolder, "", "next_folder", Top),
        entry(PreviousFolder, "", "previous_folder", Top),
        entry(MoveFolderDown, "", "move_folder_down", Top),
        entry(MoveFolderUp, "", "move_folder_up", Top),
        entry(FoldFolder, "", "fold_folder", Top),
        entry(UnfoldFolder, "", "unfold_folder", Top),
        entry(ScrollDown, "", "scroll_down", Top),
        entry(ScrollUp, "", "scroll_up", Top),
        entry(Command::Search, "", "search_line", Top),
        entry(GoTo, "", "go_to", Top),
        entry(Undo, "", "undo", Top),
        entry(Redo, "", "redo", Top),
        entry(StashDraft, "", "stash_draft", Top),
        entry(ToggleMark, "", "toggle_mark", Top),
        entry(ToggleThreadMark, "", "toggle_thread_mark", Top),
        entry(MarkPrefix, "mark", "prefix", Top),
        entry(MarkViewPrefix, "mark", "mark_all_prefix", Top),
        entry(MarkRead, "mark", "read", Mark),
        entry(MarkUnread, "mark", "unread", Mark),
        entry(MarkFlag, "mark", "flag", Mark),
        entry(MarkTag, "mark", "tag", Mark),
        entry(MarkEditTags, "mark", "edit_tags", Mark),
        entry(MarkNote, "mark", "note", Mark),
        entry(MarkMove, "mark", "move", Mark),
        entry(MarkArchive, "mark", "archive", Mark),
        entry(MarkDelete, "mark", "delete", Mark),
        entry(MarkSave, "mark", "save", Mark),
        entry(MarkInspect, "mark", "source", Mark),
        entry(MarkLinks, "mark", "links", Mark),
        entry(MarkFormat, "mark", "format", Mark),
        entry(ActionsPrefix, "actions", "prefix", Top),
        entry(OptionsPrefix, "options", "prefix", Top),
        entry(OptionThreading, "options", "threading", Options),
        entry(OptionDeveloper, "options", "developer", Options),
        entry(DeveloperDebug, "developer", "debug", Developer),
        entry(DeveloperMessage, "developer", "message", Developer),
        entry(DeveloperSlowQueries, "developer", "slow_queries", Developer),
        entry(DeveloperRebuildSearchIndex, "developer", "rebuild_search_index", Developer),
        entry(FoldPrefix, "fold", "prefix", Top),
        entry(FoldToggle, "fold", "toggle", Fold),
        entry(FoldClose, "fold", "close", Fold),
        entry(FoldOpen, "fold", "open", Fold),
        entry(FoldReduce, "fold", "reduce", Fold),
        entry(FoldMore, "fold", "more", Fold),
        entry(ConfigPrefix, "config", "prefix", Top),
        entry(ConfigSettings, "config", "settings", Config),
        entry(ConfigRules, "config", "rules", Config),
        entry(ConfigDisplayRules, "config", "display_rules", Config),
        entry(ConfigAddressLists, "config", "address_lists", Config),
        entry(ConfigAccount, "config", "account", Config),
        entry(ConfigPassphrases, "config", "mcp", Config),
        entry(NewPrefix, "new", "prefix", Top),
        entry(NewMessage, "new", "message", New),
        entry(NewReply, "new", "reply", New),
        entry(NewReplyAll, "new", "reply_all", New),
        entry(NewForward, "new", "forward", New),
        entry(NewEdit, "new", "edit", New),
        entry(NewTemplate, "new", "template", New),
        entry(FolderPrefix, "folder", "prefix", Top),
        entry(FolderNew, "folder", "new", Folder),
        entry(FolderRename, "folder", "rename", Folder),
        entry(FolderDelete, "folder", "delete", Folder),
        entry(FolderHide, "folder", "hide", Folder),
        entry(FolderIgnore, "folder", "ignore", Folder),
        entry(FolderShowHidden, "folder", "show_hidden", Folder),
        entry(SearchPrefix, "search", "prefix", Top),
        entry(SearchNarrowPrefix, "search", "narrow_prefix", Top),
        entry(SearchSubject, "search", "subject", Scope::Search),
        entry(SearchFrom, "search", "from", Scope::Search),
        entry(SearchDate, "search", "date", Scope::Search),
        entry(SearchThread, "search", "thread", Scope::Search),
        entry(SearchContact, "search", "contact", Scope::Search),
        entry(HelpPrefix, "help", "prefix", Top),
        entry(HelpBrowser, "help", "help", Help),
        entry(HelpShortcuts, "help", "shortcuts", Help),
        entry(HelpAbout, "help", "about", Help),
        entry(HelpBugReport, "help", "bug_report", Help),
    ]
};

impl Command {
    pub fn entry(self) -> &'static Entry {
        COMMANDS
            .iter()
            .find(|entry| entry.command == self)
            .expect("every command has an entry")
    }

    pub fn scope(self) -> Scope {
        self.entry().scope
    }

    /// Where the command is written: `undo`, or `mark.read` for one in a
    /// table of its own.
    pub fn path(self) -> String {
        let entry = self.entry();
        if entry.section.is_empty() {
            entry.name.to_string()
        } else {
            format!("{}.{}", entry.section, entry.name)
        }
    }

    /// The command [`Command::path`] names.
    pub fn from_path(path: &str) -> Option<Command> {
        COMMANDS.iter().map(|entry| entry.command).find(|command| command.path() == path)
    }
}

/// A key known by its name, not by a character it types.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Named {
    Space,
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Home,
    End,
    PageUp,
    PageDown,
    Up,
    Down,
    Left,
    Right,
}

const NAMES: &[(Named, &[&str], &str, &str)] = &[
    (Named::Space, &["space"], "Space", "␣"),
    (Named::Escape, &["escape", "esc"], "Esc", "⎋"),
    (Named::Enter, &["enter", "return"], "Enter", "↩"),
    (Named::Tab, &["tab"], "Tab", "⇥"),
    (Named::Backspace, &["backspace"], "Backspace", "⌫"),
    (Named::Delete, &["delete", "del"], "Delete", "⌦"),
    (Named::Home, &["home"], "Home", "↖"),
    (Named::End, &["end"], "End", "↘"),
    (Named::PageUp, &["pageup", "pgup"], "PgUp", "⇞"),
    (Named::PageDown, &["pagedown", "pgdn"], "PgDn", "⇟"),
    (Named::Up, &["up"], "Up", "↑"),
    (Named::Down, &["down"], "Down", "↓"),
    (Named::Left, &["left"], "Left", "←"),
    (Named::Right, &["right"], "Right", "→"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ChordKey {
    /// The character the layout types. A letter is kept in lower case,
    /// its case being [`Chord::shift`].
    Char(char),
    Named(Named),
}

/// One press: a key and the modifiers held with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: ChordKey,
    pub ctrl: bool,
    pub alt: bool,
    pub cmd: bool,
    /// Command or Control, whichever the hand reaches for.
    pub accel: bool,
    /// Held with the key. Meaningless for a character without case: `?`
    /// is Shift-/ on one layout and a key of its own on another, and is
    /// bound as the character.
    pub shift: bool,
}

impl Chord {
    /// Reads a chord as `[keys]` writes it.
    pub fn parse(text: &str) -> Result<Chord, String> {
        let written = text;
        // A lone space is the space bar, not a blank.
        let mut rest = if text == " " { text } else { text.trim() };
        let mut chord = Chord {
            key: ChordKey::Char(' '),
            ctrl: false,
            alt: false,
            cmd: false,
            accel: false,
            shift: false,
        };
        let mut explicit_shift = false;
        'modifiers: loop {
            for (prefix, which) in [
                ("ctrl-", 0),
                ("control-", 0),
                ("alt-", 1),
                ("option-", 1),
                ("opt-", 1),
                ("cmd-", 2),
                ("command-", 2),
                ("accel-", 3),
                ("shift-", 4),
            ] {
                let head = rest.get(..prefix.len());
                if rest.len() > prefix.len() && head.is_some_and(|head| head.eq_ignore_ascii_case(prefix)) {
                    match which {
                        0 => chord.ctrl = true,
                        1 => chord.alt = true,
                        2 => chord.cmd = true,
                        3 => chord.accel = true,
                        _ => explicit_shift = true,
                    }
                    rest = &rest[prefix.len()..];
                    continue 'modifiers;
                }
            }
            break;
        }
        if rest.is_empty() {
            return Err(lb::no_key(written));
        }
        if chord.accel && (chord.ctrl || chord.cmd) {
            return Err(lb::accel_with_ctrl_or_cmd(written));
        }
        let mut characters = rest.chars();
        chord.key = match (characters.next(), characters.next()) {
            (Some(' '), None) => ChordKey::Named(Named::Space),
            (Some(character), None) => {
                let cased = character.is_lowercase() || character.is_uppercase();
                if !cased && explicit_shift {
                    return Err(lb::shift_on_uncased(written, character));
                }
                // Bare, a capital is how Shift is written (`J`); in a chord
                // the letter is named and Shift written out (`Ctrl-Shift-J`).
                chord.shift = explicit_shift || (cased && !chord.chorded() && character.is_uppercase());
                match character.to_lowercase().next() {
                    Some(lower) if cased => ChordKey::Char(lower),
                    _ => ChordKey::Char(character),
                }
            }
            _ => {
                let named = NAMES
                    .iter()
                    .find(|(_, spellings, _, _)| spellings.iter().any(|name| name.eq_ignore_ascii_case(rest)))
                    .map(|(named, _, _, _)| *named)
                    .ok_or_else(|| lb::unknown_key(written))?;
                chord.shift = explicit_shift;
                ChordKey::Named(named)
            }
        };
        Ok(chord)
    }

    /// Control, Alt or Command is held: the press is a chord, not typing.
    pub fn chorded(&self) -> bool {
        self.ctrl || self.alt || self.cmd || self.accel
    }

    /// Whether Shift tells this key from another.
    pub fn shift_counts(&self) -> bool {
        match self.key {
            ChordKey::Char(character) => character.is_lowercase() || character.is_uppercase(),
            ChordKey::Named(_) => true,
        }
    }

    /// Whether the chord answers a press holding exactly these modifiers.
    pub fn takes_modifiers(&self, ctrl: bool, alt: bool, cmd: bool) -> bool {
        if alt != self.alt {
            return false;
        }
        if self.accel {
            ctrl || cmd
        } else {
            ctrl == self.ctrl && cmd == self.cmd
        }
    }

    /// Some press answers to both chords.
    pub fn overlaps(&self, other: &Chord) -> bool {
        if self.key != other.key || self.shift_counts() && self.shift != other.shift {
            return false;
        }
        [false, true].into_iter().any(|ctrl| {
            [false, true].into_iter().any(|alt| {
                [false, true].into_iter().any(|cmd| {
                    self.takes_modifiers(ctrl, alt, cmd) && other.takes_modifiers(ctrl, alt, cmd)
                })
            })
        })
    }

    /// The chord as the key list writes it, `accel` naming the
    /// accelerator: `j`, `J`, `Ctrl-Shift-J`, `Cmd-Z`, `PgDn`.
    pub fn text(&self, accel: &str) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push_str("Ctrl-");
        }
        if self.alt {
            out.push_str("Alt-");
        }
        if self.cmd {
            out.push_str("Cmd-");
        }
        if self.accel {
            out.push_str(accel);
            out.push('-');
        }
        match self.key {
            ChordKey::Char(character) if self.chorded() => {
                if self.shift {
                    out.push_str("Shift-");
                }
                out.extend(character.to_uppercase());
            }
            ChordKey::Char(character) if self.shift => out.extend(character.to_uppercase()),
            ChordKey::Char(character) => out.push(character),
            ChordKey::Named(named) => {
                if self.shift {
                    out.push_str("Shift-");
                }
                out.push_str(spelling(named).0);
            }
        }
        out
    }

    /// The chord in the symbols a macOS menu writes: `⌃F`, `⌥J`, `⌃⇧J`.
    /// `alone` is set when the chord is the whole binding, where a bare
    /// capital reads better as `⇧K`; inside a sequence it stays `n R`.
    pub fn glyphs(&self, alone: bool) -> String {
        let mut out = String::new();
        if self.ctrl {
            out.push('⌃');
        }
        if self.alt {
            out.push('⌥');
        }
        let bare_capital = matches!(self.key, ChordKey::Char(_)) && !self.chorded();
        if self.shift && (!bare_capital || alone) {
            out.push('⇧');
        }
        if self.cmd || self.accel {
            out.push('⌘');
        }
        match self.key {
            ChordKey::Char(character) if self.chorded() || self.shift => out.extend(character.to_uppercase()),
            ChordKey::Char(character) => out.push(character),
            ChordKey::Named(named) => out.push_str(spelling(named).1),
        }
        out
    }
}

fn spelling(named: Named) -> (&'static str, &'static str) {
    NAMES
        .iter()
        .find(|(candidate, _, _, _)| *candidate == named)
        .map(|(_, _, text, glyph)| (*text, *glyph))
        .expect("every named key is spelled")
}

/// What `[keys]` binds: each command's chords, in the order the commands
/// are tried.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Bindings {
    chords: Vec<(Command, Scope, Chord)>,
}

/// One thing `[keys]` says that cannot be used, and where it says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    pub path: Vec<Step>,
    pub message: String,
}

fn path_of(entry: &Entry) -> Vec<Step> {
    let mut path = vec![Step::Key("keys".into())];
    if !entry.section.is_empty() {
        path.push(Step::Key(entry.section.into()));
    }
    path.push(Step::Key(entry.name.into()));
    path
}

impl Bindings {
    /// The bindings `keys` (the `[keys]` table) writes, and what in it
    /// could not be used. A chord that cannot be read, `""`, or a command
    /// left out means no key. Two commands one press would reach are
    /// both kept and reported: the first in [`COMMANDS`] order answers.
    pub fn from_table(keys: &toml::Table) -> (Bindings, Vec<Problem>) {
        let mut problems = Vec::new();
        let mut chords = Vec::new();
        for entry in COMMANDS {
            let table = if entry.section.is_empty() {
                Some(keys)
            } else {
                keys.get(entry.section).and_then(toml::Value::as_table)
            };
            let Some(value) = table.and_then(|table| table.get(entry.name)) else { continue };
            let path = path_of(entry);
            let Some(written) = value.as_str() else {
                problems.push(Problem { path, message: lb::NOT_A_STRING.to_string() });
                continue;
            };
            if written.is_empty() {
                continue;
            }
            match Chord::parse(written) {
                Ok(chord) => {
                    let clash = chords.iter().find(|(other, scope, earlier): &&(Command, Scope, Chord)| {
                        *other != entry.command && *scope == entry.scope && earlier.overlaps(&chord)
                    });
                    if let Some((other, _, _)) = clash {
                        problems.push(Problem { path, message: lb::clash(&chord.text("Accel"), &other.path()) });
                    }
                    chords.push((entry.command, entry.scope, chord));
                }
                Err(message) => problems.push(Problem { path, message }),
            }
        }
        for (name, value) in keys {
            let known_section = value.is_table()
                && COMMANDS.iter().any(|entry| entry.section == name.as_str());
            if known_section {
                let table = value.as_table().expect("checked above");
                for inner in table.keys() {
                    if !COMMANDS.iter().any(|entry| entry.section == name.as_str() && entry.name == inner.as_str()) {
                        let path = vec![Step::Key("keys".into()), Step::Key(name.clone()), Step::Key(inner.clone())];
                        problems.push(Problem { path, message: lb::unknown_command(&format!("{name}.{inner}")) });
                    }
                }
            } else if !COMMANDS.iter().any(|entry| entry.section.is_empty() && entry.name == name.as_str()) {
                let path = vec![Step::Key("keys".into()), Step::Key(name.clone())];
                problems.push(Problem { path, message: lb::unknown_command(name) });
            }
        }
        (Bindings { chords }, problems)
    }

    /// What the shipped `config.toml` binds.
    pub fn shipped() -> &'static Bindings {
        static SHIPPED: std::sync::OnceLock<Bindings> = std::sync::OnceLock::new();
        SHIPPED.get_or_init(|| {
            let config = crate::settings::config::Config::from_user_toml("").expect("the shipped configuration reads");
            Bindings::from_table(&config.keys).0
        })
    }

    /// The bindings matched among in `scope`, in the order the commands
    /// are tried.
    pub fn in_scope(&self, scope: Scope) -> impl Iterator<Item = (Command, &Chord)> {
        self.chords.iter().filter(move |(_, bound, _)| *bound == scope).map(|(command, _, chord)| (*command, chord))
    }

    pub fn chords(&self, command: Command) -> impl Iterator<Item = &Chord> {
        self.chords.iter().filter(move |(bound, _, _)| *bound == command).map(|(_, _, chord)| chord)
    }

    pub fn first(&self, command: Command) -> Option<&Chord> {
        self.chords(command).next()
    }

    /// Each whole sequence that reaches `command`, keys spelled by
    /// `spell`: `["m r"]`, `["j"]`, `["Ctrl-F", "PgDn"]`. Empty when the
    /// command, or a prefix on the way to it, has no key.
    pub fn sequences(&self, command: Command, spell: impl Fn(&Chord, bool) -> String) -> Vec<String> {
        let path = command.scope().path();
        let mut lead = Vec::new();
        for prefix in path {
            match self.first(*prefix) {
                Some(chord) => lead.push(spell(chord, false)),
                None => return Vec::new(),
            }
        }
        self.chords(command)
            .map(|chord| {
                let mut keys = lead.clone();
                keys.push(spell(chord, path.is_empty()));
                keys.join(" ")
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(text: &str) -> toml::Table {
        toml::from_str(text).expect("test TOML")
    }

    #[test]
    fn a_capital_names_shift_and_a_chord_names_it_in_words() {
        let bare = Chord::parse("J").unwrap();
        assert_eq!(bare.key, ChordKey::Char('j'));
        assert!(bare.shift && !bare.chorded());

        let control = Chord::parse("Ctrl-J").unwrap();
        assert!(control.ctrl && !control.shift);
        let shifted = Chord::parse("ctrl-shift-j").unwrap();
        assert!(shifted.ctrl && shifted.shift);
        assert_eq!(Chord::parse("Shift-j").unwrap(), bare);
    }

    #[test]
    fn a_character_without_case_is_bound_as_typed() {
        let question = Chord::parse("?").unwrap();
        assert_eq!(question.key, ChordKey::Char('?'));
        assert!(!question.shift_counts());
        assert!(Chord::parse("Shift-?").is_err());
        // The minus is a key like any other, after its modifiers.
        assert_eq!(Chord::parse("Ctrl--").unwrap().key, ChordKey::Char('-'));
    }

    #[test]
    fn named_keys_read_in_any_case_and_spelling() {
        assert_eq!(Chord::parse("pagedown").unwrap().key, ChordKey::Named(Named::PageDown));
        assert_eq!(Chord::parse("PgDn").unwrap().key, ChordKey::Named(Named::PageDown));
        assert_eq!(Chord::parse("Space").unwrap().key, ChordKey::Named(Named::Space));
        assert_eq!(Chord::parse(" ").unwrap().key, ChordKey::Named(Named::Space));
        assert!(Chord::parse("PageSideways").is_err());
        assert!(Chord::parse("Ctrl-").is_err());
        assert!(Chord::parse("").is_err());
    }

    #[test]
    fn accel_stands_alone() {
        let undo = Chord::parse("Accel-Z").unwrap();
        assert!(undo.takes_modifiers(true, false, false));
        assert!(undo.takes_modifiers(false, false, true));
        assert!(!undo.takes_modifiers(false, false, false));
        assert!(Chord::parse("Accel-Ctrl-Z").is_err());
    }

    #[test]
    fn spelling_a_chord_reads_back_as_the_same_chord() {
        for written in ["j", "J", "Ctrl-F", "Ctrl-Shift-J", "Alt-K", "/", "?", "PgDn", "Space", "Shift-Tab", "Cmd-,"] {
            let chord = Chord::parse(written).unwrap();
            assert_eq!(Chord::parse(&chord.text("Cmd")).unwrap(), chord, "{written}");
        }
        assert_eq!(Chord::parse("Accel-z").unwrap().text("Cmd"), "Cmd-Z");
    }

    #[test]
    fn menu_glyphs_mark_shift_on_a_lone_capital_only() {
        let capital = Chord::parse("K").unwrap();
        assert_eq!(capital.glyphs(true), "⇧K");
        assert_eq!(capital.glyphs(false), "K");
        assert_eq!(Chord::parse("Ctrl-Shift-J").unwrap().glyphs(true), "⌃⇧J");
        assert_eq!(Chord::parse("Space").unwrap().glyphs(true), "␣");
    }

    #[test]
    fn overlapping_chords_are_the_ones_a_single_press_reaches() {
        let parse = |text| Chord::parse(text).unwrap();
        assert!(parse("Accel-Z").overlaps(&parse("Ctrl-Z")));
        assert!(!parse("Accel-Z").overlaps(&parse("z")));
        assert!(!parse("j").overlaps(&parse("J")));
        assert!(parse("?").overlaps(&parse("?")));
    }

    #[test]
    fn a_table_binds_the_chords_it_lists() {
        let (bindings, problems) = Bindings::from_table(&table(
            "next_message = \"Down\"\nundo = \"\"\n[mark]\nprefix = \"x\"\nread = \"y\"\n",
        ));
        assert!(problems.is_empty(), "{problems:?}");
        let texts: Vec<String> = bindings.chords(Command::NextMessage).map(|chord| chord.text("Cmd")).collect();
        assert_eq!(texts, ["Down"]);
        assert!(bindings.first(Command::Undo).is_none());
        let spell = |chord: &Chord, _| chord.text("Cmd");
        assert_eq!(bindings.sequences(Command::MarkRead, spell), ["x y"]);
        // Nothing bound, nothing to press.
        assert!(bindings.sequences(Command::MarkUnread, spell).is_empty());
    }

    #[test]
    fn a_sequence_without_its_prefix_cannot_be_reached() {
        let (bindings, _) = Bindings::from_table(&table("[mark]\nread = \"r\"\n"));
        assert!(bindings.sequences(Command::MarkRead, |chord, _| chord.text("Cmd")).is_empty());
    }

    #[test]
    fn what_cannot_be_used_is_reported_where_it_is_written() {
        let (bindings, problems) = Bindings::from_table(&table(
            "undo = 3\nsearch_line = \"Hyper-/\"\nteleport = \"t\"\nnext_message = \"n\"\n[mark]\nwhatever = \"w\"\n",
        ));
        let paths: Vec<String> = problems.iter().map(|problem| crate::shared::config_file::dotted(&problem.path)).collect();
        assert!(paths.contains(&"keys.undo".to_string()), "{paths:?}");
        assert!(paths.contains(&"keys.search_line".to_string()), "{paths:?}");
        assert!(paths.contains(&"keys.teleport".to_string()), "{paths:?}");
        assert!(paths.contains(&"keys.mark.whatever".to_string()), "{paths:?}");
        // What could be read still binds.
        assert_eq!(bindings.chords(Command::NextMessage).count(), 1);
    }

    #[test]
    fn two_commands_on_one_press_are_reported_in_their_scope_only() {
        let (_, problems) = Bindings::from_table(&table(
            "next_message = \"j\"\nprevious_message = \"j\"\n[mark]\nread = \"j\"\n",
        ));
        assert_eq!(problems.len(), 1, "{problems:?}");
        assert_eq!(crate::shared::config_file::dotted(&problems[0].path), "keys.previous_message");
    }

    #[test]
    fn the_shipped_keys_read_without_a_problem() {
        let config = crate::settings::config::Config::from_user_toml("").unwrap();
        let (bindings, problems) = Bindings::from_table(&config.keys);
        assert!(problems.is_empty(), "{problems:?}");
        for entry in COMMANDS {
            assert!(bindings.first(entry.command).is_some(), "{} ships without a key", entry.command.path());
        }
    }

    #[test]
    fn every_command_is_found_by_its_path() {
        for entry in COMMANDS {
            assert_eq!(Command::from_path(&entry.command.path()), Some(entry.command));
        }
    }
}
