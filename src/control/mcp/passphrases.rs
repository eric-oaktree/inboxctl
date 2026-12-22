//! The passphrases of the MCP server, and the mail each one shows.
//!
//! An agent reads mail only through a passphrase, and a passphrase stands
//! for a search: the agent sees what the search finds and nothing else.
//! The reader writes them with `c m`. The file is kept sealed under the
//! installation id, so an agent that reads the configuration directory
//! does not read the passphrases out of it.
//!
//! The editor the `editor` key names works on a copy in the clear, kept in
//! the state directory, readable by the reader alone, while it is open.
//! Each save seals it back; the copy goes when the editor is done with it,
//! and a copy a crash left behind goes at the next start.
//!
//! The file is one `[[config]]` block per passphrase: `passphrase`,
//! `query`, `auto_rotate`, `read_attachments`, and
//! `first_used`, which the program writes. A block that leaves a key out
//! gets it written in the next time the file is read, with the template's
//! explanation above it: a passphrase left out is a random one, a query
//! left out is everything, and the flags take their defaults.
//!
//! A passphrase with `auto_rotate = false` lasts until the reader changes
//! it. One with `auto_rotate = true` lives thirty minutes from its first
//! use, recorded as `first_used`. After that it is replaced in the file by
//! a random one nobody knows. The replacement is made when the file is
//! next read, by the MCP server or the editor; a passphrase past its time
//! opens nothing from the moment it expires, whether or not it has been
//! replaced yet. A passphrase the reader writes again, replaced or not, is
//! a new passphrase with a fresh clock.
//!
//! Older releases kept `[passphrases]`, `[auto-rotate]` and `[first-used]`
//! tables of `"passphrase" = "search"` lines. Those are read as they were
//! and rewritten as `[[config]]` blocks when the file is next written.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

use toml_edit::{ArrayOfTables, Decor, DocumentMut, Item, Key, Table, TableLike, Value};

use crate::labels::mcp as lb;
use crate::rules::rules_engine::Pred;
use crate::rules::rules_engine::parse::{ParseError, parse_query_without_passphrases};
use crate::shared::config_file::line_at;

/// The file as a release ships it, which the editor opens on when there
/// is none and merges its documentation into when there is.
pub const TEMPLATE: &str = include_str!("passphrases.toml");

/// How long a rotating passphrase lives after its first use.
pub const LIFETIME_SECS: i64 = 30 * 60;

const CONFIG: &str = "config";
const PASSPHRASE: &str = "passphrase";
const QUERY: &str = "query";
const AUTO_ROTATE: &str = "auto_rotate";
/// A key an older release wrote. Reading a message takes only its id now, so
/// the key limits nothing and is taken out of the file.
const OLD_READ_BODIES: &str = "read_bodies";
const READ_ATTACHMENTS: &str = "read_attachments";
const FIRST_USED: &str = "first_used";

/// The keys of a block in the order the template documents them, and
/// what a block that leaves one out gets. `passphrase` is generated and
/// `first_used` is written on use, so neither has a default here.
const KEYS: [&str; 5] = [PASSPHRASE, QUERY, AUTO_ROTATE, READ_ATTACHMENTS, FIRST_USED];

/// The tables an older release wrote.
const OLD_LASTING: &str = "passphrases";
const OLD_ROTATING: &str = "auto-rotate";
const OLD_FIRST_USED: &str = "first-used";

/// What the file is sealed for, so its bytes open as nothing else.
const DOMAIN: &str = "mcp-passphrases";

/// Held from reading the file to writing it back. The MCP server answers
/// each connection on a thread of its own, and the editor saves from the
/// window's: two of them recording a first use at once would each write
/// the file without the other's.
static FILE: Mutex<()> = Mutex::new(());

/// One passphrase as the file has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Empty for a block that has none yet; such a block opens nothing
    /// until the file is next written.
    pub phrase: String,
    /// The search the passphrase stands for, as the search box takes it.
    /// Empty finds everything.
    pub search: String,
    /// Replaced thirty minutes after its first use.
    pub rotates: bool,
    pub read_attachments: bool,
    /// When an agent first gave it, in Unix seconds. Kept for rotating
    /// passphrases only.
    pub first_used: Option<i64>,
}

impl Entry {
    fn expired(&self, now: i64) -> bool {
        self.rotates && self.first_used.is_some_and(|at| now - at >= LIFETIME_SECS)
    }
}

/// What one passphrase, given to the server, lets an agent do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Grant {
    pub search: String,
    pub read_attachments: bool,
}

/// The mail a passphrase's search finds: everything for an empty one.
pub fn search_pred(search: &str) -> Result<Pred, ParseError> {
    if search.trim().is_empty() {
        return Ok(Pred::And(Vec::new()));
    }
    parse_query_without_passphrases(search)
}

fn parse_time(text: &str) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(text).ok().map(|stamp| stamp.timestamp())
}

type Span = Option<std::ops::Range<usize>>;

/// The passphrases a file holds, or the first line that is wrong with it,
/// as `line N: <reason>` so the editor can mark the line. Reads the `[[config]]`
/// blocks and an older release's tables alike.
pub fn entries(text: &str) -> Result<Vec<Entry>, String> {
    let document = toml_edit::Document::parse(text).map_err(|error| {
        let line = error.span().map_or(0, |span| line_at(text, span.start));
        lb::on_line(line + 1, error.message().trim())
    })?;
    let at = |span: Span, message: &str| lb::on_line(span.map_or(0, |span| line_at(text, span.start)) + 1, message);
    let root = document.as_table();
    let mut entries = Vec::new();
    if let Some(item) = root.get(CONFIG) {
        let blocks = item.as_array_of_tables().ok_or_else(|| at(item.span(), lb::NOT_A_BLOCK))?;
        for block in blocks.iter() {
            entries.push(entry_of(block, &at)?);
        }
    }
    entries.extend(old_entries(root, &at)?);
    Ok(entries)
}

/// One `[[config]]` block read.
fn entry_of(block: &dyn TableLike, at: &dyn Fn(Span, &str) -> String) -> Result<Entry, String> {
    let text = |key: &str| -> Result<Option<&str>, String> {
        block.get(key).map(|item| item.as_str().ok_or_else(|| at(item.span(), &lb::is_text(key)))).transpose()
    };
    let flag = |key: &str, default: bool| -> Result<bool, String> {
        block
            .get(key)
            .map(|item| item.as_bool().ok_or_else(|| at(item.span(), &lb::is_true_or_false(key))))
            .transpose()
            .map(|flag| flag.unwrap_or(default))
    };
    let search = text(QUERY)?.unwrap_or_default();
    search_pred(search)
        .map_err(|error| at(block.get(QUERY).and_then(Item::span), &lb::search_does_not_parse(&error)))?;
    let first_used = match block.get(FIRST_USED) {
        Some(item) => Some(item.as_str().and_then(parse_time).ok_or_else(|| at(item.span(), lb::NOT_A_TIME))?),
        None => None,
    };
    let rotates = flag(AUTO_ROTATE, false)?;
    Ok(Entry {
        phrase: text(PASSPHRASE)?.unwrap_or_default().to_string(),
        search: search.to_string(),
        rotates,
        read_attachments: flag(READ_ATTACHMENTS, true)?,
        first_used: if rotates { first_used } else { None },
    })
}

/// The passphrases an older release's tables hold.
fn old_entries(root: &Table, at: &dyn Fn(Span, &str) -> String) -> Result<Vec<Entry>, String> {
    let mut uses = HashMap::new();
    if let Some(item) = root.get(OLD_FIRST_USED) {
        let table = item.as_table_like().ok_or_else(|| at(item.span(), lb::NOT_A_SECTION))?;
        for (phrase, item) in table.iter() {
            let stamp = item.as_str().and_then(parse_time).ok_or_else(|| at(item.span(), lb::NOT_A_TIME))?;
            uses.insert(phrase.to_string(), stamp);
        }
    }
    let mut entries = Vec::new();
    for (section, rotates) in [(OLD_LASTING, false), (OLD_ROTATING, true)] {
        let Some(item) = root.get(section) else { continue };
        let table = item.as_table_like().ok_or_else(|| at(item.span(), lb::NOT_A_SECTION))?;
        for (phrase, item) in table.iter() {
            let search = item.as_str().ok_or_else(|| at(item.span(), &lb::is_text(phrase)))?;
            if rotates && parse_time(search).is_some() {
                // A release older still recorded first uses here.
                continue;
            }
            if phrase.trim().is_empty() {
                continue;
            }
            parse_query_without_passphrases(search)
                .map_err(|error| at(item.span(), &lb::search_does_not_parse(&error)))?;
            entries.push(Entry {
                phrase: phrase.to_string(),
                search: search.to_string(),
                rotates,
                read_attachments: true,
                first_used: if rotates { uses.get(phrase).copied() } else { None },
            });
        }
    }
    Ok(entries)
}

/// The `##:` lines the template writes above `key`, ready to stand before
/// the key in the reader's file; empty for a key the template does not
/// document.
fn prose_for(key: &str) -> String {
    let mut block = String::new();
    for line in TEMPLATE.lines() {
        if line.starts_with("##:") {
            block.push_str(line);
            block.push('\n');
            continue;
        }
        if let Some(rest) = line.strip_prefix("#:")
            && rest.trim_start().strip_prefix(key).is_some_and(|after| after.trim_start().starts_with('='))
        {
            return block;
        }
        block.clear();
    }
    String::new()
}

/// A key as the program writes it into a block: the template's
/// explanation above, the value beside.
fn documented(key: &str) -> Key {
    Key::new(key).with_leaf_decor(Decor::new(prose_for(key), " "))
}

/// Writes `key = value` into `block` with its explanation, replacing a
/// value already there and keeping the comment beside it.
fn write_key(block: &mut Table, key: &str, value: impl Into<Value>) {
    let mut value = value.into();
    if let Some(old) = block.get(key).and_then(Item::as_value) {
        *value.decor_mut() = old.decor().clone();
        *block.get_mut(key).expect("looked up above") = Item::Value(value);
        return;
    }
    block.insert_formatted(&documented(key), Item::Value(value));
}

/// `block` with every key it leaves out written in: a fresh passphrase,
/// an empty query, the flags' defaults. Keys land in the template's order
/// among the ones the reader wrote. Answers whether anything was written.
fn fill(block: &mut Table, fresh: &mut dyn FnMut() -> String) -> bool {
    let dropped = block.remove(OLD_READ_BODIES).is_some();
    let blank = |item: Option<&Item>| item.and_then(Item::as_str).is_none_or(|text| text.trim().is_empty());
    let missing: Vec<&str> = KEYS
        .iter()
        .copied()
        .filter(|&key| match key {
            PASSPHRASE => blank(block.get(key)),
            FIRST_USED => false,
            _ => !block.contains_key(key),
        })
        .collect();
    if missing.is_empty() {
        return dropped;
    }
    let value_for = |key: &str, fresh: &mut dyn FnMut() -> String| -> Value {
        match key {
            PASSPHRASE => fresh().into(),
            QUERY => "".into(),
            AUTO_ROTATE => false.into(),
            _ => true.into(),
        }
    };
    let had = |block: &Table, key: &str| block.get_key_value(key).map(|(k, item)| (k.clone(), item.clone()));
    let mut pairs: Vec<(Key, Item)> = Vec::new();
    let mut extra = Vec::new();
    for key in KEYS {
        if key == PASSPHRASE && missing.contains(&PASSPHRASE) {
            let mut value = value_for(key, fresh);
            match had(block, key) {
                Some((k, Item::Value(old))) => {
                    *value.decor_mut() = old.decor().clone();
                    pairs.push((k, Item::Value(value)));
                }
                _ => pairs.push((documented(key), Item::Value(value))),
            }
        } else if let Some(pair) = had(block, key) {
            pairs.push(pair);
        } else if missing.contains(&key) {
            pairs.push((documented(key), Item::Value(value_for(key, fresh))));
        }
    }
    for (key, item) in block.iter() {
        if !KEYS.contains(&key) {
            extra.push((block.key(key).expect("iterated").clone(), item.clone()));
        }
    }
    block.clear();
    for (key, item) in pairs.into_iter().chain(extra) {
        block.insert_formatted(&key, item);
    }
    true
}

/// An older release's tables rewritten as `[[config]]` blocks and
/// removed. Answers whether there were any.
fn migrate(document: &mut DocumentMut) -> bool {
    let root = document.as_table();
    let old = |name: &str| root.get(name).and_then(Item::as_table_like);
    if old(OLD_LASTING).is_none() && old(OLD_ROTATING).is_none() && old(OLD_FIRST_USED).is_none() {
        return false;
    }
    let uses: HashMap<String, String> = old(OLD_FIRST_USED)
        .map(|table| {
            table
                .iter()
                .filter_map(|(phrase, item)| Some((phrase.to_string(), item.as_str()?.to_string())))
                .collect()
        })
        .unwrap_or_default();
    let mut blocks = Vec::new();
    for (name, rotates) in [(OLD_LASTING, false), (OLD_ROTATING, true)] {
        let Some(table) = old(name) else { continue };
        for (phrase, item) in table.iter() {
            let Some(search) = item.as_str() else { continue };
            if phrase.trim().is_empty() || (rotates && parse_time(search).is_some()) {
                continue;
            }
            let mut block = Table::new();
            write_key(&mut block, PASSPHRASE, phrase);
            write_key(&mut block, QUERY, search);
            write_key(&mut block, AUTO_ROTATE, rotates);
            write_key(&mut block, READ_ATTACHMENTS, true);
            if rotates && let Some(at) = uses.get(phrase) {
                write_key(&mut block, FIRST_USED, at.as_str());
            }
            blocks.push(block);
        }
    }
    for name in [OLD_LASTING, OLD_ROTATING, OLD_FIRST_USED] {
        document.remove(name);
    }
    let array = blocks_of(document);
    for block in blocks {
        array.push(block);
    }
    true
}

/// The `[[config]]` blocks, made where the file has none.
fn blocks_of(document: &mut DocumentMut) -> &mut ArrayOfTables {
    if !document.get(CONFIG).is_some_and(Item::is_array_of_tables) {
        document.insert(CONFIG, Item::ArrayOfTables(ArrayOfTables::new()));
    }
    document[CONFIG].as_array_of_tables_mut().expect("made above")
}

/// `text` as the file should stand now: an older release's tables
/// rewritten as blocks, every key a block leaves out written in, and
/// every rotating passphrase past its time replaced by a fresh one with
/// its first use forgotten. Returns the text and the passphrases
/// replaced. A file that needs none of it comes back as it was.
fn normalized(text: &str, now: i64, fresh: &mut dyn FnMut() -> String) -> Result<(String, Vec<String>), String> {
    entries(text)?;
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
    let mut changed = migrate(&mut document);
    let mut replaced = Vec::new();
    if let Some(blocks) = document.get_mut(CONFIG).and_then(Item::as_array_of_tables_mut) {
        for block in blocks.iter_mut() {
            changed |= fill(block, fresh);
            let entry = entry_of(block, &|_, message| message.to_string())?;
            if entry.expired(now) {
                write_key(block, PASSPHRASE, fresh());
                block.remove(FIRST_USED);
                replaced.push(entry.phrase);
                changed = true;
            }
        }
    }
    if !changed {
        return Ok((text.to_string(), replaced));
    }
    Ok((document.to_string(), replaced))
}

/// What giving `given` to the server does to a file: the file brought up
/// to date as [`normalized`] does, and the first use of each given
/// rotating passphrase recorded.
///
/// Returns the file as it should now be written, and what the passphrases
/// grant, or why they open nothing. A call that names one passphrase the
/// file does not hold is refused whole, and records no use: the agent
/// learns only that something it gave was wrong.
fn admit(
    text: &str,
    given: &[String],
    now: i64,
    fresh: &mut dyn FnMut() -> String,
) -> Result<(String, Result<Vec<Grant>, String>), String> {
    let (text, _) = normalized(text, now, fresh)?;
    let entries = entries(&text)?;
    let mut grants: Vec<Grant> = Vec::new();
    let mut unused = Vec::new();
    for phrase in given {
        match entries.iter().find(|entry| !entry.phrase.is_empty() && &entry.phrase == phrase) {
            Some(entry) => {
                let grant = Grant {
                    search: entry.search.clone(),
                    read_attachments: entry.read_attachments,
                };
                if !grants.contains(&grant) {
                    grants.push(grant);
                }
                if entry.rotates && entry.first_used.is_none() {
                    unused.push(entry.phrase.clone());
                }
            }
            None => return Ok((text, Err(lb::PASSPHRASE_OPENS_NOTHING.to_string()))),
        }
    }
    if given.is_empty() {
        return Ok((text, Err(lb::NO_PASSPHRASE.to_string())));
    }
    if unused.is_empty() {
        return Ok((text, Ok(grants)));
    }
    let text = with_first_uses(&text, &unused.into_iter().map(|phrase| (phrase, now)).collect::<Vec<_>>())?;
    Ok((text, Ok(grants)))
}

/// `text` with `first_used` written into the block of each passphrase
/// named.
fn with_first_uses(text: &str, uses: &[(String, i64)]) -> Result<String, String> {
    let mut document: DocumentMut = text.parse().map_err(|error: toml_edit::TomlError| error.to_string())?;
    if let Some(blocks) = document.get_mut(CONFIG).and_then(Item::as_array_of_tables_mut) {
        for block in blocks.iter_mut() {
            let phrase = block.get(PASSPHRASE).and_then(Item::as_str).unwrap_or_default();
            if let Some((_, at)) = uses.iter().find(|(named, _)| named == phrase) {
                write_key(block, FIRST_USED, stamp(*at));
            }
        }
    }
    Ok(document.to_string())
}

/// A moment as the file writes it.
fn stamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

/// `edited` with the first uses `disk` recorded carried over, so a save
/// from an editor opened before an agent's first use keeps the clock
/// that use started. The earlier of the two moments stands. A passphrase
/// `disk` no longer holds carries nothing: written again, it is new.
/// `edited` is in the `[[config]]` shape.
fn with_uses_of(edited: &str, disk: &str) -> Result<String, String> {
    let recorded: HashMap<String, i64> = entries(disk)
        .unwrap_or_default()
        .into_iter()
        .filter_map(|entry| Some((entry.phrase, entry.first_used?)))
        .collect();
    let mut carried = Vec::new();
    for entry in entries(edited)?.into_iter().filter(|entry| entry.rotates) {
        if let Some(&at) = recorded.get(&entry.phrase)
            && entry.first_used.is_none_or(|mine| at < mine)
        {
            carried.push((entry.phrase, at));
        }
    }
    if carried.is_empty() {
        return Ok(edited.to_string());
    }
    with_first_uses(edited, &carried)
}

/// Thirty-two hex digits from the operating system's generator: a
/// replacement passphrase, or the unguessable part of a draft's
/// Message-ID.
pub fn random_hex() -> String {
    let mut bytes = [0u8; 16];
    if getrandom::fill(&mut bytes).is_err() {
        // No generator is a broken system; the program's own mix of time,
        // process and hasher seed still makes something nobody typed.
        bytes[..8].copy_from_slice(&crate::installation::random_u64().to_le_bytes());
        bytes[8..].copy_from_slice(&crate::installation::random_u64().to_le_bytes());
    }
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn hold() -> MutexGuard<'static, ()> {
    FILE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The sealed file and the key it is sealed with.
pub struct Keeper {
    path: PathBuf,
    key: String,
    /// The copy in the clear an editor works on.
    working: PathBuf,
}

/// The working copy's name. `.toml`, so an editor colours it.
const WORKING_COPY: &str = "mcp-passphrases.toml";

impl Keeper {
    /// The reader's own: `<config dir>/inboxctl/mcp.sealed`, under this
    /// installation's id.
    pub fn installed() -> Result<Keeper, String> {
        let dir = crate::shared::dirs::app_config_dir().map_err(|error| error.to_string())?;
        let key = crate::installation::id().ok_or(lb::NO_INSTALLATION_ID)?;
        let state = crate::shared::dirs::app_state_dir().map_err(|error| error.to_string())?;
        Ok(Keeper { path: dir.join("mcp.sealed"), key: key.to_string(), working: state.join(WORKING_COPY) })
    }

    pub fn at(path: PathBuf, key: &str) -> Keeper {
        let working = path.with_file_name(WORKING_COPY);
        Keeper { path, key: key.to_string(), working }
    }

    /// The copy in the clear an editor opens.
    pub fn working_copy(&self) -> &std::path::Path {
        &self.working
    }

    /// Writes the working copy, readable by the reader alone. A copy
    /// already there is kept: it holds an edit that did not read, which
    /// the reader is coming back to fix.
    pub fn unseal_working_copy(&self, now: i64) -> Result<(), String> {
        if self.working.exists() {
            return Ok(());
        }
        let text = self.text_for_editor(now)?;
        if let Some(parent) = self.working.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        crate::installation::write_private(&self.working, text.as_bytes()).map_err(|error| error.to_string())
    }

    /// Seals what the working copy holds and removes it. A copy that
    /// does not read stays, and the reason is returned.
    pub fn settle_working_copy(&self, now: i64) -> Result<(), String> {
        let text = match fs::read_to_string(&self.working) {
            Ok(text) => text,
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.to_string()),
        };
        self.save_edited(&text, now)?;
        self.discard_working_copy();
        Ok(())
    }

    /// Removes the working copy, whatever it holds.
    pub fn discard_working_copy(&self) {
        let _ = fs::remove_file(&self.working);
    }

    pub fn path(&self) -> &std::path::Path {
        &self.path
    }

    /// The file's text; `None` when there is no file.
    fn read(&self) -> Result<Option<String>, String> {
        match fs::read(&self.path) {
            Ok(bytes) => crate::settings::credential_cache::open(&self.key, DOMAIN, &bytes)
                .map(Some)
                .ok_or_else(|| lb::SEALED_FOR_ANOTHER.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.to_string()),
        }
    }

    fn write(&self, text: &str) -> Result<(), String> {
        if let Some(parent) = self.path.parent() {
            fs::create_dir_all(parent).map_err(|error| error.to_string())?;
        }
        let sealed = crate::settings::credential_cache::seal(&self.key, DOMAIN, text);
        crate::installation::write_private(&self.path, &sealed).map_err(|error| error.to_string())
    }

    /// What `given` grant, recording each one's first use. The file is
    /// brought up to date on the way: keys written in, passphrases past
    /// their time replaced.
    pub fn admit(&self, given: &[String], now: i64) -> Result<Vec<Grant>, String> {
        let _held = hold();
        let Some(text) = self.read()? else {
            return Err(lb::PASSPHRASE_OPENS_NOTHING.to_string());
        };
        let (written, outcome) = admit(&text, given, now, &mut random_hex)?;
        if written != text {
            self.write(&written)?;
        }
        outcome
    }

    /// The search `phrase` stands for, if it still opens anything. Reads
    /// only: the search box asks this on every keystroke, and what the
    /// reader looks at does not start a passphrase's clock.
    pub fn search_for(&self, phrase: &str, now: i64) -> Option<String> {
        if phrase.is_empty() {
            return None;
        }
        let text = self.read().ok()??;
        entries(&text).ok()?.into_iter().find(|entry| entry.phrase == phrase && !entry.expired(now)).map(|entry| entry.search)
    }

    /// The text the editor opens: the file brought up to date, and the
    /// template's documentation merged in. The template alone when there
    /// is no file.
    pub fn text_for_editor(&self, now: i64) -> Result<String, String> {
        let _held = hold();
        let text = match fs::read(&self.path) {
            Ok(bytes) => match crate::settings::credential_cache::open(&self.key, DOMAIN, &bytes) {
                Some(text) => text,
                // Sealed by another installation, or damaged: nobody can
                // open it, so the editor starts over and a save replaces it.
                None => return Ok(TEMPLATE.to_string()),
            },
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(TEMPLATE.to_string()),
            Err(error) => return Err(error.to_string()),
        };
        let text = match normalized(&text, now, &mut random_hex) {
            Ok((current, _)) if current != text => {
                self.write(&current)?;
                current
            }
            _ => text,
        };
        Ok(crate::shared::config_file::merge_template(TEMPLATE, &text).unwrap_or(text))
    }

    /// Writes what the reader saved, once it reads. First uses recorded
    /// since the editor opened are kept for the passphrases still there;
    /// what the reader wrote stands otherwise. A block that leaves a key
    /// out gets it, so the passphrase it gets is in the file from this
    /// save on.
    pub fn save_edited(&self, edited: &str, now: i64) -> Result<(), String> {
        entries(edited)?;
        let _held = hold();
        let disk = self.read().ok().flatten().unwrap_or_default();
        let (current, _) = normalized(edited, now, &mut random_hex)?;
        let carried = with_uses_of(&current, &disk)?;
        let (text, _) = normalized(&carried, now, &mut random_hex)?;
        self.write(&text)
    }
}

/// What `mcp:<passphrase>` in the search box expands to. Installed into
/// the query language at startup.
pub fn lookup(phrase: &str) -> Option<String> {
    Keeper::installed().ok()?.search_for(phrase, chrono::Utc::now().timestamp())
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_800_000_000;

    fn counter() -> impl FnMut() -> String {
        let mut next = 0;
        move || {
            next += 1;
            format!("fresh-{next}")
        }
    }

    /// "red lantern" lasts; "blue kettle" rotates.
    fn file(kettle: &str) -> String {
        format!(
            "[[config]]\npassphrase = \"red lantern\"\nquery = \"from:alice@example.com\"\nauto_rotate = false\nread_attachments = true\n\n[[config]]\npassphrase = \"blue kettle\"\nquery = \"tag:work\"\nauto_rotate = true\nread_attachments = true\n{kettle}"
        )
    }

    fn used(phrase: &str, at: i64) -> String {
        assert_eq!(phrase, "blue kettle");
        file(&format!("first_used = \"{}\"\n", stamp(at)))
    }

    fn phrases(text: &str) -> Vec<String> {
        entries(text).unwrap().into_iter().map(|entry| entry.phrase).collect()
    }

    fn searches(grants: Vec<Grant>) -> Vec<String> {
        grants.into_iter().map(|grant| grant.search).collect()
    }

    fn keeper(name: &str) -> Keeper {
        let dir = std::env::temp_dir().join(format!("inboxctl-mcp-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        Keeper::at(dir.join("mcp.sealed"), "0123456789abcdef0123456789abcdef")
    }

    #[test]
    fn a_passphrase_stands_for_its_search_and_several_combine() {
        let (_, grants) = admit(&file(""), &["red lantern".into(), "blue kettle".into()], NOW, &mut counter()).unwrap();
        assert_eq!(searches(grants.unwrap()), vec!["from:alice@example.com", "tag:work"]);
    }

    #[test]
    fn a_complete_file_is_written_back_as_it_was() {
        let (text, _) = admit(&file(""), &["red lantern".into()], NOW, &mut counter()).unwrap();
        assert_eq!(text, file(""));
    }

    #[test]
    fn the_first_use_of_a_rotating_passphrase_is_recorded_and_a_later_one_keeps_it() {
        let (text, _) = admit(&file(""), &["blue kettle".into()], NOW, &mut counter()).unwrap();
        let rotating = entries(&text).unwrap().into_iter().find(|entry| entry.rotates).unwrap();
        assert_eq!(rotating.first_used, Some(NOW));
        assert!(text.contains(&prose_for(FIRST_USED)), "{text}");

        let (again, _) = admit(&text, &["blue kettle".into()], NOW + 60, &mut counter()).unwrap();
        let rotating = entries(&again).unwrap().into_iter().find(|entry| entry.rotates).unwrap();
        assert_eq!(rotating.first_used, Some(NOW));
        assert_eq!(again, text);
    }

    #[test]
    fn a_lasting_passphrase_records_no_use_and_never_expires() {
        let (text, outcome) = admit(&file(""), &["red lantern".into()], NOW, &mut counter()).unwrap();
        assert!(outcome.is_ok());
        assert_eq!(text, file(""));
        let (later, outcome) = admit(&text, &["red lantern".into()], NOW + 10 * LIFETIME_SECS, &mut counter()).unwrap();
        assert!(outcome.is_ok());
        assert_eq!(later, file(""));
    }

    #[test]
    fn a_rotating_passphrase_past_its_time_is_replaced_and_opens_nothing() {
        let (text, outcome) = admit(&used("blue kettle", NOW - LIFETIME_SECS), &["blue kettle".into()], NOW, &mut counter()).unwrap();
        assert!(outcome.is_err());
        let after = entries(&text).unwrap();
        assert_eq!(after[0].phrase, "red lantern");
        assert_eq!(after[1].phrase, "fresh-1");
        assert_eq!(after[1].search, "tag:work");
        assert_eq!(after[1].first_used, None);
        assert!(!text.contains("first_used"), "{text}");
    }

    #[test]
    fn a_passphrase_just_inside_its_time_still_opens() {
        let (_, outcome) = admit(&used("blue kettle", NOW - LIFETIME_SECS + 1), &["blue kettle".into()], NOW, &mut counter()).unwrap();
        assert_eq!(searches(outcome.unwrap()), vec!["tag:work"]);
    }

    #[test]
    fn a_call_with_no_passphrase_opens_nothing() {
        let (_, outcome) = admit(&file(""), &[], NOW, &mut counter()).unwrap();
        assert!(outcome.is_err());
    }

    #[test]
    fn one_wrong_passphrase_refuses_the_call_and_records_no_use() {
        let (text, outcome) = admit(&file(""), &["blue kettle".into(), "guess".into()], NOW, &mut counter()).unwrap();
        assert!(outcome.is_err());
        assert!(entries(&text).unwrap().iter().all(|entry| entry.first_used.is_none()));
    }

    #[test]
    fn a_first_use_times_only_a_rotating_passphrase() {
        // A record on a lasting passphrase, left by hand, does not make it
        // expire.
        let text = format!(
            "[[config]]\npassphrase = \"red lantern\"\nquery = \"tag:home\"\nauto_rotate = false\nread_attachments = true\nfirst_used = \"{}\"\n",
            stamp(NOW - LIFETIME_SECS)
        );
        let (_, outcome) = admit(&text, &["red lantern".into()], NOW, &mut counter()).unwrap();
        assert!(outcome.is_ok());
    }

    #[test]
    fn replacing_a_passphrase_keeps_the_comments_around_it() {
        let text = format!(
            "[[config]]\n# for the travel agent\npassphrase = \"blue kettle\" # trips\nquery = \"tag:travel\"\nauto_rotate = true\nread_attachments = true\nfirst_used = \"{}\"\n",
            stamp(NOW - LIFETIME_SECS)
        );
        let (after, replaced) = normalized(&text, NOW, &mut counter()).unwrap();
        assert_eq!(replaced, vec!["blue kettle"]);
        assert!(after.contains("# for the travel agent\npassphrase = \"fresh-1\" # trips\n"), "{after}");
        assert!(!after.contains("first_used"), "{after}");
    }

    #[test]
    fn the_old_read_bodies_key_is_read_past_and_taken_out() {
        let text = "[[config]]\npassphrase = \"a b\"\nquery = \"\"\nauto_rotate = false\nread_bodies = false\nread_attachments = false\n";
        assert_eq!(entries(text).unwrap().len(), 1);
        let (written, _) = normalized(text, 0, &mut counter()).unwrap();
        assert_eq!(written, text.replace("read_bodies = false\n", ""));
    }

    #[test]
    fn a_block_that_leaves_keys_out_gets_them_with_their_explanation() {
        let (text, _) = normalized("[[config]]\nquery = \"tag:x\"\n", NOW, &mut counter()).unwrap();
        let read = entries(&text).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].phrase, "fresh-1");
        assert_eq!(read[0].search, "tag:x");
        assert!(!read[0].rotates);
        assert!(read[0].read_attachments);
        for key in [PASSPHRASE, AUTO_ROTATE, READ_ATTACHMENTS] {
            let prose = prose_for(key);
            assert!(!prose.is_empty(), "{key} is documented");
            assert!(text.contains(&format!("{prose}{key} = ")), "{key} lands with its explanation:\n{text}");
        }
        // The passphrase comes before the query the reader wrote.
        assert!(text.find("passphrase = ").unwrap() < text.find("query = ").unwrap(), "{text}");
        // Brought up to date once, the file stays as it is.
        assert_eq!(normalized(&text, NOW, &mut counter()).unwrap().0, text);
    }

    #[test]
    fn an_empty_passphrase_gets_a_random_one_and_an_empty_block_shows_everything() {
        let (text, _) = normalized("[[config]]\npassphrase = \"\"\nquery = \"tag:x\"\n\n[[config]]\n", NOW, &mut counter()).unwrap();
        let read = entries(&text).unwrap();
        assert_eq!(phrases(&text), vec!["fresh-1", "fresh-2"]);
        assert_eq!(read[1].search, "");
        // An empty passphrase given opens nothing, even to a block that
        // has none yet.
        let (_, outcome) = admit("[[config]]\nquery = \"tag:x\"\n", &["".into()], NOW, &mut counter()).unwrap();
        assert!(outcome.is_err());
    }

    #[test]
    fn an_older_release_tables_become_blocks() {
        let old = format!(
            "[passphrases]\n\"red lantern\" = \"tag:home\"\n\n[auto-rotate]\n\"blue kettle\" = \"tag:travel\"\n\"red lantern\" = \"{}\"\n\n[first-used]\n\"blue kettle\" = \"{}\"\n",
            stamp(NOW - LIFETIME_SECS),
            stamp(NOW - 60)
        );
        let read = entries(&old).unwrap();
        assert_eq!(read.len(), 2);
        assert!(!read[0].rotates);
        assert!(read[1].rotates);
        assert_eq!(read[1].first_used, Some(NOW - 60));

        let (text, replaced) = normalized(&old, NOW, &mut counter()).unwrap();
        assert!(replaced.is_empty());
        assert!(!text.contains("[passphrases]") && !text.contains("[auto-rotate]") && !text.contains("[first-used]"), "{text}");
        let read = entries(&text).unwrap();
        assert_eq!(read.len(), 2);
        assert_eq!(read[0].phrase, "red lantern");
        assert_eq!(read[0].search, "tag:home");
        assert!(!read[0].rotates);
        assert_eq!(read[1].phrase, "blue kettle");
        assert!(read[1].rotates);
        assert_eq!(read[1].first_used, Some(NOW - 60));
        assert!(read.iter().all(|entry| entry.read_attachments));
        assert!(!text.contains(&stamp(NOW - LIFETIME_SECS)), "{text}");
    }

    #[test]
    fn the_flags_are_read_and_a_wrong_one_is_reported_on_its_line() {
        let text = "[[config]]\npassphrase = \"a b\"\nquery = \"\"\nauto_rotate = true\nread_attachments = false\n";
        let read = entries(text).unwrap();
        assert!(read[0].rotates && !read[0].read_attachments);
        let error = entries("[[config]]\npassphrase = \"a b\"\n\nread_attachments = \"no\"\n").unwrap_err();
        assert!(error.starts_with("line 4"), "{error}");
        assert!(error.contains("read_attachments"), "{error}");
    }

    #[test]
    fn a_search_that_does_not_parse_is_reported_on_its_line() {
        let error = entries("[[config]]\n\nquery = \"(from:a\"\n").unwrap_err();
        assert!(error.starts_with("line 3"), "{error}");
        let error = entries("[passphrases]\n\n\"red lantern\" = \"(from:a\"\n").unwrap_err();
        assert!(error.starts_with("line 3"), "{error}");
        let error = entries("config = 3\n").unwrap_err();
        assert!(error.starts_with("line 1"), "{error}");
    }

    #[test]
    fn a_passphrase_cannot_reach_through_another() {
        assert!(entries("[[config]]\npassphrase = \"a b\"\nquery = \"mcp:other\"\n").is_err());
        assert!(entries("[passphrases]\n\"a b\" = \"mcp:other\"\n").is_err());
    }

    #[test]
    fn a_save_keeps_the_first_use_recorded_after_the_editor_opened() {
        let disk = used("blue kettle", NOW - 60);
        let saved = with_uses_of(&file(""), &disk).unwrap();
        let rotating = entries(&saved).unwrap().into_iter().find(|entry| entry.rotates).unwrap();
        assert_eq!(rotating.first_used, Some(NOW - 60));
    }

    #[test]
    fn a_passphrase_written_again_after_its_replacement_is_new() {
        let keeper = keeper("again");
        keeper.save_edited(&used("blue kettle", NOW - LIFETIME_SECS), NOW).unwrap();
        assert!(keeper.search_for("blue kettle", NOW).is_none());
        // The reader types the old passphrase back in.
        keeper.save_edited(&file(""), NOW).unwrap();
        assert_eq!(keeper.search_for("blue kettle", NOW).as_deref(), Some("tag:work"));
        assert_eq!(searches(keeper.admit(&["blue kettle".into()], NOW).unwrap()), vec!["tag:work"]);
        assert!(keeper.search_for("blue kettle", NOW + LIFETIME_SECS - 1).is_some());
    }

    #[test]
    fn the_template_reads_and_holds_no_passphrase() {
        assert!(entries(TEMPLATE).unwrap().is_empty());
        assert_eq!(normalized(TEMPLATE, NOW, &mut counter()).unwrap().0, TEMPLATE);
        for key in KEYS {
            assert!(!prose_for(key).is_empty(), "{key} is documented");
        }
    }

    #[test]
    fn the_file_on_disk_is_not_the_text() {
        let keeper = keeper("sealed");
        keeper.save_edited(&file(""), NOW).unwrap();
        let bytes = fs::read(keeper.path()).unwrap();
        assert!(!String::from_utf8_lossy(&bytes).contains("red lantern"));
        assert_eq!(keeper.search_for("red lantern", NOW).as_deref(), Some("from:alice@example.com"));

        let stranger = Keeper::at(keeper.path().to_path_buf(), "ffffffffffffffffffffffffffffffff");
        assert!(stranger.search_for("red lantern", NOW).is_none());
        assert!(stranger.admit(&["red lantern".into()], NOW).is_err());
        // What another installation sealed opens on the template, so the
        // reader can write the passphrases again.
        assert_eq!(stranger.text_for_editor(NOW).unwrap(), TEMPLATE);
    }

    #[test]
    fn the_working_copy_is_sealed_back_and_removed() {
        let keeper = keeper("working");
        keeper.save_edited(&file(""), NOW).unwrap();
        keeper.unseal_working_copy(NOW).unwrap();
        let clear = fs::read_to_string(keeper.working_copy()).unwrap();
        assert!(clear.contains("red lantern"));

        fs::write(keeper.working_copy(), clear.replace("red lantern", "green door")).unwrap();
        keeper.settle_working_copy(NOW).unwrap();
        assert!(!keeper.working_copy().exists());
        assert!(keeper.search_for("green door", NOW).is_some());
        assert!(keeper.search_for("red lantern", NOW).is_none());
    }

    #[test]
    fn a_working_copy_that_does_not_read_is_kept_for_the_next_open() {
        let keeper = keeper("unread");
        keeper.save_edited(&file(""), NOW).unwrap();
        keeper.unseal_working_copy(NOW).unwrap();
        fs::write(keeper.working_copy(), "[[config]]\npassphrase = \"a b\"\nquery = \"(from:\"\n").unwrap();
        assert!(keeper.settle_working_copy(NOW).is_err());
        assert!(keeper.working_copy().exists());
        // Opening again keeps the edit; nothing is unsealed over it.
        keeper.unseal_working_copy(NOW).unwrap();
        assert!(fs::read_to_string(keeper.working_copy()).unwrap().contains("(from:"));
        keeper.discard_working_copy();
    }

    #[test]
    fn the_editor_opens_what_was_saved_with_the_documentation() {
        let keeper = keeper("editor");
        assert_eq!(keeper.text_for_editor(NOW).unwrap(), TEMPLATE);
        keeper.save_edited(&file(""), NOW).unwrap();
        let opened = keeper.text_for_editor(NOW).unwrap();
        assert_eq!(entries(&opened).unwrap().len(), 2);
        assert!(opened.contains("##:"), "{opened}");
        assert!(opened.starts_with("##:"), "the explanation stays on top:\n{opened}");
    }

    #[test]
    fn a_saved_block_without_a_passphrase_has_one_when_the_editor_opens_again() {
        let keeper = keeper("generated");
        keeper.save_edited("[[config]]\nquery = \"tag:x\"\n", NOW).unwrap();
        let opened = keeper.text_for_editor(NOW).unwrap();
        let read = entries(&opened).unwrap();
        assert_eq!(read.len(), 1);
        assert_eq!(read[0].phrase.len(), 32, "{opened}");
        assert!(keeper.search_for(&read[0].phrase, NOW).is_some());
        // Saved again as opened, the passphrase stays.
        keeper.save_edited(&opened, NOW).unwrap();
        assert_eq!(phrases(&keeper.text_for_editor(NOW).unwrap()), phrases(&opened));
    }

    #[test]
    fn the_editor_replaces_a_passphrase_past_its_time_but_not_a_lasting_one() {
        let keeper = keeper("editor-rotates");
        keeper.save_edited(&used("blue kettle", NOW - LIFETIME_SECS), NOW - LIFETIME_SECS).unwrap();
        let opened = keeper.text_for_editor(NOW).unwrap();
        let names = phrases(&opened);
        assert_eq!(names[0], "red lantern");
        assert_ne!(names[1], "blue kettle");
        assert!(keeper.search_for(&names[1], NOW).is_some());
    }

    #[test]
    fn looking_a_passphrase_up_does_not_start_its_clock() {
        let keeper = keeper("lookup");
        keeper.save_edited(&file(""), NOW).unwrap();
        assert!(keeper.search_for("blue kettle", NOW).is_some());
        // Looked up, not given to the server: still open past the lifetime.
        assert!(keeper.search_for("blue kettle", NOW + LIFETIME_SECS).is_some());
        keeper.admit(&["blue kettle".into()], NOW).unwrap();
        assert!(keeper.search_for("red lantern", NOW + LIFETIME_SECS).is_some());
        assert!(keeper.search_for("blue kettle", NOW + LIFETIME_SECS).is_none());
        assert!(keeper.admit(&["blue kettle".into()], NOW + LIFETIME_SECS).is_err());
    }
}



