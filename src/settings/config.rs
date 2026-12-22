//! Application configuration.
//!
//! The embedded `config.toml` is a documented template: `##:` lines carry
//! the prose for an option and `#:` lines carry the TOML, either the value
//! the release ships or an example of an option that has no value until the
//! reader gives it one. On every startup the template is merged into the
//! reader's file at `$XDG_CONFIG_HOME/inboxctl/config.toml` (`~/.config`
//! when the variable is unset) and the result is written back, so an option
//! a release added arrives in their file with its explanation while their
//! values, their ordering and their own `#` notes stay where they put them.
//! The merged document is the configuration; there is no second overlay
//! pass. The template is also materialized to
//! `<config dir>/inboxctl.default.toml` for reference, and the editor
//! support files (Kakoune highlighters) to `<config dir>/inboxctl/editor/`.

use std::error::Error;
use std::fs;
use std::path::PathBuf;

use serde::Deserialize;

use crate::content::email::Account;
use crate::shared::config_file::Step;

/// Documented default configuration shipped with the binary.
const DEFAULT_CONFIG: &str = include_str!("../../config.toml");

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Config {
    pub general: General,
    pub ui: Ui,
    pub keyboard: Keyboard,
    /// The keys the main window's commands answer to, as written; read by
    /// [`crate::settings::keybindings::Bindings::from_table`]. A file written before
    /// the section existed takes every key from the embedded defaults.
    #[serde(default)]
    pub keys: toml::Table,
    /// The control socket. A file written before there was one still
    /// loads: the embedded defaults supply the whole section.
    #[serde(default)]
    pub remote: Remote,
    /// The numbered flags, keyed by their digit. A digit left out keeps its
    /// default name and color.
    #[serde(default)]
    pub flags: std::collections::BTreeMap<String, Flag>,
    #[serde(default)]
    pub accounts: Vec<Account>,
}

/// What one numbered flag is called and how it is drawn.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Flag {
    /// The name `flag:<name>` matches; the digit stands as its own name
    /// when this is left out.
    #[serde(default)]
    pub name: Option<String>,
    /// A `#rrggbb` color, or a palette name the theme defines.
    #[serde(default)]
    pub color: Option<String>,
}

impl Config {
    /// Hands the configured flags to the registry the query language, the
    /// message list and the hint sheet read.
    pub fn apply_flags(&self) {
        crate::flags::set_flags(self.flags.iter().filter_map(|(digit, flag)| {
            Some((digit.trim().parse::<u8>().ok()?, flag.name.clone(), flag.color.clone()))
        }));
    }
}

/// Which Option key composes characters (AltGr) rather than acting as the
/// Alt modifier for chords. On a Polish layout AltGr-Z types "ż"; the same
/// physical press read as Alt would instead be the Alt-Z chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AltGr {
    /// Both Option keys are Alt; nothing composes.
    None,
    Left,
    Right,
    /// Both Option keys compose; no Alt chords.
    Both,
}

/// Where a new message, a reply and a forward are written.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ComposeMail {
    /// A window of its own, one per message being written.
    Window,
    /// The main window's message pane, in place of the message being
    /// read. One message is written at a time.
    Pane,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
pub struct Keyboard {
    pub altgr: AltGr,
}

/// The Unix socket the window is driven and questioned over.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Remote {
    /// Whether the socket is opened at all. A window that does not open
    /// one cannot be reached by `inboxctl-cli` or by an MCP client.
    pub enabled: bool,
    /// Where it is opened. Empty is the default place under the state
    /// directory; `--sock` on the command line overrides whatever is
    /// written here.
    pub socket: String,
}

impl Default for Remote {
    fn default() -> Self {
        Remote { enabled: true, socket: String::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct General {
    pub poll_interval_secs: u64,
    /// Command line of the editor that opens the rules, display-rules and
    /// settings files. Unset (or blank) keeps the built-in editor windows.
    #[serde(default)]
    pub editor: Option<String>,
    /// Whether a verification code an action program reports is handed to
    /// the system, so a browser can offer it where a code is asked for.
    /// A file written before the key existed hands them over.
    #[serde(default = "default_true")]
    pub verification_codes: bool,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Ui {
    /// Name of the theme the windows are drawn in: a built-in one, or a
    /// file the reader wrote in the themes directory (see `gui::theme`).
    pub theme: String,
    /// Prevent HTML messages from loading embedded and remote images until
    /// the reader explicitly allows them for that message.
    pub block_images: bool,
/// Drop the source off images an HTML message sizes one pixel square,
/// whatever `block_images` and the per-message button say. Such a tag
/// carries no picture; fetching it is how the sender learns the
/// message was opened.
pub block_1px: bool,
    /// Lines the message view scrolls per Alt-J/Alt-K press.
    pub scroll_step_lines: u32,
    /// Whether a message is written in a window of its own or in the
    /// message pane.
    pub compose_mail: ComposeMail,
    /// Whether Send asks before the message goes. Off, Enter on Send and a
    /// click on it send at once. A file written before the key existed
    /// asks.
    #[serde(default = "default_true")]
    pub confirm_send: bool,
    /// Whether closing a composer with something written in it asks to
    /// save the draft or discard the message. Off, the close discards
    /// unasked. A file written before the key existed asks.
    #[serde(default = "default_true")]
    pub confirm_discard: bool,
    /// `strftime` format the clock in the Folders title bar is written in.
    /// Blank leaves the title bar without one.
    pub clock_format: String,
    /// Folders a separating line is drawn above, each named the way the
    /// folder tree spells it (`Archive`, `Work/Clients`). The line follows
    /// the folder wherever the reader orders it, and reaches every account
    /// holding a folder of that name as well as the folders rules file mail
    /// into, which belong to no account. A file written while this key sat
    /// under `[accounts.ui]` is read from there.
    #[serde(default)]
    pub separators: Vec<String>,
    /// How the panes are arranged, written in the expression
    /// [`crate::settings::layout_spec`] reads. Unset keeps the arrangement the
    /// window opens in, or the one an older version's `o 3` was left on.
    #[serde(default)]
    pub layout: Option<String>,
    pub message_list_format: Vec<MessageListColumn>,
    pub message_list_date_format: String,
    pub font: Font,
}

/// A field, or several fields sharing a column without a padding gap.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum MessageListColumn {
    Field(String),
    Group(Vec<String>),
}

impl MessageListColumn {
    pub fn fields(&self) -> &[String] {
        match self {
            Self::Field(field) => std::slice::from_ref(field),
            Self::Group(fields) => fields,
        }
    }
}

/// The name a custom message-list column carries, for a field written
/// `:name`: a column the list leaves empty until a display rule's
/// `column` action puts text in it. Names are compared in lower case, so
/// the configuration and the rules file need not agree on capitals.
pub fn custom_column_name(field: &str) -> Option<String> {
    let name = field.strip_prefix(':')?;
    let named = !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    named.then(|| name.to_ascii_lowercase())
}

impl Ui {
    /// The custom columns the format asks for, in the order they are drawn.
    pub fn custom_columns(&self) -> Vec<String> {
        self.message_list_format
            .iter()
            .flat_map(MessageListColumn::fields)
            .filter_map(|field| custom_column_name(field.strip_prefix('-').unwrap_or(field)))
            .collect()
    }

    fn validate_message_list(&self) -> Result<(), String> {
        let mut seen = std::collections::HashSet::new();
        for column in &self.message_list_format {
            if column.fields().is_empty() {
                return Err(crate::labels::config::MESSAGE_LIST_FORMAT_GROUP_MUST_CONTAIN.into());
            }
            for field in column.fields() {
                let name = field.strip_prefix('-').unwrap_or(field);
                let custom = custom_column_name(name);
                if custom.is_none()
                    && !matches!(name, "unread" | "flag" | "date" | "from" | "subject" | "folder" | "attachment" | "db_id" | "|")
                {
                    return Err(crate::labels::config::message_list_format_unknown_field(field));
                }
                if name == "|" && (field != "|" || matches!(column, MessageListColumn::Group(_))) {
                    return Err(crate::labels::config::MESSAGE_LIST_FORMAT_MUST_SEPARATE_ENTRY.into());
                }
                let key = custom.map_or_else(|| name.to_string(), |name| format!(":{name}"));
                if !seen.insert(key) {
                    return Err(crate::labels::config::message_list_format_repeated_field(name));
                }
            }
        }
        chrono::format::StrftimeItems::new(&self.message_list_date_format)
            .parse()
            .map_err(crate::labels::config::message_list_date_format)?;
        Ok(())
    }
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Font {
    /// Families in preference order; the first one installed wins. The
    /// platform default (monospace) is the implicit last resort, so an
    /// empty list still renders.
    pub families: Vec<String>,
    pub size: f32,
}

impl Config {
    /// Loads configuration: the shipped template merged into the reader's
    /// file, which is written back so the file holds every option this
    /// release documents. Materializes the template and the editor support
    /// files on the way. A file that cannot be merged is left alone and the
    /// error is returned, so a startup that fails never rewrites it.
    pub fn load() -> Result<Self, Box<dyn Error>> {
        crate::shared::config_file::materialize_template(DEFAULT_CONFIG)?;
        materialize_editor_support()?;

        let path = user_config_path()?;
        let user = fs::read_to_string(&path).unwrap_or_default();
        let (config, merged, errors) = Self::merge_user_toml_lenient(&user)?;
        if !errors.is_empty() {
            // The reader's file is theirs to fix; writing the merge back
            // would drop the lines that were left out.
            crate::debug_log!(
                "{}",
                crate::labels::diagnostics::settings_lines_skipped(path.display(), errors.join("\n"))
            );
        } else if merged != user {
            crate::shared::config_file::write_atomically(&path, &merged)?;
        }
        Ok(config)
    }

    /// The arrangement of the panes the settings ask for, and `None` when
    /// they ask for nothing. A blank line counts as nothing, so the key
    /// can be emptied without being deleted.
    pub fn layout(&self) -> Result<Option<crate::settings::layout_spec::Layout>, String> {
        let source = self.ui.layout.as_deref().unwrap_or("").trim();
        if source.is_empty() {
            return Ok(None);
        }
        crate::settings::layout_spec::Layout::parse(source)
            .map(Some)
            .map_err(|error| format!("layout: {error}"))
    }

    /// The configured editor, or `None` when the key is unset, blank, or
    /// names one of the editors that run inside the pane.
    pub fn editor_command(&self) -> Option<EditorCommand> {
        match self.editor_choice() {
            EditorChoice::External(command) => Some(command),
            EditorChoice::Builtin | EditorChoice::Emacs
            | EditorChoice::Kakoune(_)
            | EditorChoice::Neovim(_) => None,
        }
    }

    /// Which editor the rules, display-rules and settings files open in.
    pub fn editor_choice(&self) -> EditorChoice {
        EditorChoice::parse(self.general.editor.as_deref())
    }

    /// The template merged into the given user-file text. The Settings
    /// window validates edits through this before writing them.
    pub fn from_user_toml(user: &str) -> Result<Self, Box<dyn Error>> {
        Ok(Self::merge_user_toml(user)?.0)
    }

    /// The configuration the given user-file text yields, together with the
    /// text that file should hold now. A value of the wrong type is refused
    /// here, so nothing is written back over the reader's own spelling of it.
    pub fn merge_user_toml(user: &str) -> Result<(Self, String), Box<dyn Error>> {
        let (config, text, errors) = Self::merge_user_toml_lenient(user)?;
        if errors.is_empty() { Ok((config, text)) } else { Err(errors.join("\n").into()) }
    }

    /// [`Config::from_user_toml`] that keeps what can be read: the
    /// configuration, and the report on what was left out of it (empty
    /// when nothing was).
    pub fn from_user_toml_lenient(user: &str) -> Result<(Self, String), Box<dyn Error>> {
        let (config, _, errors) = Self::merge_user_toml_lenient(user)?;
        Ok((config, errors.join("\n")))
    }

    /// The configuration the given user-file text yields, the text that
    /// file should hold now, and one report per mistake in it. A mistake
    /// costs what it was written on, not the file: a line that is not TOML
    /// or a value that cannot be read falls back to the template, a layout
    /// or message-list format that cannot be read to the shipped one, and
    /// an account whose connection options cannot work is switched off.
    /// An error is returned only where the template itself is at fault.
    pub fn merge_user_toml_lenient(user: &str) -> Result<(Self, String, Vec<String>), Box<dyn Error>> {
        let user = &drop_telemetry(&migrate_key_lists(user));
        let (text, mut errors) = crate::shared::config_file::merge_template_lenient(DEFAULT_CONFIG, user)?;
        let mut value: toml::Value = toml::from_str(&text)?;
        migrate_legacy_accounts(&mut value);
        errors.extend(resolve_identity_inheritance(&mut value));
        let mut config = deserialize_repairing(value, user, &mut errors)?;
        // A layout that cannot be read is reported where it was written,
        // in place of opening a window with no panes in it.
        if let Err(error) = config.layout() {
            errors.push(located(user, &[Step::Key("ui".into()), Step::Key("layout".into())], error));
            config.ui.layout = None;
        }
        if let Err(error) = config.ui.validate_message_list() {
            let at = [Step::Key("ui".into()), Step::Key("message_list_format".into())];
            errors.push(located(user, &at, error));
            let shipped = Self::from_user_toml("")?;
            config.ui.message_list_format = shipped.ui.message_list_format;
            config.ui.message_list_date_format = shipped.ui.message_list_date_format;
        }
        // A key that cannot be read, or that two commands share, is reported
        // on the line it is written; the window binds what it can.
        for problem in crate::settings::keybindings::Bindings::from_table(&config.keys).1 {
            errors.push(located(user, &problem.path, problem.message));
        }
        // A connection option that cannot work is reported here, while the
        // reader is looking at the file, instead of inside a
        // synchronization thread an hour later. A disabled account is not
        // checked: it is switched off precisely because it is unfinished.
        for (index, account) in config.accounts.iter_mut().enumerate() {
            if !account.enabled {
                continue;
            }
            if let Err(error) = account.validate() {
                errors.push(located(user, &[Step::Key("accounts".into()), Step::Index(index)], error));
                account.enabled = false;
            }
        }
        Ok((config, text, errors))
    }
}

/// `message` headed by the line of `user` the value at `path` is written
/// on, where the reader wrote one.
fn located(user: &str, path: &[Step], message: impl std::fmt::Display) -> String {
    match crate::shared::config_file::span_of(user, path) {
        Some(span) => format!("line {}: {message}", crate::shared::config_file::line_at(user, span.start) + 1),
        None => message.to_string(),
    }
}

/// The configuration `value` holds. A value the program cannot read is put
/// back to what the template ships, or taken out where the template has
/// nothing there, and reported on the reader's line. A table left missing
/// a key it needs goes the same way, so a broken account drops out and the
/// other accounts stay.
fn deserialize_repairing(mut value: toml::Value, user: &str, errors: &mut Vec<String>) -> Result<Config, Box<dyn Error>> {
    let mut shipped: Option<toml::Value> = None;
    let mut reported: Option<Vec<Step>> = None;
    loop {
        let text = toml::to_string(&value)?;
        let error = match toml::from_str::<Config>(&text) {
            Ok(config) => return Ok(config),
            Err(error) => error,
        };
        let Some(path) = error
            .span()
            .and_then(|span| crate::shared::config_file::path_at(&text, span.start))
            .filter(|path| !path.is_empty())
        else {
            return Err(error.message().to_string().into());
        };
        // Taking a value out can leave its table short of a key; that is
        // the same mistake, already reported.
        if !reported.as_ref().is_some_and(|last| last.starts_with(&path)) {
            let message = format!("{}: {}", crate::shared::config_file::dotted(&path), error.message().trim());
            errors.push(located(user, &path, message));
            reported = Some(path.clone());
        }
        if shipped.is_none() {
            shipped = Some(toml::from_str(&crate::shared::config_file::merge_template(DEFAULT_CONFIG, "")?)?);
        }
        if !repair(&mut value, shipped.as_ref().expect("read above"), &path) {
            return Err(error.message().to_string().into());
        }
    }
}

/// Puts the value at `path` back to the one `shipped` has there, or takes
/// it out where `shipped` has none or the same one. False where there is
/// nothing to change.
fn repair(value: &mut toml::Value, shipped: &toml::Value, path: &[Step]) -> bool {
    let Some((leaf, parent)) = path.split_last() else { return false };
    let default = value_at(shipped, path).cloned();
    let Some(parent) = value_at_mut(value, parent) else { return false };
    match (parent, leaf) {
        (toml::Value::Table(table), Step::Key(key)) => match default {
            Some(default) if table.get(key) != Some(&default) => {
                table.insert(key.clone(), default);
                true
            }
            _ => table.remove(key).is_some(),
        },
        (toml::Value::Array(array), Step::Index(index)) if *index < array.len() => {
            array.remove(*index);
            true
        }
        _ => false,
    }
}

fn value_at<'a>(value: &'a toml::Value, path: &[Step]) -> Option<&'a toml::Value> {
    path.iter().try_fold(value, |value, step| match step {
        Step::Key(key) => value.as_table()?.get(key),
        Step::Index(index) => value.as_array()?.get(*index),
    })
}

fn value_at_mut<'a>(value: &'a mut toml::Value, path: &[Step]) -> Option<&'a mut toml::Value> {
    path.iter().try_fold(value, |value, step| match step {
        Step::Key(key) => value.as_table_mut()?.get_mut(key),
        Step::Index(index) => value.as_array_mut()?.get_mut(*index),
    })
}

/// Rewrites an account block written by a version that numbered its
/// accounts into the shape this one reads: `display_name` becomes `name`,
/// the number goes (the name is the identity now), `hidden_folders` moves
/// under `[accounts.ui]`, and `separators` — which names folder paths and
/// never belonged to one account — moves up to `[ui]`. A file already in the
/// current shape is left untouched, so this runs on every load and is felt
/// only once.
/// `[keys]` as the release before this one wrote it: a list of keys per
/// command, and `mark.view_prefix`. A list becomes its first key (`""` when
/// empty) and the prefix its new name, so the file merges without a type
/// mismatch. Text with nothing to change comes back as it was.
fn migrate_key_lists(user: &str) -> String {
    let Ok(mut document) = user.parse::<toml_edit::DocumentMut>() else {
        return user.to_string();
    };
    let Some(keys) = document.get_mut("keys").and_then(toml_edit::Item::as_table_like_mut) else {
        return user.to_string();
    };
    let mut changed = false;
    fn first_key(item: &mut toml_edit::Item, changed: &mut bool) {
        let Some(list) = item.as_array() else { return };
        let first = list.iter().find_map(|value| value.as_str()).unwrap_or("").to_string();
        let decor = item.as_value().map(|value| value.decor().clone());
        let mut value = toml_edit::Value::from(first);
        if let Some(decor) = decor {
            *value.decor_mut() = decor;
        }
        *item = toml_edit::Item::Value(value);
        *changed = true;
    }
    for (name, item) in keys.iter_mut() {
        match item.as_table_like_mut() {
            Some(table) => {
                if name == "mark"
                    && !table.contains_key("mark_all_prefix")
                    && let Some(old) = table.remove("view_prefix")
                {
                    table.insert("mark_all_prefix", old);
                    changed = true;
                }
                for (_, inner) in table.iter_mut() {
                    first_key(inner, &mut changed);
                }
            }
            None => first_key(item, &mut changed),
        }
    }
    if changed { document.to_string() } else { user.to_string() }
}

/// `[telemetry]` switched events that are no longer sent. The section
/// leaves the reader's file with the comments that described them.
fn drop_telemetry(user: &str) -> String {
    let Ok(mut document) = user.parse::<toml_edit::DocumentMut>() else {
        return user.to_string();
    };
    if document.remove("telemetry").is_none() {
        return user.to_string();
    }
    document.to_string()
}

fn migrate_legacy_accounts(config: &mut toml::Value) {
    let mut separators = Vec::new();
    if let Some(accounts) = config.get_mut("accounts").and_then(toml::Value::as_array_mut) {
        for account in accounts {
            let Some(table) = account.as_table_mut() else { continue };
            if let Some(name) = table.remove("display_name")
                && !table.contains_key("name")
            {
                table.insert("name".to_string(), name);
            }
            table.remove("id");
            if let Some(value) = table.remove("hidden_folders") {
                let ui = table
                    .entry("ui")
                    .or_insert_with(|| toml::Value::Table(toml::value::Table::new()));
                if let Some(ui) = ui.as_table_mut()
                    && !ui.contains_key("hidden_folders")
                {
                    ui.insert("hidden_folders".to_string(), value);
                }
            }
            // Both the shape that held it on the account and the one that
            // held it under `[accounts.ui]`.
            take_separators(table.remove("separators"), &mut separators);
            if let Some(ui) = table.get_mut("ui").and_then(toml::Value::as_table_mut) {
                take_separators(ui.remove("separators"), &mut separators);
            }
        }
    }
    if separators.is_empty() {
        return;
    }
    // A list already written under `[ui]` speaks for the reader and is what
    // the accounts' lists are being replaced by, so it wins outright.
    let ui = match config.get_mut("ui") {
        Some(toml::Value::Table(ui)) => ui,
        _ => return,
    };
    let empty = ui
        .get("separators")
        .and_then(toml::Value::as_array)
        .is_none_or(|paths| paths.is_empty());
    if empty {
        ui.insert("separators".to_string(), toml::Value::Array(separators));
    }
}

/// Fills every identity with what the identities its `inherit` names say
/// and it does not. `inherit` is a name or a list of names; a name is
/// looked for among the same account's identities first and every other
/// account's after. Where parents disagree the one listed first wins, and
/// the identity's own keys win over all of them — `options` key by key.
/// A parent is read with its own inheritance already filled in.
///
/// An identity another one inherits from may leave `from` out. It is a
/// template, not an address to send as, and it is taken off the list.
///
/// An identity whose `inherit` cannot be followed keeps only what it says
/// itself; what went wrong is returned, one report per identity.
fn resolve_identity_inheritance(config: &mut toml::Value) -> Vec<String> {
    let mut errors = Vec::new();
    let Some(accounts) = config.get_mut("accounts").and_then(toml::Value::as_array_mut) else {
        return errors;
    };
    // Every identity as the file wrote it, so a parent is read from what
    // was written and not from a copy already filled.
    let written: Vec<(String, Vec<toml::value::Table>)> = accounts
        .iter()
        .map(|account| {
            let name = account.get("name").and_then(toml::Value::as_str).unwrap_or_default();
            let identities = account
                .get("identities")
                .and_then(toml::Value::as_array)
                .map(|list| list.iter().filter_map(|identity| identity.as_table().cloned()).collect())
                .unwrap_or_default();
            (name.to_string(), identities)
        })
        .collect();
    let named_as_parent: std::collections::HashSet<&str> = written
        .iter()
        .flat_map(|(_, identities)| identities.iter())
        .filter_map(|identity| identity.get("inherit"))
        .flat_map(|inherit| match inherit {
            toml::Value::String(name) => vec![name.as_str()],
            toml::Value::Array(names) => names.iter().filter_map(toml::Value::as_str).collect(),
            _ => Vec::new(),
        })
        .collect();
    if named_as_parent.is_empty() && !written.iter().any(|(_, list)| list.iter().any(|i| i.contains_key("inherit"))) {
        return errors;
    }
    for (index, account) in accounts.iter_mut().enumerate() {
        let Some(list) = account.get_mut("identities").and_then(toml::Value::as_array_mut) else { continue };
        let mut filled = Vec::with_capacity(list.len());
        for identity in &written[index].1 {
            let identity = match inherited_identity(&written, index, identity, &mut Vec::new()) {
                Ok(identity) => identity,
                Err(error) => {
                    errors.push(error);
                    let mut own = identity.clone();
                    own.remove("inherit");
                    own
                }
            };
            let name = identity.get("name").and_then(toml::Value::as_str).unwrap_or_default();
            if !identity.contains_key("from") && named_as_parent.contains(name) {
                continue;
            }
            filled.push(toml::Value::Table(identity));
        }
        *list = filled;
    }
    errors
}

/// One identity with its parents' keys under its own. `chain` is the
/// names being filled on the way here, which is how a loop is caught.
fn inherited_identity(
    written: &[(String, Vec<toml::value::Table>)],
    account: usize,
    identity: &toml::value::Table,
    chain: &mut Vec<String>,
) -> Result<toml::value::Table, String> {
    let name = identity.get("name").and_then(toml::Value::as_str).unwrap_or_default().to_string();
    let at = format!("accounts.{}.identities.{name}", written[account].0);
    let parents: Vec<String> = match identity.get("inherit") {
        None => Vec::new(),
        Some(toml::Value::String(parent)) => vec![parent.clone()],
        Some(toml::Value::Array(parents)) => parents
            .iter()
            .map(|parent| parent.as_str().map(str::to_string))
            .collect::<Option<_>>()
            .ok_or_else(|| crate::labels::identities::inherit_not_names(&at))?,
        Some(_) => return Err(crate::labels::identities::inherit_not_names(&at)),
    };
    let mut filled = identity.clone();
    filled.remove("inherit");
    chain.push(name);
    for parent in parents {
        if chain.contains(&parent) {
            let path = format!("{} → {parent}", chain.join(" → "));
            return Err(crate::labels::identities::inherit_cycle(&at, path));
        }
        let (parent_account, parent_identity) = find_identity(written, account, &parent)
            .ok_or_else(|| crate::labels::identities::inherit_unknown(&at, &parent))?;
        let parent_filled = inherited_identity(written, parent_account, parent_identity, chain)?;
        fill_missing(&mut filled, parent_filled);
    }
    chain.pop();
    Ok(filled)
}

/// The identity called `name`: the same account's first, any other's after.
fn find_identity<'a>(
    written: &'a [(String, Vec<toml::value::Table>)],
    account: usize,
    name: &str,
) -> Option<(usize, &'a toml::value::Table)> {
    let named = |index: usize| {
        written[index]
            .1
            .iter()
            .find(|identity| identity.get("name").and_then(toml::Value::as_str) == Some(name))
            .map(|identity| (index, identity))
    };
    named(account).or_else(|| (0..written.len()).filter(|&index| index != account).find_map(named))
}

/// Puts under `into` every key of `from` it lacks, table by table.
fn fill_missing(into: &mut toml::value::Table, from: toml::value::Table) {
    for (key, value) in from {
        match (into.get_mut(&key), value) {
            (None, value) => {
                into.insert(key, value);
            }
            (Some(toml::Value::Table(mine)), toml::Value::Table(theirs)) => fill_missing(mine, theirs),
            (Some(_), _) => {}
        }
    }
}

/// Collects one account's separator list, keeping the order the accounts are
/// written in and dropping a path a previous account already named: two
/// accounts asking for a line above the same folder ask for one line.
fn take_separators(value: Option<toml::Value>, into: &mut Vec<toml::Value>) {
    let Some(toml::Value::Array(paths)) = value else { return };
    for path in paths {
        if !into.contains(&path) {
            into.push(path);
        }
    }
}

/// The account numbers a config file written before named accounts gave
/// out, paired with what it called them. This is the only record of which
/// account a stored `account_id` stood for, which is why the store reaches
/// for it while renaming its rows. An unreadable or already-migrated file
/// yields nothing, and the store falls back to leaving those rows for the
/// next sync to clear.
pub fn legacy_account_names() -> Vec<(i64, String)> {
    let Ok(path) = user_config_path() else { return Vec::new() };
    let Ok(text) = fs::read_to_string(path) else { return Vec::new() };
    let Ok(value) = text.parse::<toml::Value>() else { return Vec::new() };
    let Some(accounts) = value.get("accounts").and_then(toml::Value::as_array) else {
        return Vec::new();
    };
    accounts
        .iter()
        .filter_map(|account| {
            let id = account.get("id")?.as_integer()?;
            let name = account
                .get("display_name")
                .or_else(|| account.get("name"))?
                .as_str()?
                .to_string();
            Some((id, name))
        })
        .collect()
}

/// Where the shipped syntax definitions land, so a `source` line in the
/// editor's own config can pick them up.
pub fn editor_support_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("editor"))
}

/// Writes the shipped syntax definitions out, overwriting older copies the
/// way `inboxctl.default.toml` is rewritten on every startup.
pub fn materialize_editor_support() -> Result<(), Box<dyn Error>> {
    let dir = editor_support_dir()?;
    fs::create_dir_all(&dir)?;
    for (name, content) in crate::editor_support::FILES {
        fs::write(dir.join(name), content)?;
    }
    Ok(())
}

pub use crate::shared::config_file::{save_user_config, user_config_path};
pub use crate::shared::editor_command::{EditorChoice, EditorCommand};

/// Puts `block` in place of the `index`-th `[[accounts]]` block of `text`,
/// leaving every other line of the file alone. `None` when the file holds
/// no such block.
///
/// The Connection Wizard edits an account by rewriting only the lines that
/// account owns. Re-serializing the whole document would be the shorter
/// way and the wrong one: it would drop the reader's comments, their key
/// order and their own spelling of every other value.
///
/// A block runs from its `[[accounts]]` line to the next line that opens a
/// section of its own, `[accounts.incoming]` and `[[accounts.identities]]`
/// counting as part of the account they belong to. Blank and comment lines
/// at the end are left behind, because a `#` note before a section is
/// almost always about the section it precedes.
pub fn replace_account_block(text: &str, index: usize, block: &str) -> Option<String> {
    let (start, end) = account_block_span(text, index)?;
    let mut replaced = String::with_capacity(text.len() + block.len());
    replaced.push_str(&text[..start]);
    replaced.push_str(block.trim_start_matches('\n'));
    replaced.push_str(&text[end..]);
    Some(replaced)
}

/// The byte range the `index`-th `[[accounts]]` block occupies.
fn account_block_span(text: &str, index: usize) -> Option<(usize, usize)> {
    let opens_a_section = |line: &str| {
        let line = line.trim_start();
        line.starts_with('[') && !line.starts_with("[accounts.") && !line.starts_with("[[accounts.")
    };
    let mut offset = 0;
    let mut seen = 0;
    let mut start = None;
    // Where the block would end if it ran to here: the last line that was
    // neither blank nor a comment.
    let mut last_content_end = 0;
    for line in text.split_inclusive('\n') {
        let next = offset + line.len();
        let trimmed = line.trim();
        if start.is_none() {
            if trimmed == "[[accounts]]" {
                if seen == index {
                    start = Some(offset);
                    last_content_end = next;
                } else {
                    seen += 1;
                }
            }
            offset = next;
            continue;
        }
        if opens_a_section(line) {
            return Some((start?, last_content_end));
        }
        if !trimmed.is_empty() && !trimmed.starts_with('#') {
            last_content_end = next;
        }
        offset = next;
    }
    start.map(|start| (start, last_content_end))
}

#[cfg(test)]
mod tests {
    use std::path::Path;

    use crate::editor_support::FILES;

    use super::{Config, DEFAULT_CONFIG, EditorChoice, EditorCommand};

    /// A file written before accounts were named still opens: the number
    /// goes, `display_name` becomes the name, and the presentation keys move
    /// under `[accounts.ui]` without the reader touching the file.
    #[test]
    fn an_account_block_written_before_names_is_migrated_on_load() {
        let config = Config::from_user_toml(
            "[[accounts]]\n\
             id = 3\n\
             display_name = \"Personal\"\n\
             email_address = \"jane@example.com\"\n\
             ignored_folders = [\"Spam\"]\n\
             hidden_folders = [\"[Gmail]/*\"]\n\
             [accounts.incoming]\n\
             protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
             security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n\
             [accounts.outgoing]\n\
             protocol = \"smtp\"\nhost = \"h\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"u\"\nauth = \"password\"\n",
        )
        .expect("a legacy account block still loads");

        let account = &config.accounts[0];
        assert_eq!(account.name, "Personal");
        assert_eq!(account.ui.hidden_folders, ["[Gmail]/*"]);
        // What decides which folders are fetched stays on the account.
        assert_eq!(account.ignored_folders, ["Spam"]);
    }

    /// An `[[accounts]]` block named `name` carrying `identities`.
    fn account_with(name: &str, identities: &str) -> String {
        format!(
            "[[accounts]]\n\
             name = \"{name}\"\n\
             email_address = \"jane@{name}.example\"\n\
             [accounts.incoming]\n\
             protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
             security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n\
             [accounts.outgoing]\n\
             protocol = \"smtp\"\nhost = \"h\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"u\"\nauth = \"password\"\n\
             {identities}"
        )
    }

    #[test]
    fn an_identity_takes_what_it_leaves_out_from_the_ones_it_inherits() {
        use crate::content::email::SignaturePosition;
        let config = Config::from_user_toml(&account_with(
            "Work",
            "[[accounts.identities]]\n\
             name = \"corporate\"\n\
             signature = \"Acme Corp\"\n\
             signature_position = \"before-quoted\"\n\
             [accounts.identities.options]\n\
             organization = \"Acme Corp\"\n\
             bcc = [\"archive@acme.example\"]\n\
             [[accounts.identities]]\n\
             name = \"personal\"\n\
             from = \"jane@home.example\"\n\
             signature = \"Jane\"\n\
             reply_line = \"{name} wrote:\"\n\
             [[accounts.identities]]\n\
             name = \"work\"\n\
             inherit = [\"corporate\", \"personal\"]\n\
             from = \"Jane Doe <jane@acme.example>\"\n\
             [accounts.identities.options]\n\
             organization = \"Acme Sales\"\n\
             [[accounts.identities]]\n\
             name = \"sales\"\n\
             inherit = \"work\"\n\
             from = \"sales@acme.example\"\n",
        ))
        .expect("inheriting identities load");

        let identities = &config.accounts[0].identities;
        // The template sends as nobody, so it is not offered.
        let names: Vec<&str> = identities.iter().map(|identity| identity.name.as_str()).collect();
        assert_eq!(names, ["personal", "work", "sales"]);

        let work = &identities[1];
        assert_eq!(work.from.address.0, "jane@acme.example");
        // The parent listed first wins where both say something.
        assert_eq!(work.signature.as_deref(), Some("Acme Corp"));
        assert_eq!(work.signature_position, SignaturePosition::BeforeQuoted);
        // What only the second parent says still arrives.
        assert_eq!(work.reply_line.as_deref(), Some("{name} wrote:"));
        // Options fill key by key; the identity's own key stands.
        assert_eq!(work.options.organization.as_deref(), Some("Acme Sales"));
        assert_eq!(work.options.bcc.len(), 1);

        // Inheriting from an identity that inherits takes all of it.
        let sales = &identities[2];
        assert_eq!(sales.from.address.0, "sales@acme.example");
        assert_eq!(sales.options.organization.as_deref(), Some("Acme Sales"));
        assert_eq!(sales.signature.as_deref(), Some("Acme Corp"));
    }

    #[test]
    fn an_identity_inherits_from_another_account_when_its_own_has_no_such_name() {
        let file = format!(
            "{}{}",
            account_with("Home", "[[accounts.identities]]\nname = \"base\"\nfrom = \"jane@home.example\"\nsignature = \"Jane\"\n"),
            account_with("Work", "[[accounts.identities]]\nname = \"work\"\ninherit = \"base\"\nfrom = \"jane@work.example\"\n"),
        );
        let config = Config::from_user_toml(&file).expect("loads");
        // A parent that sends as an address is still an identity of its own.
        assert_eq!(config.accounts[0].identities.len(), 1);
        assert_eq!(config.accounts[1].identities[0].signature.as_deref(), Some("Jane"));
    }

    #[test]
    fn an_inheritance_that_names_nothing_or_goes_round_is_refused() {
        let unknown = account_with("Work", "[[accounts.identities]]\nname = \"work\"\ninherit = \"nobody\"\nfrom = \"j@w.example\"\n");
        let error = Config::from_user_toml(&unknown).unwrap_err().to_string();
        assert!(error.contains("accounts.Work.identities.work.inherit") && error.contains("nobody"), "{error}");

        let round = account_with(
            "Work",
            "[[accounts.identities]]\nname = \"a\"\ninherit = \"b\"\nfrom = \"a@w.example\"\n\
             [[accounts.identities]]\nname = \"b\"\ninherit = [\"a\"]\nfrom = \"b@w.example\"\n",
        );
        let error = Config::from_user_toml(&round).unwrap_err().to_string();
        assert!(error.contains("a → b → a"), "{error}");
    }

    #[test]
    fn a_line_that_is_not_toml_leaves_the_rest_of_the_file_in_force() {
        let shipped = Config::from_user_toml("").expect("the template loads");
        let (config, errors) = Config::from_user_toml_lenient(
            "[general]\npoll_interval_secs = 61\n[ui]\ntheme = \"unterminated\nscroll_step_lines = 7\n",
        )
        .expect("loads");
        assert!(errors.starts_with("line 4:"), "{errors}");
        assert_eq!(config.general.poll_interval_secs, 61);
        assert_eq!(config.ui.scroll_step_lines, 7);
        assert_eq!(config.ui.theme, shipped.ui.theme);
        assert!(Config::from_user_toml("[ui]\ntheme = \"unterminated\n").is_err());
    }

    #[test]
    fn a_value_of_the_wrong_type_falls_back_to_the_shipped_one() {
        let shipped = Config::from_user_toml("").expect("the template loads");
        let (config, errors) =
            Config::from_user_toml_lenient("[ui]\nscroll_step_lines = \"many\"\nblock_images = false\n")
                .expect("loads");
        assert!(errors.starts_with("line 2,"), "{errors}");
        assert_eq!(config.ui.scroll_step_lines, shipped.ui.scroll_step_lines);
        assert!(!config.ui.block_images);
    }

    #[test]
    fn a_value_the_program_cannot_read_falls_back_to_the_shipped_one() {
        let shipped = Config::from_user_toml("").expect("the template loads");
        let (config, errors) =
            Config::from_user_toml_lenient("[keyboard]\naltgr = \"middle\"\n[ui]\nblock_images = false\n")
                .expect("loads");
        assert!(errors.starts_with("line 2:"), "{errors}");
        assert_eq!(config.keyboard.altgr, shipped.keyboard.altgr);
        assert!(!config.ui.block_images);
    }

    #[test]
    fn a_layout_that_cannot_be_read_opens_the_default_one() {
        let (config, errors) =
            Config::from_user_toml_lenient("[ui]\nlayout = \"((\"\nblock_images = false\n").expect("loads");
        assert!(errors.starts_with("line 2:"), "{errors}");
        assert_eq!(config.ui.layout, None);
        assert!(!config.ui.block_images);
    }

    #[test]
    fn an_account_that_cannot_be_read_drops_out_and_the_others_stay() {
        let broken = account_with("Work", "").replacen("port = 993", "port = \"imap\"", 1);
        let file = format!("{}{broken}", account_with("Home", ""));
        let (config, errors) = Config::from_user_toml_lenient(&file).expect("loads");
        let names: Vec<&str> = config.accounts.iter().map(|account| account.name.as_str()).collect();
        assert_eq!(names, ["Home"]);
        assert_eq!(errors.lines().count(), 1, "{errors}");
        let line = file.lines().position(|line| line == "port = \"imap\"").expect("the line") + 1;
        assert!(errors.starts_with(&format!("line {line}:")), "{errors}");
    }

    #[test]
    fn an_account_whose_connection_cannot_work_is_switched_off() {
        let broken = account_with("Work", "").replacen("protocol = \"imap\"", "protocol = \"smtp\"", 1);
        let file = format!("{}{broken}", account_with("Home", ""));
        let (config, errors) = Config::from_user_toml_lenient(&file).expect("loads");
        assert!(errors.contains("Work"), "{errors}");
        let enabled: Vec<bool> = config.accounts.iter().map(|account| account.enabled).collect();
        assert_eq!(enabled, [true, false]);
    }

    #[test]
    fn an_identity_whose_inheritance_fails_keeps_what_it_says_itself() {
        let file = account_with(
            "Work",
            "[[accounts.identities]]\nname = \"work\"\ninherit = \"nobody\"\nfrom = \"j@w.example\"\nsignature = \"J\"\n",
        );
        let (config, errors) = Config::from_user_toml_lenient(&file).expect("loads");
        assert!(errors.contains("nobody"), "{errors}");
        assert_eq!(config.accounts[0].identities[0].signature.as_deref(), Some("J"));
    }

    /// A file already in the current shape is not disturbed by the reader
    /// that migrates the old one.
    #[test]
    fn a_current_account_block_keeps_what_it_says() {
        let config = Config::from_user_toml(
            "[[accounts]]\n\
             name = \"Work\"\n\
             email_address = \"jane@work.example\"\n\
             [accounts.ui]\n\
             hidden_folders = [\"Junk\"]\n\
             separators = [\"Archive\"]\n\
             [accounts.incoming]\n\
             protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
             security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n\
             [accounts.outgoing]\n\
             protocol = \"smtp\"\nhost = \"h\"\nport = 587\n\
             security = \"start_tls\"\nusername = \"u\"\nauth = \"password\"\n",
        )
        .expect("a current account block loads");

        let account = &config.accounts[0];
        assert_eq!(account.name, "Work");
        assert_eq!(account.ui.hidden_folders, ["Junk"]);
        // Separators never belonged to one account: a file that kept them
        // there is read, and the list is the pane's.
        assert_eq!(config.ui.separators, ["Archive"]);
    }

    /// Every shape that held separators feeds the one list, and a list the
    /// reader wrote under `[ui]` is what the move was toward, so it stands.
    #[test]
    fn separators_written_on_the_accounts_are_read_as_the_panes_list() {
        let account = |name: &str, separators: &str| {
            format!(
                "[[accounts]]\n\
                 name = \"{name}\"\n\
                 email_address = \"jane@{name}.example\"\n\
                 {separators}\n\
                 [accounts.incoming]\n\
                 protocol = \"imap\"\nhost = \"h\"\nport = 993\n\
                 security = \"tls\"\nusername = \"u\"\nauth = \"password\"\n\
                 [accounts.outgoing]\n\
                 protocol = \"smtp\"\nhost = \"h\"\nport = 587\n\
                 security = \"start_tls\"\nusername = \"u\"\nauth = \"password\"\n"
            )
        };

        // The oldest shape put it on the account itself, the next under
        // `[accounts.ui]`. Both feed the one list, and a folder two accounts
        // both name asks for one line, not two.
        let both = format!(
            "{}{}",
            account("work", "separators = [\"Archive\", \"Lists\"]"),
            account("home", "[accounts.ui]\nseparators = [\"Lists\", \"Later\"]"),
        );
        let config = Config::from_user_toml(&both).expect("both shapes load");
        assert_eq!(config.ui.separators, ["Archive", "Lists", "Later"]);

        // A list under `[ui]` is the current shape and speaks for itself.
        let moved = format!("[ui]\nseparators = [\"Later\"]\n{}", account("work", "separators = [\"Archive\"]"));
        let config = Config::from_user_toml(&moved).expect("the moved list loads");
        assert_eq!(config.ui.separators, ["Later"]);
    }

    fn in_pane(line: &str) -> EditorChoice {
        EditorChoice::parse(Some(line))
    }

    #[test]
    fn built_in_presets_and_legacy_aliases_open_without_a_process() {
        for name in ["internal-standard", "standard-internal", "internal-emacs", "emacs-internal"] {
            let config = Config::from_user_toml(&format!("[general]\neditor = {name:?}")).unwrap();
            assert!(config.editor_command().is_none());
            assert_eq!(config.editor_choice(), if name.contains("emacs") { EditorChoice::Emacs } else { EditorChoice::Builtin });
        }
    }

    #[test]
    fn either_editor_named_on_its_own_runs_inside_the_pane() {
        assert!(matches!(in_pane("kak"), EditorChoice::Kakoune(_)));
        assert!(matches!(in_pane("nvim"), EditorChoice::Neovim(_)));
    }

    #[test]
    fn a_full_path_to_either_editor_is_read_the_same_way() {
        let EditorChoice::Neovim(command) = in_pane("/opt/homebrew/bin/nvim") else {
            panic!("not neovim")
        };
        // The path is kept: it is what gets run, and it is the reason a
        // window with a short PATH can still find the editor.
        assert_eq!(command.program, "/opt/homebrew/bin/nvim");
        assert!(matches!(in_pane("/usr/local/bin/kak"), EditorChoice::Kakoune(_)));
    }

    #[test]
    fn the_name_each_editor_is_written_out_by_names_it_too() {
        assert!(matches!(in_pane("kakoune"), EditorChoice::Kakoune(_)));
        assert!(matches!(in_pane("neovim"), EditorChoice::Neovim(_)));
    }

    #[test]
    fn a_program_whose_name_ends_in_one_of_them_is_that_editor() {
        // A wrapper, or a build under another name.
        assert!(matches!(in_pane("my-nvim"), EditorChoice::Neovim(_)));
        assert!(matches!(in_pane("/opt/bin/nvim.appimage"), EditorChoice::Neovim(_)));
    }

    #[test]
    fn the_program_that_runs_an_editor_in_a_terminal_is_not_that_editor() {
        // `kitty kak` is a terminal with Kakoune inside it, and the
        // terminal is what brings the window.
        let EditorChoice::External(command) = in_pane("kitty kak") else {
            panic!("not external")
        };
        assert_eq!(command.program, "kitty");
        let EditorChoice::External(command) = in_pane("wezterm start -- nvim") else {
            panic!("not external")
        };
        assert_eq!(command.program, "wezterm");
    }

    #[test]
    fn arguments_written_after_the_editor_are_kept_for_it() {
        let EditorChoice::Neovim(command) = in_pane("nvim -R") else { panic!("not neovim") };
        assert_eq!(command.args(), ["-R"]);
    }

    #[test]
    fn an_unset_or_blank_key_keeps_the_editor_it_always_kept() {
        assert_eq!(EditorChoice::parse(None), EditorChoice::Builtin);
        assert_eq!(EditorChoice::parse(Some("   ")), EditorChoice::Builtin);
        assert_eq!(EditorChoice::parse(Some("emacs-internal")), EditorChoice::Emacs);
    }

    #[test]
    fn an_editor_that_runs_in_the_pane_spawns_no_window_of_its_own() {
        let config = Config::from_user_toml("[general]\neditor = \"nvim\"").expect("config");
        assert!(matches!(config.editor_choice(), EditorChoice::Neovim(_)));
        // The command line is what the window spawns and waits on; an
        // editor that runs in the pane is not spawned that way.
        assert!(config.editor_command().is_none());
    }

    /// Editing one account rewrites that account's lines and nothing else:
    /// the settings above it, the account beside it, and the reader's own
    /// notes all come through as they were.
    #[test]
    fn replacing_an_account_block_leaves_the_rest_of_the_file_alone() {
        let file = "\
# my own note
[general]
poll_interval_secs = 300

[[accounts]]
name = \"Work\"
email_address = \"jane@work.example\"

[accounts.incoming]
host = \"imap.work.example\"

[[accounts]]
name = \"Personal\"

[accounts.incoming]
host = \"imap.home.example\"

[ui]
theme = \"dark\"
";
        let replaced = super::replace_account_block(
            file,
            0,
            "[[accounts]]\nname = \"Renamed\"\n\n[accounts.incoming]\nhost = \"mail.work.example\"\n\n",
        )
        .expect("the first account is in the file");

        assert!(replaced.contains("# my own note"), "the reader's note survived");
        assert!(replaced.contains("poll_interval_secs = 300"));
        assert!(replaced.contains("theme = \"dark\""), "the section after the accounts survived");
        assert!(replaced.contains("Renamed"));
        assert!(!replaced.contains("imap.work.example"), "the old block is gone");
        assert!(replaced.contains("Personal"), "the other account is unchanged");
        assert!(replaced.contains("imap.home.example"));

        // What comes back still reads as a configuration, with the edit in it.
        let value: toml::Value =
            toml::from_str(&replaced).expect("the file still parses");
        let accounts = value["accounts"].as_array().expect("the accounts");
        assert_eq!(accounts.len(), 2);
        assert_eq!(accounts[0]["name"].as_str(), Some("Renamed"));
        assert_eq!(accounts[1]["name"].as_str(), Some("Personal"));

        // The second one can be replaced the same way.
        let second = super::replace_account_block(
            file,
            1,
            "[[accounts]]\nname = \"Second\"\n",
        )
        .expect("the second account is in the file");
        let value: toml::Value =
            toml::from_str(&second).expect("the file still parses");
        assert_eq!(value["accounts"].as_array().expect("the accounts").len(), 2);
        assert_eq!(value["accounts"][1]["name"].as_str(), Some("Second"));

        assert!(super::replace_account_block(file, 2, "").is_none(), "there is no third");
    }

    #[test]
    fn no_editor_is_configured_by_default() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert!(config.general.editor.is_none());
        assert!(config.editor_command().is_none());
    }

    #[test]
    fn a_blank_editor_line_configures_no_editor() {
        let config =
            Config::from_user_toml("[general]\neditor = \"  \"").expect("blank editor");
        assert!(config.editor_command().is_none());
    }

    #[test]
    fn the_edited_file_is_appended_unless_the_line_places_it() {
        let path = Path::new("/tmp/rules");

        let editor = EditorCommand::parse("hx").expect("editor");
        assert_eq!(editor.program, "hx");
        assert_eq!(editor.args_for(path), vec!["/tmp/rules"]);

        let editor = EditorCommand::parse("kitty kak {} -e nop").expect("editor");
        assert_eq!(editor.program, "kitty");
        assert_eq!(editor.args_for(path), vec!["kak", "/tmp/rules", "-e", "nop"]);
    }

    #[test]
    fn quotes_group_an_argument_that_contains_spaces() {
        let editor = EditorCommand::parse("\"Sublime Text\" -w").expect("editor");
        assert_eq!(editor.program, "Sublime Text");
        assert_eq!(editor.args_for(Path::new("/tmp/rules")), vec!["-w", "/tmp/rules"]);
    }

    #[test]
    fn every_shipped_syntax_file_has_content() {
        assert!(FILES.iter().all(|(_, content)| !content.trim().is_empty()));
    }

    #[test]
    fn html_images_are_blocked_by_default() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert!(config.ui.block_images);
    }

    #[test]
    fn message_list_settings_survive_merge_and_reload() {
        for format in [r#"[]"#, r#"[["flag", "unread"], "-from", "subject", "|", "folder", "attachment", "-db_id", "-date"]"#] {
            let source = format!("[ui]\nmessage_list_format = {format}\nmessage_list_date_format = \"%a %H:%M\"\n");
            let (first, merged) = Config::merge_user_toml(&source).unwrap();
            let second = Config::from_user_toml(&merged).unwrap();
            assert_eq!(first.ui, second.ui);
            assert_eq!(first.ui.message_list_date_format, "%a %H:%M");
            if format == "[]" { assert!(first.ui.message_list_format.is_empty()); }
        }
        let (old, merged) = Config::merge_user_toml("[ui]\nblock_images = false\n").unwrap();
        assert!(!old.ui.block_images);
        assert_eq!(old.ui.message_list_format, Config::from_user_toml("").unwrap().ui.message_list_format);
        assert_eq!(old, Config::from_user_toml(&merged).unwrap());
    }

    #[test]
    fn custom_columns_are_read_off_the_format_in_order() {
        let config = Config::from_user_toml(
            "[ui]\nmessage_list_format = [[\"unread\", \":GitHub\"], \"subject\", \"-:ci\"]",
        )
        .expect("config");
        assert_eq!(config.ui.custom_columns(), vec!["github".to_string(), "ci".to_string()]);
        assert!(Config::from_user_toml("[ui]\nmessage_list_format = [\"subject\"]")
            .expect("config")
            .ui
            .custom_columns()
            .is_empty());
    }

    #[test]
    fn invalid_message_list_fields_and_dates_report_the_setting() {
        for source in [
            r#"message_list_format = ["sender"]"#,
            // A custom column needs a name, and the same one twice is
            // the same column twice.
            r#"message_list_format = [":"]"#,
            r#"message_list_format = [":git hub"]"#,
            r#"message_list_format = [":ci", "-:CI"]"#,
            r#"message_list_format = [["|"]]"#,
            r#"message_list_format = ["-|"]"#,
            r#"message_list_format = ["from", "-from"]"#,
            r#"message_list_format = [[]]"#,
            r#"message_list_date_format = "%Q""#,
        ] {
            let error = Config::from_user_toml(&format!("[ui]\n{source}")).unwrap_err();
            assert!(error.to_string().contains("message_list"), "{error}");
        }
    }

    #[test]
    fn empty_user_file_yields_the_defaults() {
        let config = Config::from_user_toml("").expect("defaults");
        assert_eq!(config, toml::from_str::<Config>(DEFAULT_CONFIG).unwrap());
    }

    #[test]
    fn tracking_pixels_are_blocked_by_default() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert!(config.ui.block_1px);
        assert!(config.ui.confirm_send);
        assert!(config.ui.confirm_discard);
    }

    #[test]
    fn the_questions_can_be_switched_off_one_at_a_time() {
        let config = Config::from_user_toml("[ui]\nconfirm_send = false").expect("config");
        assert!(!config.ui.confirm_send);
        assert!(config.ui.confirm_discard);
        let config = Config::from_user_toml("[ui]\nconfirm_discard = false").expect("config");
        assert!(config.ui.confirm_send);
        assert!(!config.ui.confirm_discard);
        assert!(Config::from_user_toml("[ui]\nconfirm_send = \"maybe\"").is_err());
    }

#[test]
fn a_verification_code_is_offered_unless_the_reader_says_otherwise() {
    let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
    assert!(config.general.verification_codes);
    // A file written before the key existed, which must keep working.
    let older = Config::from_user_toml("[general]\npoll_interval_secs = 60").expect("config");
    assert!(older.general.verification_codes);
    let off =
        Config::from_user_toml("[general]\nverification_codes = false").expect("config");
    assert!(!off.general.verification_codes);
    assert!(Config::from_user_toml("[general]\nverification_codes = \"maybe\"").is_err());
}

    #[test]
    fn user_can_disable_tracking_pixel_blocking() {
        let config = Config::from_user_toml("[ui]\nblock_1px = false").expect("merged config");
        assert!(!config.ui.block_1px);
        // The two settings are independent: holding every image back is
        // still the default the reader releases per message.
        assert!(config.ui.block_images);
    }

    /// A file written before the key existed keeps working; the embedded
    /// default underneath it supplies the missing value.
    #[test]
    fn a_config_file_without_the_key_still_loads() {
        let config = Config::from_user_toml("[ui]\nblock_images = false").expect("old file");
        assert!(!config.ui.block_images);
        assert!(config.ui.block_1px);
    }

    #[test]
    fn removed_show_preview_setting_still_loads() {
        for enabled in [false, true] {
            let user = format!("[ui]\nshow_preview = {enabled}\nblock_images = false\n");
            let (config, merged) = Config::merge_user_toml(&user).expect("legacy config");
            assert!(!config.ui.block_images);
            let reloaded = Config::from_user_toml(&merged).expect("rewritten config");
            assert_eq!(config.ui, reloaded.ui);
        }
    }

    #[test]
    fn a_telemetry_section_leaves_the_file_and_nothing_else_does() {
        for written in ["[telemetry]\nenabled = false\n", "[telemetry]\nenabled = \"maybe\"\n"] {
            let user = format!("[ui]\nblock_images = false # mine\n\n{written}\n[general]\npoll_interval_secs = 77\n");
            let (config, merged) = Config::merge_user_toml(&user).expect("old file");
            assert!(!config.ui.block_images);
            assert_eq!(config.general.poll_interval_secs, 77);
            assert!(!merged.contains("telemetry"), "{merged}");
            assert!(merged.contains("# mine"), "{merged}");
        }
    }

    #[test]
    fn invalid_user_toml_is_rejected() {
        assert!(Config::from_user_toml("[ui\n").is_err());
        assert!(Config::from_user_toml("[ui]\nblock_images = \"maybe\"").is_err());
        assert!(Config::from_user_toml("[ui]\nblock_1px = \"maybe\"").is_err());
    }

    #[test]
    fn right_option_is_altgr_by_default_and_the_user_can_move_it() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert_eq!(config.keyboard.altgr, super::AltGr::Right);

        let config = Config::from_user_toml("[keyboard]\naltgr = \"left\"").expect("override");
        assert_eq!(config.keyboard.altgr, super::AltGr::Left);

        assert!(Config::from_user_toml("[keyboard]\naltgr = \"middle\"").is_err());
    }

    #[test]
    fn mail_is_written_in_the_message_pane_until_a_window_is_asked_for() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert_eq!(config.ui.compose_mail, super::ComposeMail::Pane);

        let config =
            Config::from_user_toml("[ui]\ncompose_mail = \"window\"").expect("override");
        assert_eq!(config.ui.compose_mail, super::ComposeMail::Window);

        assert!(Config::from_user_toml("[ui]\ncompose_mail = \"tab\"").is_err());
    }

    #[test]
    fn the_clock_is_a_date_and_a_time_until_the_user_says_otherwise() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert_eq!(config.ui.clock_format, "%Y-%m-%d %H:%M");

        let config = Config::from_user_toml("[ui]\nclock_format = \"%H:%M\"").expect("override");
        assert_eq!(config.ui.clock_format, "%H:%M");

        // Blank is how the clock is turned off, and it survives the merge
        // rather than falling back to the default underneath it.
        let config = Config::from_user_toml("[ui]\nclock_format = \"\"").expect("override");
        assert_eq!(config.ui.clock_format, "");
    }

    /// Nothing is configured until the reader writes an arrangement, and
    /// what they write is read as an expression instead of stored as a
    /// string nobody checks.
    #[test]
    fn the_layout_is_read_when_it_is_written_and_absent_until_then() {
        let config: Config = toml::from_str(DEFAULT_CONFIG).expect("default config");
        assert!(config.ui.layout.is_none());
        assert!(config.layout().expect("nothing to read").is_none());

        let config = Config::from_user_toml(
            "[ui]\nlayout = \"message_list / ( folders | tags | message )\"",
        )
        .expect("an arrangement");
        let layout = config.layout().expect("it parses").expect("it is configured");
        assert_eq!(layout, crate::settings::layout_spec::Layout::parse(
            "message_list / ( folders | tags | message )"
        ).expect("the same expression"));

        // An emptied key asks for nothing at all.
        let config = Config::from_user_toml("[ui]\nlayout = \"  \"").expect("blank layout");
        assert!(config.layout().expect("nothing to read").is_none());
    }

    /// An arrangement that cannot be read stops the file, so the settings
    /// editor puts the reason in front of the reader instead of the window
    /// opening without a pane.
    #[test]
    fn an_unreadable_layout_is_refused_with_the_reason() {
        let error = Config::from_user_toml("[ui]\nlayout = \"folders | folders\"")
            .expect_err("a pane placed twice")
            .to_string();
        assert!(error.contains("layout"), "{error}");
        assert!(Config::from_user_toml("[ui]\nlayout = \"( folders\"").is_err());
    }

    /// A reader who has never opened the file gets the whole template,
    /// documentation and all, and it holds the values the release ships.
    #[test]
    fn a_file_that_does_not_exist_yet_is_written_as_the_whole_template() {
        let (config, text) = Config::merge_user_toml("").expect("a fresh file");
        assert_eq!(config, Config::from_user_toml("").expect("defaults"));
        for key in ["poll_interval_secs", "theme", "block_1px", "altgr"] {
            assert!(
                text.lines().any(|line| line.trim_start().starts_with(key)),
                "{key} is not written out as a live key"
            );
        }
        let value: toml::Value = toml::from_str(&text).expect("the merge writes TOML");
        assert_eq!(value, toml::from_str(DEFAULT_CONFIG).expect("the template"));
    }

    /// The pass that writes the file settles in one go: what was written
    /// back merges to itself, so the next startup finds nothing to change.
    #[test]
    fn what_was_written_back_merges_to_itself() {
        let (_, once) = Config::merge_user_toml("[ui]\ntheme = \"violet\"").expect("a merge");
        let (_, twice) = Config::merge_user_toml(&once).expect("the same file again");
        assert_eq!(once, twice);
    }

    /// The reader's value, their ordering and the notes they wrote survive
    /// the write, and the value the release ships is recorded above theirs.
    #[test]
    fn the_readers_own_text_survives_the_merge() {
        let user = "[ui]\n# picked this over dark\ntheme = \"violet\"\n";
        let (config, text) = Config::merge_user_toml(user).expect("a merge");
        assert_eq!(config.ui.theme, "violet");
        assert!(text.contains("# picked this over dark"), "{text}");
        let written: toml::Table = toml::from_str(&text).expect("the merge writes TOML");
        assert_eq!(written["ui"]["theme"].as_str(), Some("violet"), "{text}");
    }

    /// An option the reader's file predates arrives with its explanation
    /// instead of waiting to be discovered in the release notes.
    #[test]
    fn an_option_the_file_predates_arrives_documented() {
        let (_, text) = Config::merge_user_toml("[ui]\ntheme = \"dark\"").expect("an old file");
        let clock = text
            .lines()
            .position(|line| line.trim_start().starts_with("clock_format"))
            .expect("clock_format is written out");
        let lines: Vec<&str> = text.lines().take(clock).collect();
        assert!(
            lines
                .iter()
                .rev()
                .take_while(|line| !line.trim().is_empty())
                .any(|line| line.trim_start().starts_with("##:")),
            "clock_format arrived without its documentation: {text}"
        );
    }

    /// A key inboxctl does not know is the reader's text, so it stays, and
    /// so does everything the template declares around it.
    #[test]
    fn a_key_this_release_does_not_know_is_kept() {
        let (config, text) = Config::merge_user_toml("[ui]\nfuture_key = 3").expect("a merge");
        let written: toml::Table = toml::from_str(&text).expect("the merge writes TOML");
        assert_eq!(written["ui"]["future_key"].as_integer(), Some(3), "{text}");
        assert_eq!(config.ui.theme, Config::from_user_toml("").expect("defaults").ui.theme);
    }

    /// A value of the wrong type is refused with the place it was written,
    /// which is what keeps the startup from writing over it.
    #[test]
    fn a_value_of_the_wrong_type_is_refused_where_it_was_written() {
        let error = Config::merge_user_toml("[ui]\n\nblock_images = \"maybe\"")
            .expect_err("a string where a boolean belongs")
            .to_string();
        assert!(error.contains("block_images"), "{error}");
        assert!(error.contains("line 3"), "{error}");
    }

    #[test]
    fn user_can_disable_html_image_blocking() {
        let config = Config::from_user_toml("[ui]\nblock_images = false").expect("merged config");
        assert!(!config.ui.block_images);
    }

    #[test]
    fn a_file_written_before_the_keys_section_binds_the_shipped_keys() {
        let (config, merged) = Config::merge_user_toml("[keyboard]\naltgr = \"left\"\n").expect("an old file loads");
        let shipped = Config::from_user_toml("").unwrap();
        assert_eq!(config.keys, shipped.keys);
        assert!(merged.contains("[keys.mark]"), "the section arrives in the file");
    }

    #[test]
    fn a_key_that_cannot_be_read_is_reported_on_its_line_and_the_rest_bind() {
        let user = "[keys]\nnext_message = \"Hyper-J\"\nprevious_message = \"i\"\n";
        let (config, errors) = Config::from_user_toml_lenient(user).expect("the file loads");
        assert!(errors.contains("line 2"), "{errors}");
        let bindings = crate::settings::keybindings::Bindings::from_table(&config.keys).0;
        let previous: Vec<String> = bindings
            .chords(crate::settings::keybindings::Command::PreviousMessage)
            .map(|chord| chord.text("Cmd"))
            .collect();
        assert_eq!(previous, ["i"]);
    }

    #[test]
    fn keys_written_as_lists_by_the_release_before_load_as_one_key_each() {
        let user = "[keys]\nnext_message = [\"x\", \"Down\"]\nundo = []\n[keys.mark]\nview_prefix = [\"X\"]\n";
        let (config, errors) = Config::from_user_toml_lenient(user).expect("the old file loads");
        assert!(errors.is_empty(), "{errors}");
        let bindings = crate::settings::keybindings::Bindings::from_table(&config.keys).0;
        let spelled = |command| bindings.first(command).map(|chord| chord.text("Cmd"));
        assert_eq!(spelled(crate::settings::keybindings::Command::NextMessage).as_deref(), Some("x"));
        assert_eq!(spelled(crate::settings::keybindings::Command::Undo), None);
        assert_eq!(spelled(crate::settings::keybindings::Command::MarkViewPrefix).as_deref(), Some("X"));
    }
}
