//! What the menu bar offers, as plain data.
//!
//! winit builds no main menu, so an unbundled binary starts with none at
//! all: every command the app has lives on a key the user has to know. The
//! spec here names them. Each entry is a `MenuCommand` the app already has
//! a keyboard path for; picking one posts that command through the event
//! loop, where the app's state is, and not from the callback the system
//! raised it on.
//!
//! The spec is the same on every platform so its invariants stay testable;
//! building a bar out of it is the platform module's, in `macos::menu`.
#![cfg_attr(not(target_os = "macos"), allow(dead_code))]

use crate::labels::menu as labels;

use crate::gui::keys::{FolderAction, Keymap, ListAction, MarkAction, MarkTarget};
use crate::settings::keybindings::Command as Key;
use crate::gui::reply::ReplyKind;
use std::ffi::CStr;

/// What picking a menu item asks the app to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MenuCommand {
    Settings,
    /// The Connection Wizard, over the main window.
    AddAccount,
    Rules,
    DisplayRules,
    Shortcuts,
    Help,
    /// The About window: version, license, third-party licenses.
    About,
    Compose,
    /// Answers the message on screen; the composer opens quoting it.
    Reply(ReplyKind),
    /// Opens the draft on screen in a composer again.
    EditDraft,
    /// Opens the draft or sent message on screen in a composer as a
    /// template, which stays.
    DraftAsTemplate,
    CloseWindow,
    Quit,
    Mark(MarkTarget, MarkAction),
    /// Puts the messages the last action changed back the way they were.
    Undo,
    /// Puts back what the last undo took back.
    Redo,
    /// Space: marks the selected message and moves on to the next one,
    /// narrowing the view-wide actions.
    ToggleMark,
    /// Shift-Space: the same for the selected conversation, moving past it.
    ToggleThreadMark,
    UnmarkAll,
    Select(ListAction),
    Folder(FolderAction),
    /// Opens the folder/tag picker.
    GoTo,
    Search,
    ScrollBody(ListAction),
    Threading,
    Debug,
    MessageDetails,
    SlowQueries,
    RebuildSearchIndex,
}

/// How an item advertises the keys that reach it.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Shortcut {
    /// A Command chord. AppKit matches it and draws it in the item's own
    /// shortcut column; an uppercase letter asks for Shift.
    Key(&'static str),
    /// Keys AppKit must not match: the bare-key bindings and the two-key
    /// sequences. Drawn in the shortcut column as text instead.
    Hint(String),
    /// A standard AppKit item, with no binding of the app's own.
    None,
}

/// One entry in a menu.
pub(super) enum Item {
    /// Handled by the app, over the event loop.
    Command { title: String, command: MenuCommand, shortcut: Shortcut },
    /// Handled by AppKit's responder chain — the standard items (About,
    /// Hide, Zoom) the app has no state of its own to answer with.
    System { title: &'static str, selector: &'static CStr, shortcut: Shortcut },
    Submenu { title: String, items: Vec<Item> },
    Separator,
}

impl Item {
    pub(super) fn title(&self) -> Option<&str> {
        match self {
            Item::Command { title, .. } | Item::Submenu { title, .. } => Some(title),
            Item::System { title, .. } => Some(title),
            Item::Separator => None,
        }
    }

    pub(super) fn shortcut(&self) -> &Shortcut {
        match self {
            Item::Command { shortcut, .. } | Item::System { shortcut, .. } => shortcut,
            Item::Submenu { .. } | Item::Separator => &Shortcut::None,
        }
    }
}

/// A menu AppKit wants to know about beyond its place in the bar: it fills
/// the Window menu with the open windows, and marks the Help menu.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Role {
    Plain,
    Windows,
    Help,
}

pub(super) struct Menu {
    pub(super) title: &'static str,
    pub(super) role: Role,
    pub(super) items: Vec<Item>,
}

/// An item reached by a Command chord AppKit itself matches.
fn keyed(title: impl Into<String>, command: MenuCommand, key: &'static str) -> Item {
    Item::Command { title: title.into(), command, shortcut: Shortcut::Key(key) }
}

/// An item reached by keys the app decodes, named in the shortcut column.
fn hinted(title: impl Into<String>, command: MenuCommand, hint: impl Into<String>) -> Item {
    Item::Command { title: title.into(), command, shortcut: Shortcut::Hint(hint.into()) }
}

/// An item reached by the keys `key` is bound to, which it names; one with
/// no key names none.
fn bound(keymap: &Keymap, title: impl Into<String>, command: MenuCommand, key: Key) -> Item {
    let shortcut = keymap.menu_hint(key).map_or(Shortcut::None, Shortcut::Hint);
    Item::Command { title: title.into(), command, shortcut }
}

fn system(title: &'static str, selector: &'static CStr, shortcut: Shortcut) -> Item {
    Item::System { title, selector, shortcut }
}

/// The nine message actions, for one scope. The sequence's first key is
/// the scope: `m` the selected message (or the marked messages, when any
/// are), `M` the whole view.
fn message_items(keymap: &Keymap, target: MarkTarget) -> Vec<Item> {
    let mark = |title, action, key| {
        let command = MenuCommand::Mark(target, action);
        match target {
            MarkTarget::Selected => bound(keymap, title, command, key),
            MarkTarget::View => view_item(keymap, title, command, key, ""),
        }
    };
    vec![
        mark(labels::MARK_READ, MarkAction::Read, Key::MarkRead),
        mark(labels::MARK_UNREAD, MarkAction::Unread, Key::MarkUnread),
        Item::Submenu { title: labels::FLAG.to_string(), items: flag_items(keymap, target) },
        mark(labels::TAG, MarkAction::Tag, Key::MarkTag),
        mark(labels::EDIT_TAGS, MarkAction::EditTags, Key::MarkEditTags),
        mark(labels::EDIT_NOTE, MarkAction::Note, Key::MarkNote),
        mark(labels::MOVE_TO_FOLDER, MarkAction::Move, Key::MarkMove),
        mark(labels::ARCHIVE, MarkAction::Archive, Key::MarkArchive),
        mark(labels::DELETE, MarkAction::Delete, Key::MarkDelete),
        mark(labels::SAVE_TO_FOLDER, MarkAction::Save, Key::MarkSave),
    ]
}

/// A mark action item reached through the view-wide prefix in place of
/// the one [`Keymap::menu_hint`] names, `rest` following its key.
fn view_item(keymap: &Keymap, title: &str, command: MenuCommand, key: Key, rest: &str) -> Item {
    let prefix = keymap.bindings().first(Key::MarkViewPrefix).map(|chord| chord.glyphs(false));
    let suffix = keymap.bindings().first(key).map(|chord| chord.glyphs(false));
    let shortcut = match (prefix, suffix) {
        (Some(prefix), Some(suffix)) => Shortcut::Hint(format!("{prefix} {suffix}{rest}")),
        _ => Shortcut::None,
    };
    Item::Command { title: title.to_string(), command, shortcut }
}

/// The flag submenu: the plain flag, then the nine numbered ones under the
/// names config gave them, then the one that takes a flag off. The digit
/// after the flag key is not configurable.
fn flag_items(keymap: &Keymap, target: MarkTarget) -> Vec<Item> {
    let item = |title: &str, color: Option<u8>| {
        let action = color.map_or(MarkAction::Flagged, MarkAction::FlagColor);
        let command = MenuCommand::Mark(target, action);
        let rest = color.map(|digit| format!(" {digit}")).unwrap_or_default();
        match target {
            MarkTarget::View => view_item(keymap, title, command, Key::MarkFlag, &rest),
            MarkTarget::Selected => {
                let shortcut = keymap
                    .menu_hint(Key::MarkFlag)
                    .map_or(Shortcut::None, |keys| Shortcut::Hint(format!("{keys}{rest}")));
                Item::Command { title: title.to_string(), command, shortcut }
            }
        }
    };
    let mut items = vec![item(labels::FLAG, None)];
    items.push(Item::Separator);
    items.extend(
        crate::flags::all()
            .into_iter()
            .enumerate()
            .map(|(slot, flag)| item(&flag.name, Some(slot as u8 + 1))),
    );
    items.push(Item::Separator);
    items.push(item(labels::REMOVE_FLAG, Some(0)));
    items
}

pub(super) fn spec(keymap: &Keymap) -> Vec<Menu> {
    let key = |title, command, key| bound(keymap, title, command, key);
    let mut message = message_items(keymap, MarkTarget::Selected);
    message.extend([
        Item::Separator,
        // Reading one message, not acting on a set, so it is offered for
        // the selected message only.
        key(
            labels::VIEW_SOURCE,
            MenuCommand::Mark(MarkTarget::Selected, MarkAction::Inspect),
            Key::MarkInspect,
        ),
        key(
            labels::VIEW_LINKS,
            MenuCommand::Mark(MarkTarget::Selected, MarkAction::Links),
            Key::MarkLinks,
        ),
        key(
            labels::TOGGLE_FORMAT,
            MenuCommand::Mark(MarkTarget::Selected, MarkAction::Format),
            Key::MarkFormat,
        ),
        Item::Separator,
        Item::Submenu {
            title: labels::ALL_IN_VIEW.to_string(),
            items: message_items(keymap, MarkTarget::View),
        },
        Item::Separator,
        key(labels::MARK_FOR_BATCH, MenuCommand::ToggleMark, Key::ToggleMark),
        key(labels::MARK_THREAD_FOR_BATCH, MenuCommand::ToggleThreadMark, Key::ToggleThreadMark),
        hinted(labels::UNMARK_ALL, MenuCommand::UnmarkAll, "⎋"),
        Item::Separator,
        key(labels::UNDO, MenuCommand::Undo, Key::Undo),
        key(labels::REDO, MenuCommand::Redo, Key::Redo),
    ]);
    vec![
        Menu {
            // macOS titles the first menu after the running binary and
            // ignores what is set here.
            title: labels::APP,
            role: Role::Plain,
            items: vec![
                key(labels::ABOUT_APP, MenuCommand::About, Key::HelpAbout),
                Item::Separator,
                keyed(labels::SETTINGS, MenuCommand::Settings, ","),
                key(labels::ADD_ACCOUNT, MenuCommand::AddAccount, Key::ConfigAccount),
                key(labels::RULES, MenuCommand::Rules, Key::ConfigRules),
                key(labels::DISPLAY_RULES, MenuCommand::DisplayRules, Key::ConfigDisplayRules),
                Item::Separator,
                system(labels::HIDE_APP, c"hide:", Shortcut::Key("h")),
                system(labels::SHOW_ALL, c"unhideAllApplications:", Shortcut::None),
                Item::Separator,
                keyed(labels::QUIT_APP, MenuCommand::Quit, "q"),
            ],
        },
        Menu {
            title: labels::FILE,
            role: Role::Plain,
            items: vec![
                key(labels::NEW_MESSAGE, MenuCommand::Compose, Key::NewMessage),
                key(labels::REPLY, MenuCommand::Reply(ReplyKind::Reply), Key::NewReply),
                key(labels::REPLY_ALL, MenuCommand::Reply(ReplyKind::ReplyAll), Key::NewReplyAll),
                key(labels::FORWARD, MenuCommand::Reply(ReplyKind::Forward), Key::NewForward),
                key(labels::EDIT_DRAFT, MenuCommand::EditDraft, Key::NewEdit),
                key(labels::DRAFT_AS_TEMPLATE, MenuCommand::DraftAsTemplate, Key::NewTemplate),
                Item::Separator,
                keyed(labels::CLOSE_WINDOW, MenuCommand::CloseWindow, "w"),
            ],
        },
        Menu { title: labels::MESSAGE, role: Role::Plain, items: message },
        Menu {
            title: labels::GO,
            role: Role::Plain,
            items: vec![
                key(labels::NEXT_MESSAGE, MenuCommand::Select(ListAction::NextRow), Key::NextMessage),
                key(labels::PREVIOUS_MESSAGE, MenuCommand::Select(ListAction::PrevRow), Key::PreviousMessage),
                key(labels::PAGE_FORWARD, MenuCommand::Select(ListAction::PageForward), Key::PageForward),
                key(labels::PAGE_BACK, MenuCommand::Select(ListAction::PageBack), Key::PageBack),
                key(labels::FIRST_MESSAGE, MenuCommand::Select(ListAction::FirstRow), Key::FirstMessage),
                key(labels::LAST_MESSAGE, MenuCommand::Select(ListAction::LastRow), Key::LastMessage),
                Item::Separator,
                key(
                    labels::NEXT_FOLDER_OR_TAG,
                    MenuCommand::Folder(FolderAction::Navigate(ListAction::NextRow)),
                    Key::NextFolder,
                ),
                key(
                    labels::PREVIOUS_FOLDER_OR_TAG,
                    MenuCommand::Folder(FolderAction::Navigate(ListAction::PrevRow)),
                    Key::PreviousFolder,
                ),
                key(labels::FOLD_FOLDER, MenuCommand::Folder(FolderAction::Fold), Key::FoldFolder),
                key(labels::UNFOLD_FOLDER, MenuCommand::Folder(FolderAction::Unfold), Key::UnfoldFolder),
                key(
                    labels::MOVE_FOLDER_DOWN,
                    MenuCommand::Folder(FolderAction::Move(ListAction::NextRow)),
                    Key::MoveFolderDown,
                ),
                key(
                    labels::MOVE_FOLDER_UP,
                    MenuCommand::Folder(FolderAction::Move(ListAction::PrevRow)),
                    Key::MoveFolderUp,
                ),
                Item::Separator,
                key(labels::GO_TO_FOLDER_OR_TAG, MenuCommand::GoTo, Key::GoTo),
                key(labels::SEARCH, MenuCommand::Search, Key::Search),
            ],
        },
        Menu {
            title: labels::VIEW,
            role: Role::Plain,
            items: vec![
                key(labels::THREADING, MenuCommand::Threading, Key::OptionThreading),
                Item::Separator,
                key(labels::SCROLL_MESSAGE_DOWN, MenuCommand::ScrollBody(ListAction::NextRow), Key::ScrollDown),
                key(labels::SCROLL_MESSAGE_UP, MenuCommand::ScrollBody(ListAction::PrevRow), Key::ScrollUp),
                Item::Separator,
                Item::Submenu {
                    title: labels::DEVELOPER.to_string(),
                    items: vec![
                        key(labels::DEBUG_MESSAGES, MenuCommand::Debug, Key::DeveloperDebug),
                        key(labels::MESSAGE_DETAILS, MenuCommand::MessageDetails, Key::DeveloperMessage),
                        key(labels::SLOW_QUERY_LOG, MenuCommand::SlowQueries, Key::DeveloperSlowQueries),
                        key(
                            labels::REBUILD_SEARCH_INDEX,
                            MenuCommand::RebuildSearchIndex,
                            Key::DeveloperRebuildSearchIndex,
                        ),
                    ],
                },
            ],
        },
        Menu {
            title: labels::WINDOW,
            role: Role::Windows,
            items: vec![
                system(labels::MINIMIZE, c"performMiniaturize:", Shortcut::Key("m")),
                system(labels::ZOOM, c"performZoom:", Shortcut::None),
            ],
        },
        Menu {
            title: labels::HELP,
            role: Role::Help,
            items: vec![
                key(labels::APP_HELP, MenuCommand::Help, Key::HelpBrowser),
                key(labels::KEYBOARD_SHORTCUTS, MenuCommand::Shortcuts, Key::HelpShortcuts),
            ],
        },
    ]
}

/// Every command in the bar, in menu order. A command's index here is the
/// tag its menu item carries: the AppKit callback has nothing but that
/// integer to say which item was picked.
fn commands() -> Vec<MenuCommand> {
    fn walk(items: &[Item], out: &mut Vec<MenuCommand>) {
        for item in items {
            match item {
                Item::Command { command, .. } => out.push(*command),
                Item::Submenu { items, .. } => walk(items, out),
                Item::System { .. } | Item::Separator => {}
            }
        }
    }
    let mut out = Vec::new();
    // Which keys the items name makes no difference to their order.
    for menu in spec(&Keymap::new(Default::default())) {
        walk(&menu.items, &mut out);
    }
    out
}

pub(super) fn tag_of(command: MenuCommand) -> isize {
    commands()
        .iter()
        .position(|candidate| *candidate == command)
        .expect("menu commands are tagged by their place in the bar") as isize
}

pub(super) fn from_tag(tag: isize) -> Option<MenuCommand> {
    commands().get(usize::try_from(tag).ok()?).copied()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    /// Collects every item in the bar, submenus included.
    fn all_items() -> Vec<Item> {
        all_items_for(&Keymap::default())
    }

    /// The same, for the keys `keymap` binds.
    fn all_items_for(keymap: &Keymap) -> Vec<Item> {
        fn walk(items: Vec<Item>, out: &mut Vec<Item>) {
            for item in items {
                if let Item::Submenu { items, .. } = item {
                    walk(items, out);
                } else {
                    out.push(item);
                }
            }
        }
        let mut out = Vec::new();
        for menu in spec(keymap) {
            walk(menu.items, &mut out);
        }
        out
    }

    #[test]
    fn a_command_survives_the_round_trip_through_its_item_tag() {
        for command in commands() {
            assert_eq!(from_tag(tag_of(command)), Some(command), "{command:?}");
        }
        assert_eq!(from_tag(-1), None);
        assert_eq!(from_tag(commands().len() as isize), None);
    }

    #[test]
    fn no_command_appears_in_two_places() {
        // Tags are places in the bar, so a repeated command would give two
        // items one tag — and the second would never be reachable.
        let mut seen = HashSet::new();
        for command in commands() {
            assert!(seen.insert(format!("{command:?}")), "{command:?} is in the bar twice");
        }
    }

    #[test]
    fn no_two_items_claim_the_same_keys() {
        let mut seen = HashSet::new();
        for item in all_items() {
            // Case matters: an uppercase equivalent is the Shift variant,
            // and `M r` is a different sequence from `m r`.
            let keys = match item.shortcut() {
                Shortcut::Key(key) => (*key).to_string(),
                Shortcut::Hint(hint) => hint.clone(),
                Shortcut::None => continue,
            };
            assert!(seen.insert(keys.clone()), "two items answer to {keys}");
        }
    }

    #[test]
    fn every_command_names_the_keys_that_reach_it() {
        for item in all_items() {
            let Item::Command { title, shortcut, .. } = &item else { continue };
            assert_ne!(*shortcut, Shortcut::None, "{title} shows no keys");
        }
    }

    #[test]
    fn only_command_chords_are_left_for_appkit_to_match() {
        // A bare key equivalent would be matched before winit sees the
        // press, swallowing that key everywhere — those go in the column.
        for item in all_items() {
            let Shortcut::Key(key) = item.shortcut() else { continue };
            let title = item.title().unwrap_or_default();
            assert_eq!(key.chars().count(), 1, "{title} keys are not one Command chord");
        }
    }

    #[test]
    fn every_scope_of_message_action_is_offered() {
        let commands = commands();
        for target in [MarkTarget::Selected, MarkTarget::View] {
            for action in [
                MarkAction::Read,
                MarkAction::Unread,
                MarkAction::Flagged,
                MarkAction::Tag,
                MarkAction::EditTags,
                MarkAction::Note,
                MarkAction::Move,
                MarkAction::Archive,
                MarkAction::Delete,
                MarkAction::Save,
            ] {
                assert!(
                    commands.contains(&MenuCommand::Mark(target, action)),
                    "{target:?} {action:?} has no menu item",
                );
            }
        }
    }

    #[test]
    fn the_bar_marks_one_window_menu_and_one_help_menu() {
        for role in [Role::Windows, Role::Help] {
            let count = spec(&Keymap::default()).iter().filter(|menu| menu.role == role).count();
            assert_eq!(count, 1, "{role:?}");
        }
    }

    #[test]
    fn an_item_names_the_keys_the_configuration_binds() {
        let config = crate::settings::config::Config::from_user_toml(
            "[keys]\nnext_message = \"Down\"\nundo = \"\"\n[keys.mark]\nread = \"x\"\n",
        )
        .unwrap();
        let items = all_items_for(&Keymap::from_config(&config));
        let shortcut_of = |wanted: MenuCommand| {
            items.iter().find_map(|item| match item {
                Item::Command { command, shortcut, .. } if *command == wanted => Some(shortcut),
                _ => None,
            })
        };
        assert_eq!(shortcut_of(MenuCommand::Select(ListAction::NextRow)), Some(&Shortcut::Hint("↓".into())));
        assert_eq!(shortcut_of(MenuCommand::Mark(MarkTarget::Selected, MarkAction::Read)), Some(&Shortcut::Hint("m x".into())));
        assert_eq!(shortcut_of(MenuCommand::Mark(MarkTarget::View, MarkAction::Read)), Some(&Shortcut::Hint("M x".into())));
        assert_eq!(shortcut_of(MenuCommand::Undo), Some(&Shortcut::None));
    }
}
