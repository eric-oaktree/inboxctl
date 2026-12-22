//! Every English word inboxctl shows a reader, in one file.
//!
//! One file, so the whole voice of the program can be read and changed
//! in one sitting without hunting through the code that draws it.
//!
//! Fixed text is a `const`. Text with something interpolated into it is a
//! function returning `String`, because `format!` takes a literal.
//!
//! What is deliberately NOT here, because it is not copy:
//!
//! - Wire protocol (IMAP, SMTP, POP3, JMAP verbs and capability URNs),
//!   SQL, MIME header names, and the command strings sent to Kakoune and
//!   Neovim. Grammar another program parses.
//! - Keys, file names, environment variables, folder paths and the answer
//!   keys dialogs match on.
//! - `docs/*.md`, which the help browser compiles in. Already one place,
//!   and already prose a reader edits directly.
//! - `crate::gui::platform::ACCEL`, which names this platform's modifier
//!   key and belongs with the platform code by the rule in AGENTS.md.
//! - What a module under `src/shared/` says: a rules parse error. Those modules are copied whole into other
//!   programs, so their text travels with them.

/// `1 message`, `2 messages`: a count with its noun agreeing, so no
/// label writes `message(s)`. Takes any integer the callers hold.
pub fn count(n: impl std::fmt::Display, one: &str, many: &str) -> String {
    let n = n.to_string();
    let noun = if n == "1" { one } else { many };
    format!("{n} {noun}")
}

/// The help browser and the Shortcuts window.
pub mod help {

    /// The key list, in the column-aligned form the Shortcuts window
    /// shows. A block is a section: its first line is the section's name
    /// and the rest are `keys`, two or more spaces, then what they do. A
    /// row's description continues on any following line that starts
    /// with spaces.
    ///
    /// `{accel}` is the modifier the operating system takes its own
    /// chords under: Command on macOS, Control elsewhere. A command's
    /// path in `[keys]` in braces (`{mark.read}`) is every sequence bound
    /// to it. The Shortcuts window fills both in, and leaves out a row
    /// whose keys name a command with no key.
    pub const SHORTCUTS: &str = "Navigation\n\
{next_folder}  Next folder or tag\n\
{previous_folder}  Previous folder or tag\n\
{fold_folder}  Fold selected folder\n\
{unfold_folder}  Unfold selected folder\n\
{move_folder_down}  Move selected folder down\n\
{move_folder_up}  Move selected folder up\n\
{go_to}  Go to folder or tag\n\
{next_message}  Next message\n\
{previous_message}  Previous message\n\
Arrows  Stand in for h, j, k and l, with any modifier\n\
{page_forward}, PgDn  Page forward in message list\n\
{page_back}, PgUp  Page back in message list\n\
{last_message}  Last message\n\
{first_message}  First message\n\
{scroll_down}  Scroll message down\n\
{scroll_up}  Scroll message up\n\
{search_line}  Search\n\
{search.subject}  Search for the selected message's subject\n\
{search.from}  Search for its sender\n\
{search.date}  Search for the day it is dated\n\
{search.thread}  Search for its conversation\n\
{search.contact}  Search for every message to or from its sender\n\
{search.narrow_prefix} ...  The same searches, added to the one the list is showing\n\
\n\
Folders\n\
{folder.new}  New folder on the selected account\n\
{folder.rename}  Rename the selected folder\n\
{folder.delete}  Delete the folder and its mail\n\
{folder.hide}  Hide the selected folder, or put a hidden one back; it\n\
                still synchronizes, and its mail still answers a search\n\
{folder.ignore}  Ignore the selected folder, or synchronize it again;\n\
                nothing of an ignored folder is fetched, and its mail\n\
                leaves the store on the next pass\n\
{folder.show_hidden}  Draw the hidden folders, or stop\n\
\n\
Message actions\n\
{toggle_mark}  Mark/unmark selected message and move on\n\
{toggle_thread_mark}  Mark/unmark the selected conversation and move past it\n\
Esc             Unmark all messages\n\
{mark.read}  Mark read\n\
{mark.unread}  Mark unread\n\
{mark.flag}  Flag\n\
{mark.flag} 1-9  Set the flag to a numbered color\n\
{mark.flag} 0  Remove the flag\n\
{mark.tag}  Tag, or type a new one\n\
{mark.edit_tags}  Edit tags (-name removes one)\n\
{mark.note}  Add or edit a note; an empty note removes it\n\
{mark.move}  Move to a folder\n\
{mark.delete}  Delete (move to trash)\n\
{mark.archive}  Archive\n\
{mark.save}  Save the messages and their attachments to folders\n\
{mark.source}  Show or hide the source\n\
{mark.links}  Show the links\n\
{mark.format}  Switch between the text and HTML parts\n\
1-9             Open the numbered link, while the links are shown\n\
1-9             Press the numbered button on the open message\n\
{actions.prefix} 1-9  The same\n\
                Buttons come from the `action` rules in `{config.display_rules}`\n\
{mark.prefix} ...  Act on the messages marked with Space, if any\n\
{mark.mark_all_prefix} ...  The same actions for every visible message\n\
{undo}, {accel}-Z  Undo the last message action and show where it was made\n\
{redo}, {accel}-Shift-Z  Redo the last undone message action\n\
\n\
View options\n\
{options.threading}  Threading\n\
\n\
Configuration\n\
{config.account}  Add an account in the Connection Wizard\n\
{config.settings}  config.toml ({accel}-, does the same); its [keys]\n\
                section sets every key in this list above the Esc rows\n\
{config.rules}  Rules\n\
{config.display_rules}  Display rules (change how From and Subject look)\n\
{config.address_lists}  Address lists the rules name\n\
{config.mcp}  MCP passphrases: the mail an agent can read\n\
                Each opens over the message pane, unless `editor` names\n\
                one of your own\n\
{accel}-S       Save and apply\n\
Esc             Close the editor\n\
\n\
Connection Wizard\n\
Tab/Shift-Tab   Move between the rows and the buttons of the step\n\
Up/Down         The same, and move through the list of accounts\n\
Enter, Space    Open the row's menu; open the provider's password page\n\
                from the link; press the button; otherwise take the step\n\
Left/Right      Choose the next or previous option without opening the\n\
                menu; move between the buttons\n\
j/k, Ctrl-N/P   Move through an open menu\n\
Esc             Close an open menu, then go back a step, then close the\n\
                wizard\n\
\n\
Color picker\n\
Click a color   Open the picker over a #rrggbb (configuration editors)\n\
Tab/Shift-Tab   Move between palette, square, hue strip and buttons\n\
Arrows          Move within the focused one; Shift takes a coarser step\n\
0-9 a-f         Type a hex value\n\
\n\
Windows\n\
{new.message}  New message\n\
{new.reply}  Reply to the open message\n\
{new.reply_all}  Reply to everyone it reached\n\
{new.forward}  Forward it, attachments included\n\
{new.edit}  Reopen the open draft in a composer\n\
{new.template}  Use the open draft as a template, or send a sent message again\n\
{stash_draft}  Set aside the message you're writing in the pane; press\n\
                again to bring it back\n\
{developer.debug}  Debug messages\n\
{developer.message}  Message details: IDs, folders, thread, rules, identity\n\
{help.help}  Help\n\
{help.shortcuts}  Shortcuts\n\
{help.about}  About: version, license, third-party licenses\n\
{help.bug_report}  Report a bug\n\
{accel}-W       Close the window (Help, Shortcuts, About, Debug);\n\
                a composer asks what to do with the message first\n\
Esc             Close About\n\
Page Down/Up    Page the text (Help, Shortcuts, Debug, editors)\n\
{accel}-A       Select all (message text, Help, editors)\n\
{accel}-C       Copy selection (message text, editors)\n\
\n\
Text fields and editors\n\
Ctrl-A/E        Start/end of the line\n\
Ctrl-B/F        Back/forward one character\n\
Ctrl-P/N        Previous/next line\n\
Alt-B/F         Back/forward one word\n\
Alt-</>         Start/end of the text\n\
Alt-V           Page up\n\
Ctrl-H          Delete the character before the cursor\n\
Ctrl-D          Delete the character under it\n\
Ctrl-W          Cut the selection, or the word before the cursor\n\
Alt-Backspace   Cut the word before the cursor\n\
Ctrl-U          Cut back to the start of the line\n\
Ctrl-K          Cut to the end of the line\n\
Ctrl-Y          Paste the last cut or copy\n\
Alt-W           Copy the selection\n\
{accel}-C       Copy\n\
{accel}-X       Cut\n\
{accel}-V       Paste\n\
{accel}-Z, Ctrl-/  Undo\n\
{accel}-Shift-Z Redo\n\
Ctrl-Enter      In search: run the query and copy it\n\
Tab             In search, in the MCP Send folder: move to Send Drafts\n\
                and back; Enter presses it\n\
\n\
Help and Shortcuts\n\
{accel}-F       Search what the window is showing\n\
Enter           Go to the next match; Shift-Enter goes to the previous one\n\
Esc             Close the search, then close the window\n\
Ctrl-J/K        Next/previous row of the sidebar: the open topic's\n\
                sections, then the topic under them\n\
j/k             Scroll the topic down/up\n\
Ctrl-V/Alt-V    Page the topic forward/back\n\
Home/End        Start/end of the topic\n\
\n\
New message\n\
Tab/Shift-Tab   Next/previous field (From, To, Subject, headers,\n\
                attached files, \"Add attachment\", body, Send row)\n\
Ctrl-N/P        Next/previous row, stopping at the first and the last —\n\
                in the body, next/previous line, except that Ctrl-P on\n\
                its first line goes back to the form and Ctrl-N on its\n\
                last line down to the Send row\n\
Enter           On \"Header\": pick Cc, Bcc, Reply-To — or Custom,\n\
                then type the header's name\n\
Enter           Press \"Add attachment\", \"Save draft to:\" or Send;\n\
                Send asks first unless confirm_send is off\n\
Enter/Backspace/Delete  On an attached file: remove it from the message\n\
{accel}-V       In the body: attach the picture on the clipboard and\n\
                link it in the text as Markdown\n\
{accel}-W       Ask whether to save the draft or discard the message;\n\
                press again while asked to close the window; an empty\n\
                form, or any form when confirm_discard is off, closes\n\
                without asking\n\
{accel}-W/Esc   The same for a composer in the message pane; the main\n\
                window's {accel}-W doesn't close it\n\
Backspace       In an empty header: remove the row\n\
Tab/Enter       Use the selected address in To, Cc, Bcc or Reply-To\n\
Ctrl-N/P        Move through the suggested addresses\n\
Esc             Hide the suggested addresses\n";

    /// The topic list down the left of the help browser, in order.
    pub const TOPIC_BASICS: &str = "Basics";
    pub const TOPIC_SHORTCUTS: &str = "Shortcuts";
    pub const TOPIC_MESSAGE_RULES: &str = "Message rules";
    pub const TOPIC_DISPLAY_RULES: &str = "Display rules";
    pub const TOPIC_CONFIGURATION: &str = "Configuration";
    pub const TOPIC_EDITOR: &str = "Editor";
    pub const TOPIC_MCP: &str = "MCP server";

    /// The heading the Shortcuts topic is rendered under.
    pub const SHORTCUTS_HEADING: &str = "# Keyboard shortcuts\n";

    /// The right end of a documentation window's title bar, named for this
    /// keyboard.
    pub fn search_hint(accel: &str) -> String {
        format!("Search: {accel}-F")
    }
}

/// The About window: what this copy is and the licenses it carries.
pub mod about {
    pub const TOPIC_ABOUT: &str = "About";
    pub const TOPIC_LICENSE: &str = "License";
    pub const TOPIC_THIRD_PARTY: &str = "Third-party licenses";

    /// The author.
    pub const AUTHOR: &str = "Przemys\u{0142}aw Alexander Kami\u{0144}ski (xlii, exlee)";

    pub const SECTION_LICENSES: &str = "## Licenses\n\n";
    pub const LICENSE_INDEX: &str =
        "- [inboxctl license](license.md)\n- [Third-party licenses](third-party-licenses.md)\n";

    pub fn heading(version: impl std::fmt::Display) -> String {
        format!("# inboxctl {version}\n\n")
    }

    pub fn by_line(author: &str) -> String {
        format!("By {author}.\n\n")
    }

    pub fn links(site: &str, author_url: &str) -> String {
        format!("<{site}>, <{author_url}>\n\n")
    }
}

/// The macOS menu bar. Item titles only — the key sequence beside a title
/// is the keymap, and stays with the menu that binds it.
pub mod menu {
    pub const APP: &str = "inboxctl";
    pub const ABOUT_APP: &str = "About inboxctl";
    pub const SETTINGS: &str = "Settings\u{2026}";
    pub const ADD_ACCOUNT: &str = "Add Account\u{2026}";
    pub const RULES: &str = "Rules\u{2026}";
    pub const DISPLAY_RULES: &str = "Display Rules\u{2026}";
    pub const HIDE_APP: &str = "Hide inboxctl";
    pub const SHOW_ALL: &str = "Show All";
    pub const QUIT_APP: &str = "Quit inboxctl";

    pub const FILE: &str = "File";
    pub const NEW_MESSAGE: &str = "New Message";
    pub const REPLY: &str = "Reply";
    pub const REPLY_ALL: &str = "Reply All";
    pub const FORWARD: &str = "Forward";
    pub const EDIT_DRAFT: &str = "Edit Draft";
    pub const DRAFT_AS_TEMPLATE: &str = "Use as Template";
    pub const CLOSE_WINDOW: &str = "Close Window";

    pub const MESSAGE: &str = "Message";
    pub const MARK_READ: &str = "Mark Read";
    pub const MARK_UNREAD: &str = "Mark Unread";
    pub const FLAG: &str = "Flag";
    pub const REMOVE_FLAG: &str = "Remove Flag";
    pub const TAG: &str = "Tag\u{2026}";
    pub const EDIT_TAGS: &str = "Edit Tags\u{2026}";
    pub const EDIT_NOTE: &str = "Edit Note\u{2026}";
    pub const MOVE_TO_FOLDER: &str = "Move to Folder\u{2026}";
    pub const ARCHIVE: &str = "Archive";
    pub const DELETE: &str = "Delete";
    pub const SAVE_TO_FOLDER: &str = "Save to Folder\u{2026}";
    pub const VIEW_SOURCE: &str = "View Source";
    pub const VIEW_LINKS: &str = "View Links";
    pub const TOGGLE_FORMAT: &str = "Switch Text/HTML";
    pub const ALL_IN_VIEW: &str = "All in View";
    pub const MARK_FOR_BATCH: &str = "Mark for Batch Actions";
    pub const MARK_THREAD_FOR_BATCH: &str = "Mark Conversation for Batch Actions";
    pub const UNMARK_ALL: &str = "Unmark All";
    pub const UNDO: &str = "Undo";
    pub const REDO: &str = "Redo";

    pub const GO: &str = "Go";
    pub const NEXT_MESSAGE: &str = "Next Message";
    pub const PREVIOUS_MESSAGE: &str = "Previous Message";
    pub const PAGE_FORWARD: &str = "Page Forward";
    pub const PAGE_BACK: &str = "Page Back";
    pub const FIRST_MESSAGE: &str = "First Message";
    pub const LAST_MESSAGE: &str = "Last Message";
    pub const NEXT_FOLDER_OR_TAG: &str = "Next Folder or Tag";
    pub const PREVIOUS_FOLDER_OR_TAG: &str = "Previous Folder or Tag";
    pub const FOLD_FOLDER: &str = "Fold Folder";
    pub const UNFOLD_FOLDER: &str = "Unfold Folder";
    pub const MOVE_FOLDER_DOWN: &str = "Move Folder Down";
    pub const MOVE_FOLDER_UP: &str = "Move Folder Up";
    pub const GO_TO_FOLDER_OR_TAG: &str = "Go to Folder or Tag\u{2026}";
    pub const SEARCH: &str = "Search\u{2026}";

    pub const VIEW: &str = "View";
    pub const THREADING: &str = "Threading";
    pub const SCROLL_MESSAGE_DOWN: &str = "Scroll Message Down";
    pub const SCROLL_MESSAGE_UP: &str = "Scroll Message Up";
    pub const DEVELOPER: &str = "Developer";
    pub const DEBUG_MESSAGES: &str = "Debug Messages\u{2026}";
    pub const MESSAGE_DETAILS: &str = "Message Details";
    pub const SLOW_QUERY_LOG: &str = "Slow Query Log\u{2026}";
    pub const REBUILD_SEARCH_INDEX: &str = "Rebuild Search Index";

    pub const WINDOW: &str = "Window";
    pub const MINIMIZE: &str = "Minimize";
    pub const ZOOM: &str = "Zoom";

    pub const HELP: &str = "Help";
    pub const APP_HELP: &str = "inboxctl Help";
    pub const KEYBOARD_SHORTCUTS: &str = "Keyboard Shortcuts";
}

/// The composer: its form rows, its Send row and the questions it asks.
pub mod compose {
    pub const FIELD_FROM: &str = "From";
    pub const FIELD_TO: &str = "To";
    pub const FIELD_SUBJECT: &str = "Subject";

    /// The header row's picker. These double as the header names written
    /// into the message, so the spelling is RFC 5322's.
    pub const HEADER_CHOICE_CUSTOM: &str = "Custom";

    pub const SAVE_DRAFT_LABEL: &str = "Save draft to:";
    pub const SAVE_DRAFT_ANSWER: &str = "Save draft";
    pub const ADD_ATTACHMENT_LABEL: &str = "Add attachment";
    pub const SEND_LABEL: &str = "Send";
    pub const SENDING_LABEL: &str = "Sending\u{2026}";
    pub const ATTACHMENTS_LABEL: &str = "Attachments";
    pub const DISCARD_ANSWER: &str = "Discard";
    pub const CANCEL_ANSWER: &str = "Cancel";

    pub const CONFIRM_SEND: &str = "Send this message?";
    pub const CONFIRM_CLOSE: &str = "Save this message as a draft before closing?";

    pub const HTML_PREVIEW_NEEDS_WEBKIT: &str = "HTML preview isn't available on this system";

    /// The row that shows while the body reads as Markdown: what it goes
    /// out as.
    pub const FORMAT_LABEL: &str = "Send as";
    pub const FORMAT_HTML: &str = "HTML";
    pub const FORMAT_TEXT: &str = "Text";

    pub fn send_failed(reason: &str) -> String {
        reason.to_string()
    }

    pub fn draft_save_failed(reason: &str) -> String {
        reason.to_string()
    }

    /// What a pasted picture is named in the body.
    pub fn pasted_name(ordinal: usize, extension: &str) -> String {
        format!("pasted-{ordinal}.{extension}")
    }
}

/// The main window: its titles, its editors, the questions it asks and the
/// key hints along the foot of the message list.
pub mod gui {
    /// Over the folder panel `m S` opens first: where the messages go.
    pub const SAVE_MESSAGES_TO: &str = "Save the messages to this folder";
    /// Over the folder panel `m S` opens second: where their files go.
    pub const SAVE_ATTACHMENTS_TO: &str = "Save the attachments to this folder";

    /// What the message list calls the unscoped view, which no folder or
    /// query name fits.
    pub const RECENT_TITLE: &str = "\u{221e}";

    pub const SIDEBAR_NO_FOLDERS: &str = "No folders. Run classify to create them.";
    pub const SIDEBAR_NO_TAGS: &str = "No tags. Run classify to add them.";

    pub const WINDOW_NEW_MESSAGE: &str = "inboxctl New Message";
    /// The pill in the window's corner while a message is set aside.
    pub const MESSAGE_STASHED: &str = "Message set aside";
    pub const WINDOW_SHORTCUTS: &str = "inboxctl Shortcuts";
    pub const WINDOW_HELP: &str = "inboxctl Help";
    pub const WINDOW_ABOUT: &str = "About inboxctl";
    pub const WINDOW_DEBUG: &str = "inboxctl Debug";
    pub const PANE_SHORTCUTS: &str = "Shortcuts";
    pub const PANE_DEBUG: &str = "Debug";
    pub const WINDOW_SLOW_QUERIES: &str = "inboxctl Slow Query Log";
    pub const PANE_SLOW_QUERIES: &str = "Slow queries";

    /// What a failed save calls each file in the editor's header.
    pub const EDITOR_LABEL_RULES: &str = "Rules";
    pub const EDITOR_LABEL_DISPLAY_RULES: &str = "Display rules";
    pub const EDITOR_LABEL_SETTINGS: &str = "Settings";
    pub const EDITOR_NAME_RULES: &str = "rules";
    pub const EDITOR_NAME_DISPLAY_RULES: &str = "display rules";
    pub const EDITOR_NAME_SETTINGS: &str = "settings";
    pub const EDITOR_LABEL_PASSPHRASES: &str = "MCP passphrases";
    pub const EDITOR_NAME_PASSPHRASES: &str = "MCP passphrases";

    pub fn editor_label_address_list(name: &str) -> String {
        format!("Address list {name}")
    }

    pub fn editor_name_address_list(name: &str) -> String {
        format!("address list {name}")
    }

    /// The first line an editor header falls back to when a parser's
    /// complaint has no line of its own.
    pub const PARSE_ERROR: &str = "The file can't be read";

    /// The editor header after a save that would not parse: what the file
    /// is, what became of the text, and the parser's first line.
    pub const FATE_SAVED: &str = "saved";
    pub const FATE_NOT_SAVED: &str = "not saved";

    pub fn invalid_header(label: &str, fate: &str, first_line: &str) -> String {
        format!("Error in {label} ({fate}): {first_line}")
    }

    pub fn not_a_usable_regex(line: usize) -> String {
        format!("Line {line}: not a valid regular expression")
    }

    /// The badge at the right end of an editor's header: what saving does,
    /// which for everything but the Rules file is also to apply it.
    pub const EMACS_SAVES: &str = "Ctrl-X Ctrl-S saves";
    pub const EMACS_SAVES_AND_APPLIES: &str = "Ctrl-X Ctrl-S saves and applies";

    pub fn saves(key: &str) -> String {
        format!("{key} saves")
    }

    pub fn saves_and_applies(key: &str) -> String {
        format!("{key} saves and applies")
    }

    /// The folder pane's prompts and its one destructive question.
    pub const PROMPT_NEW_FOLDER: &str = "New folder";
    pub const PROMPT_RENAME_FOLDER: &str = "Rename folder";
    pub const ANSWER_DELETE_FOLDER: &str = "Delete";
    pub const ANSWER_KEEP_FOLDER: &str = "Keep";
    pub const PROMPT_ADD_TAG: &str = "Add tag";
    pub const PROMPT_NOTE: &str = "Note";

    pub fn delete_folder_question(path: &str, stored: u64) -> String {
        format!("Delete {path} and its {}?", super::count(stored, "message", "messages"))
    }

    pub const NO_ADDRESS_LISTS: &str =
        "No address lists. To create one, name it in a rule as addresslist:<NAME>.";
    pub const ANSWER_CLOSE: &str = "Close";

    /// Said when a file this window has open is rewritten underneath it.
    /// `accel` is the platform's modifier key.
    pub fn rules_changed_on_disk(accel: &str) -> String {
        format!("The rules file changed on disk. Your unsaved edits are still open; {accel}-S replaces the file with them.")
    }

    pub fn display_rules_changed_on_disk(accel: &str) -> String {
        format!("The display rules file changed on disk. Your unsaved edits are still open; {accel}-S replaces the file with them.")
    }

    pub fn settings_changed_on_disk(accel: &str) -> String {
        format!("The settings file changed on disk. Your unsaved edits are still open; {accel}-S replaces the file with them.")
    }

    /// Seed for a first-time Display Rules editor.
    pub const DISPLAY_RULES_TEMPLATE: &str = "\
# Display rules restyle how a message is shown.\n\
#   <query> -> <action>[, <action>]...\n\
# Help (? ?) lists every action under Display rules.\n\
#   from:nintendo and tag:store -> color red, suffix:msg \u{1f4b8}\n\
";

    /// Seed for a first-time Rules editor.
    pub const RULES_TEMPLATE: &str = "\
# Rules act on the messages their query matches, over the whole store.\n\
#   <query> -> <action>[, <action>]...\n\
# Help (? ?) lists every action under Message rules.\n\
#   from:notifications@github.com -> file GitHub, mark read\n\
";

    /// What the composer refuses to send, and why.
    pub const FROM_NEEDS_AN_ADDRESS: &str = "Enter an email address in From.";
    pub const FORWARDED_ATTACHMENTS_UNSUPPORTED: &str =
        "Forwarded attachments can't be sent yet. Remove them, or save them and attach the files.";

    pub fn no_account_sends_as(sender: impl std::fmt::Display) -> String {
        format!("No enabled account sends as {sender}.")
    }

    pub fn account_has_no_smtp(account: &str, protocol: impl std::fmt::Debug) -> String {
        format!("Account {account} uses {protocol:?} for outgoing mail. Select SMTP.")
    }

    /// The Connection Wizard's probe step.
    pub const TESTING_CONNECTIONS: &str = "Testing connections\u{2026}";

    /// The button that closes a message box.
    pub const ANSWER_OK: &str = "OK";

    /// The message box when an `inboxctl://` link names mail the store
    /// does not hold, or cannot be followed.
    pub const LINK_MESSAGE_NOT_FOUND: &str = "Can't find the message. Sync the account, then open the link again.";
    pub fn link_account_not_found(account: &str) -> String {
        format!("Can't find an account named {account}. Check the link, or add the account in Settings.")
    }
    pub fn link_not_opened(error: impl std::fmt::Display) -> String {
        format!("Can't open the link: {error}")
    }

    /// What went wrong on the way to showing a message.
    pub fn message_unreadable(error: impl std::fmt::Display) -> String {
        format!("Can't read the message: {error}")
    }

    pub fn command_unrunnable(command: &str, error: impl std::fmt::Display) -> String {
        format!("Can't run `{command}`: {error}")
    }

    pub fn no_actions_directory(error: impl std::fmt::Display) -> String {
        format!("Can't find the actions folder: {error}")
    }

    pub fn editor_failed(program: &str, error: impl std::fmt::Display) -> String {
        format!("{program}: {error}")
    }

    /// Reasons an action cannot go ahead, reported where the reader is.
    pub const INVALID_FOLDER_SELECTION: &str = "Select a folder, then try again.";
    pub const INVALID_MOVE_SELECTION: &str = "Select a folder to move to, then try again.";
    pub const ACCOUNT_NOT_CONFIGURED: &str = "The selected account isn't in the settings. Add it with the Connection Wizard.";
    pub const ACCOUNT_MISSING_AFTER_WRITE: &str =
        "The account wasn't saved to the settings file. Try again.";
    pub const ACCOUNT_NO_LONGER_IN_SETTINGS: &str =
        "The account is no longer in the settings file.";

    pub fn no_trash_folder(account: &str) -> String {
        format!("Can't find a trash folder for {account}.")
    }

    pub fn no_archive_folder(account: &str) -> String {
        format!("Can't find an archive folder for {account}.")
    }

    pub fn cannot_apply_edit(name: &str, error: impl std::fmt::Display) -> String {
        format!("Can't apply the edited {name}: {error}")
    }

    pub const ON: &str = "on";
    pub const OFF: &str = "off";

    pub fn hint_buttons(offered: &str) -> String {
        format!("Buttons:  {offered}")
    }

    pub fn hint_button(index: usize, label: &str) -> String {
        format!("{index} {label}")
    }
}

/// The `[keys]` section of `config.toml`: what the bar along the foot of
/// the message list names each command, and what is wrong with a binding.
pub mod keys {
    use crate::settings::keybindings::Command;

    /// The word the bar along the foot of the message list names a
    /// command by, after the key that reaches it. `None` for the commands
    /// the bar never offers: the ones reached without a prefix.
    pub fn hint(command: Command) -> Option<&'static str> {
        use Command::*;
        Some(match command {
            MarkRead => "read",
            MarkUnread => "unread",
            MarkFlag => "flag",
            MarkTag => "tag",
            MarkEditTags => "edit tags",
            MarkNote => "note",
            MarkMove => "move",
            MarkArchive => "archive",
            MarkDelete => "delete",
            MarkSave => "save",
            MarkInspect => "source",
            MarkLinks => "links",
            MarkFormat => "text/HTML",
            OptionThreading => "threading",
            OptionDeveloper => "developer",
            DeveloperDebug => "debug",
            DeveloperMessage => "message details",
            DeveloperSlowQueries => "slow query log",
            DeveloperRebuildSearchIndex => "rebuild search index",
            FoldToggle => "toggle",
            FoldClose => "close",
            FoldOpen => "open",
            FoldReduce => "open a level",
            FoldMore => "close a level",
            HelpBrowser => "help",
            HelpShortcuts => "shortcuts",
            HelpAbout => "about",
            HelpBugReport => "bug report",
            ConfigSettings => "config.toml",
            ConfigRules => "rules",
            ConfigDisplayRules => "display rules",
            ConfigAddressLists => "address lists",
            ConfigAccount => "add account",
            ConfigPassphrases => "MCP passphrases",
            FolderNew => "new",
            FolderRename => "rename",
            FolderDelete => "delete",
            FolderHide => "hide",
            FolderIgnore => "ignore",
            FolderShowHidden => "show hidden",
            NewMessage => "message",
            NewReply => "reply",
            NewReplyAll => "reply all",
            NewForward => "forward",
            NewEdit => "edit draft",
            NewTemplate => "use as template",
            SearchSubject => "subject",
            SearchFrom => "sender",
            SearchDate => "day",
            SearchThread => "thread",
            SearchContact => "contact",
            _ => return None,
        })
    }

    /// What the bar says before the keys it offers.
    pub const TITLE_MARK: &str = "Message";
    pub const TITLE_MARK_VIEW: &str = "Every message shown";
    pub const TITLE_OPTIONS: &str = "Options";
    pub const TITLE_DEVELOPER: &str = "Developer";
    pub const TITLE_FOLD: &str = "Fold";
    pub const TITLE_HELP: &str = "Help";
    pub const TITLE_CONFIGURE: &str = "Configure";
    pub const TITLE_FOLDER: &str = "Folder";
    pub const TITLE_NEW: &str = "New";
    pub const TITLE_SEARCH: &str = "Search for";
    pub const TITLE_SEARCH_NARROW: &str = "Add to the search";

    /// The bar: a title, then each key and what it does.
    pub fn hint_line(title: &str, offered: &[String]) -> String {
        format!("{title}:  {}", offered.join("    "))
    }

    pub fn hint_entry(keys: &str, name: &str) -> String {
        format!("{keys} {name}")
    }

    /// A setting the bar shows the state of, beside its name.
    pub fn hint_state(name: &str, state: &str) -> String {
        format!("{name} ({state})")
    }

    /// Where the key list names a command that has no key.
    pub const UNBOUND: &str = "(no key)";

    pub const NOT_A_STRING: &str = "expected one key written as a string, such as \"Ctrl-F\", or \"\" for none";

    pub fn no_key(written: &str) -> String {
        format!("{written:?} names no key")
    }

    pub fn unknown_key(written: &str) -> String {
        format!("{written:?} is not a key; write one character, or Space, Esc, Enter, Tab, Backspace, Delete, Home, End, PageUp, PageDown, Up, Down, Left or Right")
    }

    pub fn accel_with_ctrl_or_cmd(written: &str) -> String {
        format!("{written:?}: Accel stands for Cmd or Ctrl, so it is written without them")
    }

    pub fn shift_on_uncased(written: &str, character: char) -> String {
        format!("{written:?}: {character:?} is bound as the character it types, whatever Shift took to type it; leave Shift out")
    }

    pub fn clash(keys: &str, other: &str) -> String {
        format!("{keys} is already the key for {other}")
    }

    pub fn unknown_command(name: &str) -> String {
        format!("{name:?} isn't a command that can have a key")
    }
}

/// The MCP Send folder and its button.
pub mod mcp_send {
    pub const SEND_DRAFTS: &str = "Send Drafts";
    pub const NOT_READABLE: &str = "The draft can't be read.";

    /// The message box after drafts that could not be sent: the first one,
    /// and how many more there are.
    pub fn not_sent(subject: &str, reason: &str, others: usize) -> String {
        match others {
            0 => format!("Can't send {subject:?}. {reason}"),
            _ => format!("Can't send {subject:?} and {}. {reason}", super::count(others, "other", "others")),
        }
    }

    pub fn not_queued(reason: impl std::fmt::Display) -> String {
        format!("Can't send the drafts: {reason}")
    }
}

/// The Connection Wizard.
pub mod outbox {
    pub fn no_enabled_account(account: impl std::fmt::Display) -> String {
        format!("No enabled account is named {account}.")
    }
}

pub mod wizard {
    pub const TITLE: &str = "Connection Wizard";
    pub const PICK_STEP: &str = "Accounts";
    pub const NEW_ACCOUNT: &str = "New account";

    pub const STEP_ACCOUNT: &str = "Account";
    pub const STEP_INCOMING: &str = "Incoming mail";
    pub const STEP_OUTGOING: &str = "Outgoing mail";
    pub const STEP_REVIEW: &str = "Review";

    /// The reading protocols and transport security as the rows draw them.
    /// The value each is written into the file as lives beside it in the
    /// wizard, and is configuration rather than copy.
    pub const PROTOCOL_IMAP: &str = "IMAP";
    pub const PROTOCOL_JMAP: &str = "JMAP";
    pub const PROTOCOL_POP3: &str = "POP3";
    pub const SECURITY_TLS: &str = "TLS";
    pub const SECURITY_STARTTLS: &str = "STARTTLS";
    pub const SECURITY_NONE: &str = "None";
    pub const OTHER_PROVIDER: &str = "Other";

    pub const ROW_EMAIL_ADDRESS: &str = "Email address";
    pub const ROW_PROVIDER: &str = "Provider";
    pub const ROW_NAME: &str = "Name";
    pub const ROW_PROTOCOL: &str = "Protocol";
    pub const ROW_SERVER: &str = "Server";
    pub const ROW_PORT: &str = "Port";
    pub const ROW_SECURITY: &str = "Security";
    pub const ROW_USERNAME: &str = "Username";
    pub const ROW_PASSWORD: &str = "Password";
    pub const ROW_INCOMING: &str = "Incoming";
    pub const ROW_OUTGOING: &str = "Outgoing";

    pub const BUTTON_CANCEL: &str = "Cancel";
    pub const BUTTON_BACK: &str = "Back";
    pub const BUTTON_CONTINUE: &str = "Continue";
    pub const BUTTON_SAVE: &str = "Save";
    pub const BUTTON_TEST: &str = "Test";
    pub const BUTTON_TESTING: &str = "Testing\u{2026}";

    pub const LOOKING_UP: &str = "Looking up server settings\u{2026}";

    pub const REFUSE_ADDRESS: &str = "Enter an email address";
    pub const REFUSE_HOST: &str = "Enter the server hostname";
    pub const REFUSE_PORT: &str = "Enter a port number from 1 to 65535";

    pub fn step_progress(step: usize, of: usize, title: &str) -> String {
        format!("Step {step} of {of}: {title}")
    }

    pub fn settings_from(source: impl std::fmt::Display) -> String {
        format!("Server settings: {source}")
    }

    pub fn server_summary(protocol: &str, host: &str, port: &str, security: &str) -> String {
        format!("{protocol} {host}:{port} {security}")
    }
}

/// The message pane: the header block, the attachment row and what stands
/// in for a message that is not there.
pub mod body {
    pub const ATTACHMENTS: &str = "Attachments";
    pub const ZIPPED: &str = "Zipped";
    pub const LOAD_IMAGES: &str = "Load images";
    pub const HEADER_FROM: &str = "From";
    pub const HEADER_DATE: &str = "Date";
    pub const HEADER_SUBJECT: &str = "Subject";
    pub const HEADER_FOLDER: &str = "Folder";
    pub const HEADER_TAGS: &str = "Tags";
    pub const NO_TEXT_BODY: &str = "(no text body)";
    pub const TITLE: &str = "Message";
    pub const NO_MESSAGE_SELECTED: &str = "No message selected";

    pub fn running(command: &str) -> String {
        format!("Running {command}\u{2026}")
    }
}

/// The rest of the panes and overlays.
pub mod panes {
    pub const LINKS_TITLE: &str = "Links";
    pub const NO_LINKS: &str = "(no links)";
    pub const MESSAGES_TITLE: &str = "Messages";

    /// After a line whose closed fold hides `count` messages under it.
    pub fn folded(count: u32) -> String {
        format!("+{count}")
    }
    pub const HELP_TOPICS: &str = "Topics";
    pub const HELP_NO_MATCHES: &str = "No matches";
    pub const PICKER_NO_MATCHES: &str = "No matches";

    pub fn help_search(left: &str, right: &str) -> String {
        format!("Search: {left}|{right}")
    }

    /// A picker row offering to make what was typed, rather than pick.
    pub fn free_text(verb: &str, typed: &str) -> String {
        format!("{verb} \"{typed}\"")
    }
}

/// The slow query log (`o d S`).
pub mod slow_queries {
    pub fn empty(threshold_ms: u128) -> String {
        format!("No queries took {threshold_ms} ms or longer.\n")
    }

    pub fn heading(threshold_ms: u128) -> String {
        format!("Queries that took {threshold_ms} ms or longer, longest total time first.")
    }

    pub fn summary(total_ms: i64, runs: u64, max_ms: i64, average_ms: i64, last: &str) -> String {
        let runs = if runs == 1 { "1 run".to_string() } else { format!("{runs} runs") };
        format!("{total_ms} ms total \u{b7} {runs} \u{b7} {max_ms} ms max \u{b7} {average_ms} ms average \u{b7} last {last}")
    }
}

/// Message details (`o d m`): what the store holds and works out about the
/// open message.
pub mod details {
    pub const TITLE: &str = "Details";
    pub const NO_MESSAGE: &str = "No message selected";
    pub const NONE: &str = "none";
    pub const YES: &str = "yes";
    pub const NO: &str = "no";

    pub const MESSAGE: &str = "Message";
    pub const ID: &str = "ID";
    pub const MESSAGE_ID: &str = "Message-ID";
    pub const IN_REPLY_TO: &str = "In-Reply-To";
    pub const DATE: &str = "Date";
    pub const SIZE: &str = "Size";
    pub const FLAGS: &str = "Flags";
    pub const RAW_COPY: &str = "Raw copy";
    pub const ATTACHMENTS: &str = "Attachments";
    pub const OUTBOX: &str = "In Outbox";

    pub const SERVER: &str = "Server";
    pub const ACCOUNT: &str = "Account";
    pub const FOLDER: &str = "Folder";
    pub const UID: &str = "UID";
    pub const UIDVALIDITY: &str = "UIDVALIDITY";
    pub const SERVER_ID: &str = "Server ID";
    pub const COPIES: &str = "Also stored";

    pub const THREAD: &str = "Thread";
    pub const THREAD_ID: &str = "Thread ID";
    pub const PARENT: &str = "Parent";
    pub const REPLIES: &str = "Replies";
    pub const THREAD_KEYS: &str = "Thread keys";

    pub const RULES: &str = "Rules";
    pub const FILED_IN: &str = "Filed in";
    pub const TAGS: &str = "Tags";
    pub const DISPLAY: &str = "Display";
    pub const PROGRAMS: &str = "Actions";

    pub const IDENTITY: &str = "Identity";
    pub const CONFIGURED: &str = "Configured";
    pub const ADDRESSED_TO: &str = "Addressed to";
    pub const SENT_BY_ME: &str = "Sent by me";
    pub const REPLY_AS: &str = "Reply as";
    pub const SENDER: &str = "Sender";

    pub const PENDING: &str = "Not yet on the server";

    pub const SEEN: &str = "seen";
    pub const ANSWERED: &str = "answered";
    pub const FLAGGED: &str = "flagged";
    pub const DRAFT: &str = "draft";
    pub const DELETED: &str = "deleted";
    pub const BY_RULES: &str = "rules";
    pub const BY_HAND: &str = "manual";
    pub const REMOVED: &str = "removed";
    pub const OWED: &str = "owed";
    pub const SAFE: &str = "safe";
    pub const CODE: &str = "code";
    pub const SHOW_TEXT: &str = "show text";
    pub const SHOW_HTML: &str = "show HTML";
    pub const ALIAS: &str = "account address";

    pub fn not_threaded(id: i64) -> String {
        format!("{id} (not threaded yet)")
    }

    pub fn thread(id: i64, size: i64) -> String {
        format!("{id} ({size} messages)")
    }

    pub fn color(number: u8) -> String {
        format!("color {number}")
    }

    pub fn role(folder: &str, role: &str) -> String {
        format!("{folder} ({role})")
    }

    pub fn bytes(size: i64) -> String {
        format!("{size} bytes")
    }

    pub fn disputes(count: i64) -> String {
        format!("disputed {count}\u{d7}")
    }

    pub fn seen(count: i64, picked: i64) -> String {
        format!("seen {count}\u{d7}, picked {picked}\u{d7}")
    }
}

/// The sync line under the folder tree.
pub mod sync {
    pub const OLDER_MAIL: &str = "older mail, ";
    pub const NO_MESSAGES: &str = "no messages";
    pub const JUST_PUSHED: &str = "changes sent";

    pub fn folder_of(folder: impl std::fmt::Display, folders: impl std::fmt::Display) -> String {
        format!("folder {folder} of {folders}")
    }

    pub fn messages(messages: impl std::fmt::Display) -> String {
        format!(", {messages} messages")
    }

    pub fn last_sync(at: impl std::fmt::Display) -> String {
        format!("last sync {at}")
    }

    /// The strip over the message list after a letter failed and will be
    /// tried again.
    pub fn send_retrying(reason: impl std::fmt::Display) -> String {
        format!("A message wasn't sent and will be tried again: {reason}")
    }

    /// The strip after a letter failed and waits in Outbox to be sent again.
    pub fn send_held(reason: impl std::fmt::Display) -> String {
        format!("A message wasn't sent. Open it in Outbox and send it again: {reason}")
    }

    /// The strip while the outbox itself is out of reach.
    pub fn outbox_unavailable(reason: impl std::fmt::Display) -> String {
        format!("Messages can't be sent: {reason}")
    }

    /// The strip over the message list while an account cannot sync.
    /// `others` counts the failing accounts the strip has no room to name.
    pub fn cant_sync(account: impl std::fmt::Display, reason: impl std::fmt::Display, others: usize) -> String {
        match others {
            0 => format!("{account} can't sync: {reason}"),
            1 => format!("{account} can't sync (and 1 more account): {reason}"),
            n => format!("{account} can't sync (and {n} more accounts): {reason}"),
        }
    }
}

/// Every line the Debug window (`o d d`) can show.
pub mod diagnostics {
    pub fn autoconfig_asking(p0: impl std::fmt::Display) -> String {
        format!("autoconfig: asking {p0}")
    }

    pub fn control_connection_ended(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("a control connection on {p0} ended: {p1}")
    }

    pub fn cannot_answer_control_connection_no_thread() -> String {
        "cannot answer a control connection: no thread".to_string()
    }

    pub fn warning_refresh_failed(p0: impl std::fmt::Display) -> String {
        format!("refresh failed: {p0}")
    }

    pub fn warning_clock_format_not_time_format(p0: impl std::fmt::Debug, p1: impl std::fmt::Display) -> String {
        format!("clock_format {p0:?} is not a time format ({p1}); no clock is drawn")
    }

    pub fn compose_could_not_attached(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("compose: {p0} not attached: {p1}")
    }

    pub fn editor_exited_with(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("editor {p0} exited with {p1}")
    }

    pub fn cannot_run_editor(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot run editor {p0}: {p1}")
    }

    pub fn warning_cannot_start_editor_thread(p0: impl std::fmt::Display) -> String {
        format!("editor thread: {p0}")
    }

    pub fn warning_collection_reads_not_cancellable(p0: impl std::fmt::Display) -> String {
        format!("collection reads not cancellable: {p0}")
    }

    pub fn warning_dock_badge_not_updated(p0: impl std::fmt::Display) -> String {
        format!("Dock badge not updated: {p0}")
    }

pub fn warning_code_needs_a_bundle() -> String {
    "a verification code is only offered from the bundled app".to_string()
}

pub fn warning_code_not_permitted() -> String {
    "a verification code was found, but notifications are turned off for inboxctl".to_string()
}

pub fn warning_codes_not_offered(p0: impl std::fmt::Display) -> String {
    format!("verification codes not offered: {p0}")
}

    pub fn warning_message_actions_not_run(p0: impl std::fmt::Display) -> String {
        format!("message actions not run: {p0}")
    }

    pub fn warning_message_action_rules_failed(p0: impl std::fmt::Display) -> String {
        format!("message action rules failed: {p0}")
    }

    pub fn action_command(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("action command `{p0}`: {p1}")
    }

    pub fn warning_display_rules_evaluation_failed(p0: impl std::fmt::Display) -> String {
        format!("display rules evaluation failed: {p0}")
    }

    pub fn warning_display_rules_not_applied(p0: impl std::fmt::Display) -> String {
        format!("display rules not applied: {p0}")
    }

    pub fn warning_password_not_stored(p0: impl std::fmt::Display) -> String {
        format!("the password was not stored: {p0}")
    }

    pub fn warning_keeping_current_arrangement(p0: impl std::fmt::Display) -> String {
        format!("{p0}, keeping the current arrangement")
    }

    pub fn warning_restored_arrangement_not_readable(p0: impl std::fmt::Display) -> String {
        format!("the restored arrangement is not readable: {p0}")
    }

    pub fn warning_capture_directory_unusable(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("capture directory {p0} is unusable: {p1}")
    }

    pub fn watching_capture_requests(p0: impl std::fmt::Display) -> String {
        format!("watching {p0} for capture requests")
    }

    pub fn warning_keeping_current_theme(p0: impl std::fmt::Display) -> String {
        format!("{p0}; keeping the current theme")
    }

    pub fn warning_theme_files_not_written(p0: impl std::fmt::Display) -> String {
        format!("theme files not written: {p0}")
    }

    pub fn warning_could_not_restore_window_geometry(p0: impl std::fmt::Display) -> String {
        format!("could not restore window geometry: {p0}")
    }

    pub fn warning_could_not_restore_view_positions(p0: impl std::fmt::Display) -> String {
        format!("could not restore view positions: {p0}")
    }

    pub fn warning_could_not_restore_folder_state(p0: impl std::fmt::Display) -> String {
        format!("could not restore folder state: {p0}")
    }

    pub fn warning_could_not_restore_layout_state(p0: impl std::fmt::Display) -> String {
        format!("could not restore layout state: {p0}")
    }

    pub fn warning(p0: impl std::fmt::Display) -> String {
        format!("{p0}")
    }

    pub fn warning_control_socket_no_usable_path(p0: impl std::fmt::Display) -> String {
        format!("the control socket has no usable path: {p0}")
    }

    pub fn control_socket_listening(p0: impl std::fmt::Display) -> String {
        format!("the control socket is listening on {p0}")
    }

    pub fn warning_control_socket_at_not_open(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("the control socket at {p0} is not open: {p1}")
    }

    pub fn jmap_push_stream_unavailable_polling_instead(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}: JMAP push stream unavailable ({p1}); polling instead")
    }

    pub fn retrying_pass(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}: {p1}; retrying the pass")
    }

    pub fn listening_changes_all_personal_mailboxes(p0: impl std::fmt::Display) -> String {
        format!("{p0}: listening for changes in all personal mailboxes")
    }

    pub fn server_advertised_notify_but_rejected_using(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}: server advertised NOTIFY but rejected it ({p1}); using selected-mailbox IDLE")
    }

    pub fn warning_could_not_save_window_geometry(p0: impl std::fmt::Display) -> String {
        format!("could not save window geometry: {p0}")
    }

    pub fn warning_could_not_save_folder_state(p0: impl std::fmt::Display) -> String {
        format!("could not save folder state: {p0}")
    }

    pub fn warning_could_not_save_layout_state(p0: impl std::fmt::Display) -> String {
        format!("could not save layout state: {p0}")
    }

    pub fn warning_message_collection_worker_stopped() -> String {
        "message collection worker stopped".to_string()
    }

    pub fn warning_sidebar_refresh_failed(p0: impl std::fmt::Display) -> String {
        format!("sidebar refresh failed: {p0}")
    }

    pub fn warning_collection_preview_failed(p0: impl std::fmt::Display) -> String {
        format!("collection preview failed: {p0}")
    }

    pub fn warning_collection_load_failed(p0: impl std::fmt::Display) -> String {
        format!("collection load failed: {p0}")
    }

    pub fn warning_message_search_worker_stopped() -> String {
        "message search worker stopped".to_string()
    }

    pub fn warning_message_search_failed(p0: impl std::fmt::Display) -> String {
        format!("message search failed: {p0}")
    }

    pub fn warning_listing_server_folders_failed(p0: impl std::fmt::Display) -> String {
        format!("listing server folders failed: {p0}")
    }

    pub fn reading_note_failed(p0: impl std::fmt::Display) -> String {
        format!("reading the note failed: {p0}")
    }

    pub fn reading_manual_tags_failed(p0: impl std::fmt::Display) -> String {
        format!("reading manual tags failed: {p0}")
    }

    pub fn message(p0: impl std::fmt::Display) -> String {
        format!("{p0}")
    }

    pub fn warning_message_body_worker_stopped() -> String {
        "message body worker stopped".to_string()
    }

    pub fn warning_message_action_worker_stopped() -> String {
        "message action worker stopped".to_string()
    }

    pub fn warning_action_command_worker_stopped() -> String {
        "action command worker stopped".to_string()
    }

    pub fn warning_message_body_load_failed(p0: impl std::fmt::Display) -> String {
        format!("message body load failed: {p0}")
    }

    pub fn warning_sidebar_counts_not_moved(p0: impl std::fmt::Display) -> String {
        format!("sidebar counts not moved: {p0}")
    }

    pub fn warning_this_move_cannot_taken_back(p0: impl std::fmt::Display) -> String {
        format!("this move cannot be taken back: {p0}")
    }

    pub fn warning_this_flag_change_cannot_taken_back(p0: impl std::fmt::Display) -> String {
        format!("this flag change cannot be taken back: {p0}")
    }

    pub fn warning_this_tag_change_cannot_taken(p0: impl std::fmt::Display) -> String {
        format!("this tag change cannot be taken back: {p0}")
    }

    pub fn warning_folder_command_worker_stopped() -> String {
        "the folder command worker stopped".to_string()
    }

    pub fn cannot_find_file(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot find the {p0} file: {p1}")
    }

    pub fn cannot_create_file(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot create the {p0} file: {p1}")
    }

    pub fn cannot_start(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot start {p0}: {p1}")
    }

    pub fn cannot_apply_edited(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot apply the edited {p0}: {p1}")
    }

    pub fn cannot_read_edited(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("cannot read the edited {p0}: {p1}")
    }

    pub fn cannot_save_edited(p0: impl std::fmt::Display) -> String {
        format!("cannot save the edited file: {p0}")
    }

    pub fn cannot_put_message_file_edit(p0: impl std::fmt::Display) -> String {
        format!("cannot put the message in a file to edit: {p0}")
    }

    pub fn edited_settings_invalid(p0: impl std::fmt::Display) -> String {
        format!("edited settings are invalid: {p0}")
    }

    pub fn warning_could_not_read_attachments(p0: impl std::fmt::Display) -> String {
        format!("could not read the attachments: {p0}")
    }

    pub fn warning_message_no_longer_carries_files() -> String {
        "the message no longer carries the files it lists".to_string()
    }

    pub fn warning_message_carries_no_file_number(p0: impl std::fmt::Display) -> String {
        format!("the message carries no file number {p0}")
    }

    pub fn warning_message_carries_no_part(p0: impl std::fmt::Display) -> String {
        format!("the message carries no part named {p0}")
    }

    pub fn inboxctl_save_panel_dismissed() -> String {
        "the save panel was dismissed".to_string()
    }

    pub fn inboxctl_saved_files(count: usize, dir: impl std::fmt::Display) -> String {
        format!("saved {} to {dir}", super::count(count, "file", "files"))
    }

    pub fn warning_could_not_save_file(path: impl std::fmt::Display, error: impl std::fmt::Display) -> String {
        format!("could not save {path}: {error}")
    }

    pub fn warning_message_has_no_source(id: i64) -> String {
        format!("message {id} has no raw copy to save")
    }

    pub fn inboxctl_saved(p0: impl std::fmt::Display) -> String {
        format!("saved {p0}")
    }

    pub fn warning_could_not_save_attachment(p0: impl std::fmt::Display) -> String {
        format!("could not save the attachment: {p0}")
    }

    pub fn warning_could_not_read_message_details(p0: impl std::fmt::Display) -> String {
        format!("could not read the message details: {p0}")
    }

    pub fn warning_could_not_record_slow_queries(p0: impl std::fmt::Display) -> String {
        format!("could not record slow queries: {p0}")
    }

    pub fn warning_could_not_read_slow_queries(p0: impl std::fmt::Display) -> String {
        format!("could not read the slow query log: {p0}")
    }

    pub fn warning_could_not_read_message_source(p0: impl std::fmt::Display) -> String {
        format!("could not read the message source: {p0}")
    }

    pub fn message_pane_holding_message_being_written() -> String {
        "the message pane is holding a message being written".to_string()
    }

    pub fn warning_could_not_save_view_positions(p0: impl std::fmt::Display) -> String {
        format!("could not save view positions: {p0}")
    }

    pub fn cannot_read_address_lists(p0: impl std::fmt::Display) -> String {
        format!("cannot read the address lists: {p0}")
    }

    pub fn warning_display_rewrite_worker_stopped() -> String {
        "display rewrite worker stopped".to_string()
    }

    pub fn warning_dock_badge_worker_stopped() -> String {
        "Dock badge worker stopped".to_string()
    }

    pub fn warning_sidebar_counts_not_refreshed(p0: impl std::fmt::Display) -> String {
        format!("sidebar counts not refreshed: {p0}")
    }

    pub fn rules_file_changed_disk_but_invalid(p0: impl std::fmt::Display) -> String {
        format!("rules file changed on disk but is invalid:\n{p0}")
    }

    pub fn display_rules_changed_disk_but_invalid(p0: impl std::fmt::Display) -> String {
        format!("display rules changed on disk but are invalid:\n{p0}")
    }

    pub fn settings_lines_skipped(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("settings {p0} read without what cannot be read, and not rewritten:\n{p1}")
    }

    pub fn settings_file_changed_disk_but_invalid(p0: impl std::fmt::Display) -> String {
        format!("the settings file changed on disk but is invalid: {p0}")
    }

    pub fn address_list_changed_but_rules_file() -> String {
        "address list changed, but the rules file is invalid".to_string()
    }

    pub fn display_rules_invalid_n(p0: impl std::fmt::Display) -> String {
        format!("display rules are invalid:\n{p0}")
    }

    pub fn warning_rules_apply_worker_stopped() -> String {
        "rules apply worker stopped".to_string()
    }

    pub fn cannot_look_server_settings_up(p0: impl std::fmt::Display) -> String {
        format!("cannot look the server settings up: {p0}")
    }

    pub fn warning_configured_fonts_failed_load_keeping(p0: impl std::fmt::Display) -> String {
        format!("configured fonts failed to load, keeping current: {p0}")
    }

    pub fn warning_display_rules_not_reloaded(p0: impl std::fmt::Display) -> String {
        format!("display rules not reloaded: {p0}")
    }

    pub fn warning_badge_rules_not_reloaded(p0: impl std::fmt::Display) -> String {
        format!("badge rules not reloaded: {p0}")
    }

    pub fn warning_could_not_read_stored_accounts(p0: impl std::fmt::Display) -> String {
        format!("could not read the stored accounts: {p0}")
    }

    pub fn warning_message_mark_worker_stopped() -> String {
        "message mark worker stopped".to_string()
    }

    pub fn warning_could_not_read_draft_s(p0: impl std::fmt::Display) -> String {
        format!("could not read the draft's attachments: {p0}")
    }

    pub fn warning_could_not_read_address_book(p0: impl std::fmt::Display) -> String {
        format!("could not read the address book: {p0}")
    }

    pub fn warning_could_not_read_composer_s(p0: impl std::fmt::Display) -> String {
        format!("could not read the composer's split: {p0}")
    }

    pub fn warning_could_not_save_composer_s(p0: impl std::fmt::Display) -> String {
        format!("could not save the composer's split: {p0}")
    }

    pub fn warning_could_not_save_window_geometry_2(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("could not save {p0} window geometry: {p1}")
    }

    pub fn compose_message_discarded() -> String {
        "compose: the message was discarded".to_string()
    }

    pub fn compose_draft_saved(p0: impl std::fmt::Display) -> String {
        format!("compose: the draft was saved to {p0}")
    }

    pub fn warning_could_not_show_saved_draft(p0: impl std::fmt::Display) -> String {
        format!("could not show the saved draft: {p0}")
    }

    pub fn compose_draft_not_saved(p0: impl std::fmt::Display) -> String {
        format!("compose: the draft was not saved: {p0}")
    }

    pub fn compose_message_queued() -> String {
        "compose: the message is in the outbox".to_string()
    }

    pub fn mcp_drafts_queued(letters: usize, refused: usize) -> String {
        format!("mcp send: {} in the outbox, {refused} not sent", super::count(letters, "draft", "drafts"))
    }

    pub fn compose_message_not_queued(p0: impl std::fmt::Display) -> String {
        format!("compose: the message was not put in the outbox: {p0}")
    }

    pub fn outbox_sending(p0: impl std::fmt::Display) -> String {
        format!("outbox: sending a message through {p0}")
    }

    pub fn outbox_worker_restarted(p0: impl std::fmt::Display) -> String {
        format!("outbox: the delivery thread stopped and was started again: {p0}")
    }

    pub fn outbox_sent(p0: impl std::fmt::Display) -> String {
        format!("outbox: a message was sent through {p0}")
    }

    pub fn outbox_retrying(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("outbox: a message was not sent, retrying in {p0}s: {p1}")
    }

    pub fn outbox_held(p0: impl std::fmt::Display) -> String {
        format!("outbox: a message was not sent and is held until sent again: {p0}")
    }

    pub fn outbox_submission_stopped(p0: impl std::fmt::Display) -> String {
        format!("the submission stopped unexpectedly: {p0}")
    }

    pub fn outbox_unavailable(p0: impl std::fmt::Display) -> String {
        format!("outbox: the queue could not be read or written: {p0}")
    }

    pub fn compose_copied_to_sent(p0: impl std::fmt::Display) -> String {
        format!("compose: a copy was put in {p0}")
    }

    pub fn compose_no_sent_folder(p0: impl std::fmt::Display) -> String {
        format!("compose: account {p0} has no sent folder; no copy was kept")
    }

    pub fn compose_sent_copy_failed(p0: impl std::fmt::Display) -> String {
        format!("compose: the copy was not put in the sent folder: {p0}")
    }

    pub fn saved_x_frame(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("saved a {p0}x{p1} frame to {p2}")
    }

    pub fn saving_frame_failed(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("saving a frame to {p0} failed: {p1}")
    }

    pub fn marking_messages_failed(p0: impl std::fmt::Display) -> String {
        format!("marking messages failed: {p0}")
    }

    pub fn pushing_marked_messages_failed(p0: impl std::fmt::Display) -> String {
        format!("pushing marked messages failed: {p0}")
    }

    pub fn applying_saved_rules_failed(p0: impl std::fmt::Display) -> String {
        format!("applying saved rules failed: {p0}")
    }

    pub fn classified_chunk(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("classified chunk {p0}/{p1}")
    }

    pub fn folder_list_did_not_follow_change(p0: impl std::fmt::Display) -> String {
        format!("the folder list did not follow the change: {p0}")
    }

    pub fn folder_command_failed(p0: impl std::fmt::Display) -> String {
        format!("the folder command failed: {p0}")
    }

    pub fn synchronized_folder_s_message_s_refreshed(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display, p3: impl std::fmt::Display, p4: impl std::fmt::Display, p5: impl std::fmt::Display) -> String {
        format!("{p0}: synchronized {}, {}, refreshed {}, removed {p4}{p5}", super::count(p1, "folder", "folders"), super::count(p2, "message", "messages"), super::count(p3, "flag", "flags"))
    }

    pub fn warning_could_not_record_address_choice(p0: impl std::fmt::Display) -> String {
        format!("could not record the address choice: {p0}")
    }

    pub fn warning_sent_draft_not_removed(p0: impl std::fmt::Display) -> String {
        format!("the sent draft was not removed: {p0}")
    }

    pub fn warning_could_not_refresh_after_sending(p0: impl std::fmt::Display) -> String {
        format!("could not refresh after sending: {p0}")
    }

    pub fn warning_folder_visibility_not_written(p0: impl std::fmt::Display) -> String {
        format!("folder visibility not written: {p0}")
    }

    pub const REBUILDING_SEARCH_INDEX: &str = "rebuilding the search index";

    pub fn search_index_rebuilt(seconds: f64) -> String {
        format!("search index rebuilt in {seconds:.1} s")
    }

    pub fn warning_search_index_not_rebuilt(p0: impl std::fmt::Display) -> String {
        format!("search index not rebuilt: {p0}")
    }

    pub fn warning_could_not_reload_sidebar(p0: impl std::fmt::Display) -> String {
        format!("could not reload the sidebar: {p0}")
    }

    pub fn mail_synchronization_failed_reconnecting(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}: mail synchronization failed: {p1}; reconnecting")
    }

    pub fn warning_menu_command_dropped_event_loop() -> String {
        "menu command dropped, the event loop is gone".to_string()
    }

    pub fn warning_link_dropped(url: &str) -> String {
        format!("link {url} dropped, the event loop is gone")
    }

    pub fn warning_link_not_understood(url: &str) -> String {
        format!("link {url} names nothing inboxctl opens")
    }

    pub fn not_installed_recording_as_png_frames(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0} is not installed; recording to {p1} as PNG frames")
    }

    pub fn stall_held_window_ms(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("stall: {p0} held the window for {p1:.0}ms")
    }

    pub fn connecting(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("connecting to {p0}:{p1}…")
    }

    pub fn logged_as(p0: impl std::fmt::Display) -> String {
        format!("logged in as {p0}")
    }

    pub fn refused(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0} was refused: {p1}")
    }

    pub fn messages(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0} has {p1} messages")
    }

    pub fn uidvalidity_changed_stored_uids_void(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("UIDVALIDITY changed ({p0} -> {p1}), stored UIDs are void")
    }

    pub fn fetching_done(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display, p3: impl std::fmt::Display) -> String {
        format!("fetching {p0}:{p1} of {p2} ({p3} done)…")
    }

    pub fn message_s_above_stored_uid(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{} above stored UID {p1}", super::count(p0, "message", "messages"))
    }

    pub fn refreshing_flags_changed_since_mod_sequence(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("refreshing flags changed since mod-sequence {p0} (UID 1:{p1})…")
    }

    pub fn refreshing_all_stored_flags_uid(p0: impl std::fmt::Display) -> String {
        format!("refreshing all stored flags (UID 1:{p0})…")
    }

    pub fn message_s_below_stored_uid_taking(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("{} below stored UID {p1}, taking {p2}", super::count(p0, "message", "messages"))
    }

    pub fn fetching_missing_done(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("fetching {p0} of {p1} missing ({p2} done)…")
    }

    pub fn discovering_jmap_session_at(p0: impl std::fmt::Display) -> String {
        format!("discovering JMAP session at {p0}…")
    }

    pub fn jmap_session_established_mail_account(p0: impl std::fmt::Display) -> String {
        format!("JMAP session established (mail account {p0})")
    }

    pub fn ignoring_mail_port_jmap_using_https(p0: impl std::fmt::Display) -> String {
        format!("ignoring mail port {p0} for JMAP; using HTTPS port 443")
    }

    pub fn purged_stored_message_s_from_ignored(p0: impl std::fmt::Display) -> String {
        format!("purged {} from ignored or deleted mailboxes", super::count(p0, "stored message", "stored messages"))
    }

    pub fn jmap_server_cannot_resume_from_stored(p0: impl std::fmt::Display) -> String {
        format!("{p0}: JMAP server cannot resume from stored state; full resync")
    }

    pub fn initial_jmap_sync_mailbox_es(p0: impl std::fmt::Display) -> String {
        format!("initial JMAP sync of {}", super::count(p0, "mailbox", "mailboxes"))
    }

    pub fn downloading_message_s_done(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("{p0}: downloading {} ({p2} done)…", super::count(p1, "message", "messages"))
    }

    pub fn refreshing_access_token_at(p0: impl std::fmt::Display) -> String {
        format!("refreshing the access token at {p0}")
    }

    pub fn connecting_2(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("connecting to {p0}:{p1}")
    }

    pub fn authenticated_as(p0: impl std::fmt::Display) -> String {
        format!("authenticated as {p0}")
    }

    pub fn message_s_mailbox_not_yet_stored(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("{p0}: {} in the mailbox, {p2} not yet stored", super::count(p1, "message", "messages"))
    }

    pub fn moved_address_lists_out_into(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("moved address lists out of {p0} into {p1}")
    }

    pub fn submitted_recipient_s_via(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("submitted to {} via {p1}", super::count(p0, "recipient", "recipients"))
    }

    pub fn inboxctl_moving_raw_message_bodies_out() -> String {
        "moving raw message bodies out of the message table (one time)".to_string()
    }

    pub fn inboxctl_moving_message_text_out_message() -> String {
        "moving message text out of the message table (one time)".to_string()
    }

    pub fn inboxctl_dropping_duplicated_attachment_payloads_one() -> String {
        "dropping duplicated attachment payloads (one time)".to_string()
    }

    pub fn inboxctl_naming_attachments_from_their_content() -> String {
        "naming attachments from their content type (one time)".to_string()
    }

    pub fn inboxctl_recording_inline_attachments() -> String {
        "recording inline attachments (one time)".to_string()
    }

    pub fn inboxctl_compacting_store_one_time_this() -> String {
        "compacting the store (one time, this takes a while)".to_string()
    }

    pub fn inboxctl_building_search_index_one_time() -> String {
        "building the search index (one time)".to_string()
    }

    pub fn inboxctl_replacing_search_index_triggers() -> String {
        "replacing the search index triggers".to_string()
    }

    pub fn rules_account_no_folder_message_not(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("rules: account {p0} has no folder `{p1}`; message {p2} not moved")
    }

    pub fn purged_stored_message_s_from_ignored_2(p0: impl std::fmt::Display) -> String {
        format!("purged {} from ignored or deleted folders", super::count(p0, "stored message", "stored messages"))
    }

    pub fn syncing_folder_s(p0: impl std::fmt::Display) -> String {
        format!("syncing {}", super::count(p0, "folder", "folders"))
    }

    pub fn backfilling_folder_s(p0: impl std::fmt::Display) -> String {
        format!("backfilling {}", super::count(p0, "folder", "folders"))
    }

    pub fn removed_message_s_expunged_server(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}: removed {} deleted on the server", super::count(p1, "message", "messages"))
    }
}

/// The notification a verification code is posted in. The system reads
/// this text for a code to offer in a browser, so the body is written
/// the way every other such message writes it; the second line binds the
/// code to one site, where the program named one.
pub mod verification_codes {
    pub fn title(p0: impl std::fmt::Display) -> String {
        format!("Verification code from {p0}")
    }

    pub fn body(p0: impl std::fmt::Display) -> String {
        format!("Your verification code is {p0}")
    }

    pub fn bound_body(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("Your verification code is {p0}\n\n@{p1} #{p0}")
    }
}

pub mod display_rules {
    pub fn invalid_query(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("invalid query `{p0}`: {p1}")
    }

    pub fn unknown_action(p0: impl std::fmt::Display) -> String {
        format!("unknown action `{p0}`")
    }

    pub fn action_missing_value(p0: impl std::fmt::Display) -> String {
        format!("action `{p0}` is missing a value")
    }

    pub fn column_missing_text_put_there(p0: impl std::fmt::Display) -> String {
        format!("`column {p0}` is missing the text")
    }

    pub fn unknown_format_expected_show_text_or(p0: impl std::fmt::Display) -> String {
        format!("unknown format `{p0}` (expected `show text` or `show html`)")
    }

    pub fn safe_takes_no_target_no_value(p0: impl std::fmt::Display) -> String {
        format!("`safe` takes nothing (unexpected `{p0}`)")
    }

    pub fn code_takes_no_target_no_value(p0: impl std::fmt::Display) -> String {
        format!("`code` takes nothing (unexpected `{p0}`)")
    }

    pub fn unterminated_regex(p0: impl std::fmt::Display) -> String {
        format!("unterminated regex in `{p0}`")
    }

    pub fn invalid_regex_match(p0: impl std::fmt::Display) -> String {
        format!("invalid regex in `match`: {p0}")
    }

    pub fn match_regexp_missing_modifier(p0: impl std::fmt::Display) -> String {
        format!("`match /regexp/` is missing a modifier ({p0})")
    }

    pub fn match_missing_value(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` in `match` is missing a value")
    }

    pub fn unknown_modifier_match(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("unknown modifier `{p0}` in `match` ({p1})")
    }

    pub fn before_after(p0: impl std::fmt::Display) -> String {
        format!("{p0} /before/ /after/")
    }

    pub fn missing_second_regexp(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("`{p0} /{p1}/` is missing the second regexp")
    }

    pub fn unexpected_after(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("unexpected `{p0}` after `{p1}`")
    }

    pub fn invalid_regex(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("invalid regex in `{p0}`: {p1}")
    }

    pub fn invalid_display_rules_file_n(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("invalid display rules {p0}:\n{p1}")
    }

    pub const WHOLE_MATCH: &str = "the whole match";

    pub const EXPECTED_QUERY_ACTION_ACTION: &str = "expected `<query> -> <action>[, <action>]...`";

    pub const EMPTY_QUERY_BEFORE: &str = "empty query before `->`";

    pub const THREAD_NOT_SUPPORTED_DISPLAY_RULES: &str = "`thread:` is not supported in display rules";

    pub const EXPECTED_AT_LEAST_ONE_ACTION_AFTER: &str = "expected an action after `->`";

    pub const ONE_CONDITION: &str = "one condition";

    pub const VIEW_TAKES_NAME_OR_GLOB_VIEW: &str = "`view:` takes a name or a glob (`view:GitHub`, `view:Work/*`)";

    pub const COLUMN_TAKES_NO_TARGET_EXPECTED_COLUMN: &str = "`column` takes no target (expected `column :name text`)";

    pub const ACTION_TAKES_NO_TARGET_EXPECTED_ACTION: &str = "`action` takes no target (expected `action <name>` or `action /path/to/program`)";

    pub const SHOW_TAKES_NO_TARGET_EXPECTED_SHOW: &str = "expected `show text` or `show html`";

    pub const MATCH_REGEXP_MODIFIER: &str = "match /regexp/ <modifier>...";

    pub fn attribute_given_twice(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("`{p0}` is given twice on `{p1}`")
    }

    pub fn attribute_missing_color(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("`{p0}` on `{p1}` is missing a color")
    }
}

pub mod layout {
    pub fn left_over_at_end_layout(p0: impl std::fmt::Display) -> String {
        format!("{p0} is left over at the end of the layout")
    }

    pub fn placed_twice(p0: impl std::fmt::Display) -> String {
        format!("{p0} is placed twice")
    }

    pub fn no_meaning_layout(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` has no meaning in a layout")
    }

    pub fn not_something_pane_gives_way(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` is not a view a pane gives way to")
    }

    pub fn wants_name_follows(p0: impl std::fmt::Display) -> String {
        format!("{p0} where `?` wanted a name")
    }

    pub fn not_pane(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` is not a pane")
    }

    pub fn pane_wanted_there(p0: impl std::fmt::Display) -> String {
        format!("{p0} where a pane was wanted")
    }

    pub const LAYOUT_PLACES_NO_PANES: &str = "the layout places no panes";

    pub const AT_END_LAYOUT_NAMES_NOTHING: &str = "`?` names nothing";

    pub const NEVER_CLOSED: &str = "a `(` is never closed";

    pub const LAYOUT_ENDS_WHERE_PANE_WANTED: &str = "the layout ends where a pane was wanted";
}

pub mod config {
    pub fn message_list_format_unknown_field(p0: impl std::fmt::Debug) -> String {
        format!("message_list_format: unknown field {p0:?}")
    }

    pub fn message_list_format_repeated_field(p0: impl std::fmt::Debug) -> String {
        format!("message_list_format: repeated field {p0:?}")
    }

    pub fn message_list_date_format(p0: impl std::fmt::Display) -> String {
        format!("message_list_date_format: {p0}")
    }

    pub const MESSAGE_LIST_FORMAT_GROUP_MUST_CONTAIN: &str = "message_list_format: a group must contain a field";

    pub const MESSAGE_LIST_FORMAT_MUST_SEPARATE_ENTRY: &str = "message_list_format: | must be a separate entry";

}

pub mod accounts {
    pub fn protocol_not_protocol_expected(p0: impl std::fmt::Display, p1: impl std::fmt::Debug, p3: impl std::fmt::Display) -> String {
        format!("{p0}.protocol: {p1:?}, expected {p3}")
    }

    pub fn port_not_port(p0: impl std::fmt::Display) -> String {
        format!("{p0}.port: is 0")
    }

    pub fn host_empty(p0: impl std::fmt::Display) -> String {
        format!("{p0}.host: is empty")
    }

    pub fn security_fetched_over_tls_only_set(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}.security: {p1} is fetched over TLS only; set security = \"tls\"")
    }

    pub fn username_empty(p0: impl std::fmt::Display) -> String {
        format!("{p0}.username: is empty")
    }

    pub fn auth_oauth(p0: impl std::fmt::Display) -> String {
        format!("auth.oauth2: {p0}")
    }

    pub fn auth_unknown_key_expected_password_command(p0: impl std::fmt::Debug) -> String {
        format!("auth: unknown key {p0:?} (expected password_command or oauth2)")
    }

    pub fn credential_command_exited_with(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("credential command `{p0}` exited with {p1}")
    }

    pub fn credential_command_timed_out(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("credential command `{p0}` did not answer within {p1} seconds. Answer its prompt, then try again.")
    }

    pub fn credential_command_exited_with_2(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display) -> String {
        format!("credential command `{p0}` exited with {p1}: {p2}")
    }

    pub fn data_base(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("data:{p0};base64,{p1}")
    }

    pub const AUTH_TABLE_EMPTY: &str = "auth: the table is empty";

    pub const AUTH_PASSWORD_COMMAND_NOT_STRING: &str = "auth.password_command: not a string";

    pub const STORED_PASSWORD: &str = "a stored password";

    pub const PASSWORD_COMMAND_2: &str = "a password command";

    pub fn could_not_store_credential(err: impl std::fmt::Display) -> String {
        format!("could not store the credential: {err}")
    }

}

pub mod query {
    pub const CHECKED_LENGTH: &str = "checked length";

    pub const FROM_NAME_FROM_ADDR: &str = "{from_name from_addr}";

}

pub mod addresslists {
    pub fn not_usable_address_list_name(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` is not a usable address-list name")
    }

}

pub mod connection_check {
    pub const CONNECTION_TEST_PASSED: &str = "Connection test passed.";

    pub const SELECT_IMAP_JMAP_OR_POP_INCOMING: &str = "Select IMAP, JMAP, or POP3 for incoming mail";
}

pub mod cli {
    pub fn mcp_window_not_running(error: impl std::fmt::Display) -> String {
        format!("inboxctl is not running, or its [remote] socket is off: {error}")
    }

    pub fn timing_load_eval_apply(p0: impl std::fmt::Debug, p1: impl std::fmt::Debug, p2: impl std::fmt::Debug) -> String {
        format!("timing: load {p0:.1?}, eval {p1:.1?}, apply {p2:.1?}")
    }
    pub fn classified_candidate_message_s_rule_firings(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display, p3: impl std::fmt::Display, p4: impl std::fmt::Display) -> String {
        format!("classified {} of {p1}: {}, {}, {}", super::count(p0, "candidate message", "candidate messages"), super::count(p2, "rule firing", "rule firings"), super::count(p3, "conflict", "conflicts"), super::count(p4, "pending action", "pending actions"))
    }
    pub fn conflict_message(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("conflict on message {p0}: {p1}")
    }
    pub fn declared_folder_s_named_by_file(p0: impl std::fmt::Display) -> String {
        format!("declared {} named by `file` actions", super::count(p0, "folder", "folders"))
    }
    pub fn loaded_rule_s(p0: impl std::fmt::Display) -> String {
        format!("loaded {}", super::count(p0, "rule", "rules"))
    }
    pub fn synced_folder_s_missing_message_s(p0: impl std::fmt::Display, p1: impl std::fmt::Display, p2: impl std::fmt::Display, p3: impl std::fmt::Display, p4: impl std::fmt::Display, p5: impl std::fmt::Display) -> String {
        format!("synced {}: {}, refreshed flags on {p2}, removed {p3} deleted on the server, collected {}; the store now holds {p5}", super::count(p0, "folder", "folders"), super::count(p1, "missing message", "missing messages"), super::count(p4, "address", "addresses"))
    }
    pub fn forgot_stored_token(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("Forgot the token for {p0} ({p1}).")
    }
    pub fn open_this_browser_sign_n(p0: impl std::fmt::Display) -> String {
        format!("Open this in a browser to sign {p0} in:\n")
    }
    pub fn tags(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("tags of {p0}: {p1}")
    }
    pub fn store_path_already_fixed_at(p0: impl std::fmt::Display) -> String {
        format!("store path fixed at {p0}")
    }
    pub fn works_window_which_only_demo_build(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` needs a demo build: `task demo:build`")
    }

    pub fn not_duration(p0: impl std::fmt::Display) -> String {
        format!("`{p0}` is not a duration")
    }

    pub fn no_message_with_id(p0: impl std::fmt::Display) -> String {
        format!("no message with id {p0}")
    }

    pub fn no_account_called_configured(p0: impl std::fmt::Debug, p1: impl std::fmt::Display) -> String {
        format!("no account called {p0:?} (configured: {p1})")
    }

    pub fn neither_incoming_nor_outgoing(p0: impl std::fmt::Debug) -> String {
        format!("{p0:?} is neither incoming nor outgoing")
    }

    pub fn account_authenticates_with_both_halves_not(p0: impl std::fmt::Debug, p1: impl std::fmt::Display) -> String {
        format!("account {p0:?} authenticates with {p1} on both halves")
    }

    pub fn not_signed_run_inboxctl_cli_oauth(p0: impl std::fmt::Display) -> String {
        format!("not signed in; run `inboxctl-cli oauth login {p0}`")
    }

    pub fn server_s_could_not_reached(p0: impl std::fmt::Display) -> String {
        format!("Can't reach {}", super::count(p0, "server", "servers"))
    }

    pub fn mailbox_es(p0: impl std::fmt::Display) -> String {
        super::count(p0, "mailbox", "mailboxes")
    }

    pub fn s_server_does_not_use_oauth(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}'s {p1} server does not use OAuth")
    }

    pub fn query_references_undefined_list_s(p0: impl std::fmt::Display) -> String {
        format!("the query names address lists that don't exist: {p0}")
    }

    pub fn invalid_query(p0: impl std::fmt::Display) -> String {
        format!("invalid query: {p0}")
    }

    pub fn invalid_color_expected_rrggbb_or(p0: impl std::fmt::Display) -> String {
        format!("invalid color `{p0}`")
    }

    pub const USAGE_INBOXCTL_CLI_ADDRESSES_COLOR_ADDR: &str = "usage: inboxctl-cli addresses color <addr> <#rrggbb|->";

    pub fn unknown_addresses_subcommand(other: impl std::fmt::Display) -> String {
        format!("unknown addresses subcommand: {other}")
    }

    pub const USAGE_INBOXCTL_CLI_ADDRESSES_REAP_COLOR: &str = "usage: inboxctl-cli addresses [reap | color <addr> <#rrggbb|->]";

    pub const USAGE_INBOXCTL_CLI_SEARCH_QUERY: &str = "usage: inboxctl-cli search <query>";

    pub const USAGE_INBOXCTL_CLI_AUTOCONFIG_ADDRESS: &str = "usage: inboxctl-cli autoconfig <address>";

    pub fn unknown_oauth_subcommand(other: impl std::fmt::Display) -> String {
        format!("unknown oauth subcommand: {other}")
    }

    pub const USAGE_INBOXCTL_CLI_OAUTH_LOGIN_STATUS: &str = "usage: inboxctl-cli oauth <login|status|logout> [account] [incoming|outgoing]";

    pub const USAGE_INBOXCTL_CLI_SHOW_ID: &str = "usage: inboxctl-cli show <id>";

    pub const USAGE_INBOXCTL_CLI_TAG_ID_NAME: &str = "usage: inboxctl-cli tag <id> <[+]name|-name>...";

    pub fn unknown_command(other: impl std::fmt::Display) -> String {
        format!("unknown command: {other}")
    }

    pub const WINDOW_REFUSED: &str = "the window refused it";

    pub const USAGE_INBOXCTL_CLI_DB_PATH_COMMAND: &str = "usage: inboxctl-cli [--db <path>] <command>";

    pub const INBOXCTL_CLI_SOCK_PATH_REMOTE_COMMAND: &str = "       inboxctl-cli [--sock <path>] <remote command>";

    pub const XDG_DATA_HOME_INBOXCTL_NEVER_SYNCHRONIZED: &str = "                    $XDG_DATA_HOME/inboxctl; never synchronized";

    pub const INSTEAD_ONE_REMOTE_SOCKET_NAMES: &str = "                    instead of the default";

    pub const SYNC_FETCH_FIRST_ACCOUNT_IMAP_OR: &str = "  sync              fetch the first account (IMAP or JMAP) into the store";

    pub const LIST_QUERY_LIST_STORED_MESSAGES_NEWEST: &str = "  list [query]      list stored messages, newest first; the optional query";

    pub const USES_RULE_QUERY_LANGUAGE_WORDS_PHRASES: &str = "                    uses the rule query language (words, \"phrases\",";

    pub const FIELD_GLOB_FIELD_RE_FOLDER_TAG: &str = "                    field:glob, field:/re/, is:, in:Folder, tag:, ...)";

    pub const THREADED_QUERY_SAME_AS_LIST_BUT: &str = "  threaded [query]  same as list, but grouped by conversation thread";

    pub const SHOW_ID_SHOW_STORED_MESSAGE: &str = "  show <id>";

pub const CODES_IDS_OR_QUERY: &str = "  codes [<id>...|query] [--explain] [--misses] [--limit <n>]";

pub const CODES_RUN_DETECTOR_OVER_STORED_MAIL: &str = "                    run the verification code detector over stored mail, read-only;\n                    --explain lists every candidate and its score, --misses\n                    only the messages it found no code in";

pub const USAGE_INBOXCTL_CLI_CODES: &str = "usage: inboxctl-cli codes [<id>...|query] [--explain] [--misses] [--limit <n>]";

pub const CODES_LIMIT_NEEDS_A_NUMBER: &str = "--limit needs a number";

pub fn codes_unknown_flag(p0: impl std::fmt::Display) -> String {
    format!("unknown flag `{p0}`")
}

pub fn codes_summary(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
    format!("{p0} read, {p1} with a code")
}

pub fn codes_phrase(p0: impl std::fmt::Display) -> String {
    format!("code phrase: \"{p0}\"")
}

pub const CODES_NO_PHRASE: &str = "no code phrase, so nothing is offered";

pub fn codes_threshold(p0: impl std::fmt::Display) -> String {
    format!("offered when exactly one candidate scores {p0} or more")
}

pub const CODES_NO_CANDIDATES: &str = "no code-shaped values";

pub const REASON_SIX_DIGITS: &str = "six digits";
pub const REASON_LETTERS_AND_DIGITS: &str = "letters and digits";
pub const REASON_PHRASE_BEFORE: &str = "code phrase before";
pub const REASON_BARE_WORD_BEFORE: &str = "\"code\" before";
pub const REASON_PHRASE_AFTER: &str = "code phrase after";
pub const REASON_DISTRACTOR: &str = "order/invoice word nearer";
pub const REASON_SUBJECT: &str = "in the subject";
pub const REASON_OWN_LINE: &str = "own line";
pub const REASON_EMPHASIZED: &str = "set apart in the HTML";

    pub const CLASSIFY_RUN_RULES_FILE_OVER_ALL: &str = "  classify          run the rules file over all stored messages";

    pub const FOLDERS_LIST_FOLDERS_WITH_MESSAGE_COUNTS: &str = "  folders           list folders with message counts (flat)";

    pub const TREE_SHOW_FOLDER_HIERARCHY_WITH_MESSAGE: &str = "  tree              show the folder hierarchy with message counts";

    pub const TAGS_LIST_TAGS_WITH_MESSAGE_COUNTS: &str = "  tags              message counts per tag";

    pub const ADDRESSES_LIST_ADDRESS_BOOK_REAPED_FROM: &str = "  addresses         list the address book (reaped from stored messages)";

    pub const ADDRESSES_REAP_REBUILD_ADDRESS_BOOK_FROM: &str = "  addresses reap    rebuild the address book";

    pub const ADDRESSES_COLOR_ADDR_RRGGBB: &str = "  addresses color <addr> <#rrggbb|->";

    pub const SET_OR_WITH_CLEAR_ADDRESS_S: &str = "                    set (or with `-` clear) an address's display color";

    pub const CHECK_ACCOUNT_READ_CONFIGURATION_REPORT_WHAT: &str = "  check [account]   read the configuration and report what each account's";

    pub const CONNECTION_OPTIONS_AMOUNT_CONNECT_ALSO_DIALS: &str = "                    connection options amount to; --connect also dials them";

    pub const AUTOCONFIG_ADDRESS: &str = "  autoconfig <address>";

    pub const LOOK_ADDRESS_S_SERVERS_UP_PRINT: &str = "                    look the address's servers up and print the account";

    pub const BLOCK_PASTE_INTO_CONFIG_TOML: &str = "                    block to paste into config.toml";

    pub const OAUTH_LOGIN_ACCOUNT_INCOMING_OUTGOING: &str = "  oauth login <account> [incoming|outgoing]";

    pub const SIGN_THROUGH_BROWSER_STORE_REFRESH_TOKEN: &str = "                    sign in and store the refresh token";

    pub const OAUTH_STATUS_ACCOUNT: &str = "  oauth status [account]";

    pub const SAY_WHICH_OAUTH_ACCOUNTS_SIGNED: &str = "                    which accounts have signed in";

    pub const OAUTH_LOGOUT_ACCOUNT_INCOMING_OUTGOING: &str = "  oauth logout <account> [incoming|outgoing]";

    pub const FORGET_STORED_REFRESH_TOKEN: &str = "                    forget the refresh token";

    pub const REMOTE_COMMANDS_ANSWERED_BY_RUNNING_WINDOW: &str = "remote commands (answered by a running window):";

    pub const WAIT_UNTIL_WINDOW_ANSWERS_S_UNLESS: &str = "wait until the window answers (30s unless told otherwise)";

    pub const NO_ENABLED_ACCOUNTS_CONFIGURED: &str = "no enabled accounts configured";

    pub const NO_ACCOUNTS_CONFIGURED: &str = "no accounts configured";

    pub const ENDPOINTS_GIVEN_CONFIGURATION: &str = "           endpoints given in the configuration";

    pub const TOKEN_COMES_FROM_COMMAND: &str = "the token comes from a command";

    pub const SIGNED: &str = "signed in";

    pub fn client_id_comment(provider: impl std::fmt::Display) -> String {
        format!("# register your own client_id with {provider}")
    }

    pub const AUTH_PASSWORD: &str = "auth = \"password\"";

    pub const WAITING_PROVIDER_SEND_BROWSER_BACK: &str = "Waiting for the provider.";

    pub const SIGNED_REFRESH_TOKEN_STORED_THIS_WILL: &str = "Signed in. The refresh token is stored.";

    pub const TOKEN_FROM_COMMAND: &str = "token from a command";

    pub const NOT_SIGNED: &str = "not signed in";

    pub const NO_ACCOUNT_USES_OAUTH: &str = "no account uses OAuth";

    pub const STORE_SELECTED_WITH_DB_NOT_SYNCHRONIZED: &str = "a store selected with --db is not synchronized";

    pub const STORE_EMPTY_RUN_INBOXCTL_CLI_SYNC: &str = "store is empty — run `inboxctl-cli sync` first";

    pub const NO_MATCHES: &str = "no matches";

    pub const NON_EMPTY_THREAD: &str = "non-empty thread";

    pub const NO_RULES_CONFIGURED_CONFIG_INBOXCTL_RULES: &str = "no rules (~/.config/inboxctl/rules)";

    pub fn warning_on_message(id: impl std::fmt::Display, warning: impl std::fmt::Display) -> String {
        format!("warning on message {id}: {warning}")
    }

    pub fn archived_count(moved: impl std::fmt::Display) -> String {
        format!("archived {} (server moves queued)", super::count(moved, "message", "messages"))
    }

    pub fn moved_count(moved: impl std::fmt::Display) -> String {
        format!("moved {} (server moves queued)", super::count(moved, "message", "messages"))
    }

    pub fn deleted_count(deleted: impl std::fmt::Display) -> String {
        format!("permanently deleted {} (server deletes queued)", super::count(deleted, "message", "messages"))
    }

    pub const NO_FOLDERS_RUN_INBOXCTL_CLI_CLASSIFY: &str = "no folders — run `inboxctl-cli classify` first";

    pub const NO_TAGS_RUN_INBOXCTL_CLI_CLASSIFY: &str = "no tags — run `inboxctl-cli classify` first";

    pub const ADDRESS_BOOK_EMPTY_RUN_INBOXCTL_CLI: &str = "address book is empty — run `inboxctl-cli addresses reap` first";

    pub fn reaped_count(count: impl std::fmt::Display) -> String {
        format!("collected {}", super::count(count, "address", "addresses"))
    }

    pub fn color_cleared(addr: impl std::fmt::Display) -> String {
        format!("{addr}: color cleared")
    }

    pub const NO_TEXT_BODY_STORED: &str = "(no text body stored)";
}

pub mod identities {
    pub fn reply_line_stray_brace(p0: usize) -> String {
        format!("`}}` at {p0} closes no field; write `}}}}` for a brace")
    }

    pub fn reply_line_unclosed_field(p0: usize) -> String {
        format!("the field opened at {p0} is never closed; write `{{{{` for a brace")
    }

    pub fn reply_line_unknown_field(p0: impl std::fmt::Debug) -> String {
        format!("unknown field {p0:?}, expected sender, name, address, subject, date or date:<strftime>")
    }

    pub fn reply_line_date_format(p0: impl std::fmt::Debug, p1: impl std::fmt::Display) -> String {
        format!("date format {p0:?}: {p1}")
    }

    pub fn inherit_not_names(p0: impl std::fmt::Display) -> String {
        format!("{p0}.inherit: expected an identity name or a list of them")
    }

    pub fn inherit_unknown(p0: impl std::fmt::Display, p1: impl std::fmt::Debug) -> String {
        format!("{p0}.inherit: no identity is named {p1:?}")
    }

    pub fn inherit_cycle(p0: impl std::fmt::Display, p1: impl std::fmt::Display) -> String {
        format!("{p0}.inherit: inherits from itself through {p1}")
    }
}

pub mod mcp {
    //! What the MCP server tells an agent, and what the passphrase file's
    //! editor tells the reader.

    pub fn on_line(line: usize, message: impl std::fmt::Display) -> String {
        format!("line {line}: {message}")
    }

    pub const NOT_A_BLOCK: &str = "expected `[[config]]` blocks";
    pub const NOT_A_SECTION: &str = "expected a section of `\"key\" = \"value\"` lines";
    pub const NOT_A_TIME: &str = "a first use is a time like \"2026-01-31T09:30:00Z\"";

    pub fn is_text(key: &str) -> String {
        format!("`{key}` is written in quotes")
    }

    pub fn is_true_or_false(key: &str) -> String {
        format!("`{key}` is true or false")
    }

    pub fn search_does_not_parse(error: impl std::fmt::Display) -> String {
        format!("the search does not parse: {error}")
    }

    pub const ATTACHMENTS_NOT_ALLOWED: &str = "The passphrases given do not allow reading this message's attachments.";
    pub const NO_PASSPHRASE: &str = "Give at least one passphrase. Ask the user for one.";
    pub const PASSPHRASE_OPENS_NOTHING: &str =
        "A passphrase given opens nothing: it is wrong, or it expired 30 minutes after its first use. Ask the user for a new one.";
    pub const NO_INSTALLATION_ID: &str =
        "This installation has no id to unseal the passphrases with; its cache directory cannot be written.";
    pub const SEALED_FOR_ANOTHER: &str =
        "The passphrase file was sealed by another installation and cannot be read. Open `c m` and write the passphrases again.";

    pub fn no_such_tool(name: &str) -> String {
        format!("inboxctl has no tool `{name}`")
    }

    pub fn list_of_text(key: &str) -> String {
        format!("`{key}` is a list of strings")
    }

    pub fn list_of_ids(key: &str) -> String {
        format!("`{key}` is a list of message ids, which are integers")
    }

    pub fn list_of_objects(key: &str) -> String {
        format!("`{key}` is a list of objects, one per item")
    }


    pub fn id_or_message_id(key: &str) -> String {
        format!("`{key}` is a message id or a Message-ID")
    }

    pub const NO_TAGS: &str = "Name a tag to add or to remove.";
    pub const READ_IS_TRUE_OR_FALSE: &str = "`read` is true or false.";
    pub const FLAGGED_IS_TRUE_OR_FALSE: &str = "`flagged` is true or false.";
    pub const NO_FOLDER: &str = "Name the folder to move to.";

    pub fn no_folder_in(folder: &str, account: &str) -> String {
        format!("Account {account} has no folder {folder:?}; nothing was moved. list_folders names its folders.")
    }

    pub const NO_IDENTITY: &str = "No enabled account has an identity to write as.";

    pub fn no_identity_named(wanted: &str) -> String {
        format!("No identity is named or sends as {wanted:?}. list_identities names them.")
    }

    pub fn no_account_for_draft(draft_id: &str) -> String {
        format!("The account draft {draft_id} belongs to is no longer configured; name `from` to move it to another.")
    }

    pub const REPLIES_NEED_THE_WINDOW: &str = "This build has no window, and replies are written by the window's code.";

    pub fn no_settings_file(name: &str) -> String {
        format!("No settings file is called {name:?}: use \"config\", \"rules\", \"display_rules\" or \"address_list:NAME\".")
    }

    pub fn bad_regex_line(line: usize) -> String {
        format!("line {line}: not a regular expression")
    }

    pub const NO_DOWNLOADS_FOLDER: &str = "There is no Downloads folder or home directory to save to.";
    pub const ATTACHMENT_TOO_LARGE: &str = "Larger than 8 MB; call again with `save` to write it to the Downloads folder.";

    pub fn no_topic(name: &str) -> String {
        format!("No documentation topic is called {name:?}; call read_documentation with no topics to list them.")
    }

    pub fn no_text_for(name: &str) -> String {
        format!("{name:?} has no `text` to write")
    }

    pub const ONE_SOURCE_PER_ATTACHMENT: &str =
        "Give each attachment exactly one of `path`, `text` or `base64`. Nothing was saved for this draft.";
    pub const ATTACHMENT_NEEDS_A_NAME: &str =
        "An attachment given as `text` or `base64` needs a `file_name`. Nothing was saved for this draft.";

    pub fn path_not_absolute(path: &str) -> String {
        format!("{path:?} is not a full path. Give the path from the root. Nothing was saved for this draft.")
    }

    pub fn cannot_read_file(path: &str, error: impl std::fmt::Display) -> String {
        format!("Can't read {path:?}: {error}. Nothing was saved for this draft.")
    }

    pub fn not_base64(file_name: &str) -> String {
        format!("The `base64` of {file_name:?} is not base64. Nothing was saved for this draft.")
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_count_of_one_takes_the_singular_noun() {
        assert_eq!(super::count(1usize, "message", "messages"), "1 message");
        assert_eq!(super::count(0u64, "message", "messages"), "0 messages");
        assert_eq!(super::count(21i64, "message", "messages"), "21 messages");
    }
}

