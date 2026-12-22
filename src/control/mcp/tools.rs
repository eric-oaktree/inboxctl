//! What the MCP server's tools do.
//!
//! Two kinds of tool. Those that list mail, read attachments or change
//! mail take `passphrases` and reach only the mail those passphrases show,
//! and the drafts this server wrote, which need none: an id outside it is
//! answered as not found, the same answer an id that names nothing gets.
//! The rest need no passphrase: the folder tree, the identities, the
//! settings files, drafts named by the Message-ID the agent was handed,
//! and reading or answering a message by its id. An id is enough for
//! those two because the user hands ids to agents.
//!
//! Every tool that acts on messages or drafts takes a list of them, so
//! one call does for a hundred.

use std::collections::BTreeSet;

use serde_json::{Value, json};

use crate::content::email::{Account, Identity};
use crate::content::mime::{Attachment, Format, Letter, QUOTE_HEADER};
use crate::content::markdown::Quote;
use crate::labels::mcp as lb;
use crate::rules::rules_engine::Pred;
use crate::rules::rules_engine::parse::parse_query_without_passphrases;
use crate::store::{EmailStore, ListedRow, ShownMessage};

use super::passphrases::{Grant, Keeper, random_hex};

/// What a call left behind besides its answer.
#[derive(Debug, Default)]
pub struct Outcome {
    pub value: Value,
    /// The call wrote mail: the window refreshes what it shows and hands
    /// the change to the server.
    pub mail_changed: bool,
}

/// The folder a draft goes to when its account has no drafts folder the
/// sync has found; the composer's own choice.
const DRAFTS: &str = "Drafts";

/// How many rows `list_messages` returns when not told.
const PAGE: u64 = 50;

/// The most rows one `list_messages` call returns.
const MOST: u64 = 500;

/// The tools, as `tools/list` describes them.
pub fn list() -> Value {
    let passphrases = json!({
        "type": "array",
        "items": { "type": "string" },
        "description": "Passphrases the user gave you. Together they show the mail any of them shows. Drafts you wrote need none."
    });
    let ids = json!({
        "type": "array",
        "items": { "type": "integer" },
        "minItems": 1,
        "description": "Message ids from list_messages. An id that is neither shown by the passphrases nor a draft you wrote is not found."
    });
    let message_id = json!({
        "type": ["integer", "string"],
        "description": "A message id or a Message-ID."
    });
    let draft_fields = |required: &[&str]| {
        let mut properties = json!({
            "from": { "type": "string", "description": "Identity name or address to send as. Defaults to the first identity." },
            "to": { "type": "string", "description": "Comma-separated recipients." },
            "cc": { "type": "string", "description": "Comma-separated recipients." },
            "subject": { "type": "string" },
            "body": { "type": "string", "description": "Markdown or plain text." },
            "attachments": {
                "type": "array",
                "description": "Files to attach, each with exactly one of `path`, `text` or `base64`. A file named like one the draft has replaces it.",
                "items": {
                    "type": "object",
                    "properties": {
                        "path": { "type": "string", "description": "Full path of a file on this computer." },
                        "file_name": { "type": "string", "description": "The name the file goes out under. Defaults to the name in `path`." },
                        "text": { "type": "string" },
                        "base64": { "type": "string" }
                    }
                }
            }
        });
        if required.contains(&"draft_id") {
            properties["draft_id"] = json!({ "type": "string", "description": "What create_drafts or start_replies returned, or the draft's `message_id` from read_messages." });
            properties["remove_attachments"] = json!({
                "type": "array",
                "items": { "type": "string" },
                "description": "File names of attachments to take off."
            });
        }
        json!({ "type": "object", "properties": properties, "required": required })
    };
    json!([
        {
            "name": "read_documentation",
            "description": "The manual. Topics: \"search\" (the query language list_messages and passphrases use), \"message_rules\", \"display_rules\", \"configuration\" (config.toml), \"mcp\" (this server). Called with no topics, lists them. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": { "topics": { "type": "array", "items": { "type": "string" } } }
            }
        },
        {
            "name": "list_folders",
            "description": "The folder tree of every account, with the folders that hold drafts, sent mail, trash and the archive. Needs no passphrase.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_identities",
            "description": "The identities mail can be sent as, per account. Needs no passphrase.",
            "inputSchema": { "type": "object", "properties": {} }
        },
        {
            "name": "list_messages",
            "description": "Messages the passphrases show and the drafts you wrote, newest first. Without passphrases, only those drafts. `query` narrows them with the search language (from:, to:, subject:, tag:, in:, is:unread, is:flagged, has:attachment, age<7d, words); read_documentation topic \"search\" has all of it.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "passphrases": passphrases,
                    "query": { "type": "string" },
                    "limit": { "type": "integer", "minimum": 1, "maximum": MOST, "default": PAGE },
                    "offset": { "type": "integer", "minimum": 0, "default": 0 }
                },
                "required": []
            }
        },
        {
            "name": "read_messages",
            "description": "Headers, body text, tags and attachment names of messages.",
            "inputSchema": {
                "type": "object",
                "properties": { "ids": { "type": "array", "minItems": 1, "items": message_id } },
                "required": ["ids"]
            }
        },
        {
            "name": "read_attachments",
            "description": "Attachments of messages, named by message id and file name (from read_messages); without a file name, every attachment of the message. Text comes back as text, anything else as base64. With `save`, the files are written to the Downloads folder instead and their paths come back. A passphrase may show a message and not allow its attachments; those come back with an `error`.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "passphrases": passphrases,
                    "attachments": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": { "id": { "type": "integer" }, "file_name": { "type": "string" } },
                            "required": ["id"]
                        }
                    },
                    "save": { "type": "boolean", "default": false }
                },
                "required": ["attachments"]
            }
        },
        {
            "name": "tag_messages",
            "description": "Adds and removes manual tags.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "passphrases": passphrases,
                    "ids": ids,
                    "add": { "type": "array", "items": { "type": "string" } },
                    "remove": { "type": "array", "items": { "type": "string" } }
                },
                "required": ["ids"]
            }
        },
        {
            "name": "mark_messages",
            "description": "Marks messages read or unread.",
            "inputSchema": {
                "type": "object",
                "properties": { "passphrases": passphrases, "ids": ids, "read": { "type": "boolean" } },
                "required": ["ids", "read"]
            }
        },
        {
            "name": "flag_messages",
            "description": "Flags or unflags messages.",
            "inputSchema": {
                "type": "object",
                "properties": { "passphrases": passphrases, "ids": ids, "flagged": { "type": "boolean" } },
                "required": ["ids", "flagged"]
            }
        },
        {
            "name": "move_messages",
            "description": "Moves messages to a folder of their own account, named as list_folders names it. A move gives the message a new id once the server has it.",
            "inputSchema": {
                "type": "object",
                "properties": { "passphrases": passphrases, "ids": ids, "folder": { "type": "string" } },
                "required": ["ids", "folder"]
            }
        },
        {
            "name": "delete_messages",
            "description": "Moves messages to their account's trash.",
            "inputSchema": {
                "type": "object",
                "properties": { "passphrases": passphrases, "ids": ids },
                "required": ["ids"]
            }
        },
        {
            "name": "archive_messages",
            "description": "Moves messages to their account's archive.",
            "inputSchema": {
                "type": "object",
                "properties": { "passphrases": passphrases, "ids": ids },
                "required": ["ids"]
            }
        },
        {
            "name": "start_replies",
            "description": "Writes a reply draft to each message, quoting it, sent as the identity named. Returns a draft_id per reply for edit_drafts.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "replies": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": {
                                "id": message_id,
                                "identity": { "type": "string", "description": "Identity name or address, from list_identities." },
                                "all": { "type": "boolean", "default": false, "description": "Reply to everyone the message reached." },
                                "body": { "type": "string", "description": "What to write, placed where the identity writes replies." }
                            },
                            "required": ["id", "identity"]
                        }
                    }
                },
                "required": ["replies"]
            }
        },
        {
            "name": "create_drafts",
            "description": "Writes new drafts. Returns a draft_id for each, for edit_drafts. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": { "drafts": { "type": "array", "minItems": 1, "items": draft_fields(&[]) } },
                "required": ["drafts"]
            }
        },
        {
            "name": "edit_drafts",
            "description": "Replaces the fields given in drafts named by draft_id; fields left out stay. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": { "drafts": { "type": "array", "minItems": 1, "items": draft_fields(&["draft_id"]) } },
                "required": ["drafts"]
            }
        },
        {
            "name": "send_drafts",
            "description": "Puts drafts named by draft_id in the MCP Send folder, where they wait for the user to look them over and press Send Drafts. Sends nothing by itself. `not_sendable` gives the reason a draft was left where it was. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "draft_ids": {
                        "type": "array",
                        "items": { "type": "string" },
                        "minItems": 1,
                        "description": "What create_drafts or start_replies returned."
                    }
                },
                "required": ["draft_ids"]
            }
        },
        {
            "name": "read_settings",
            "description": "The text of settings files: \"config\" (config.toml), \"rules\", \"display_rules\", \"address_list:NAME\". Also lists the address lists. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": { "files": { "type": "array", "items": { "type": "string" } } },
                "required": ["files"]
            }
        },
        {
            "name": "write_settings",
            "description": "Replaces settings files with the text given. Every file is checked first; if one is wrong, none is written. The window picks the change up by itself. Needs no passphrase.",
            "inputSchema": {
                "type": "object",
                "properties": {
                    "files": {
                        "type": "array",
                        "minItems": 1,
                        "items": {
                            "type": "object",
                            "properties": { "file": { "type": "string" }, "text": { "type": "string" } },
                            "required": ["file", "text"]
                        }
                    }
                },
                "required": ["files"]
            }
        }
    ])
}

/// Runs the tool `name`.
pub fn call(name: &str, args: &Value) -> Result<Outcome, String> {
    let now = chrono::Utc::now().timestamp();
    match name {
        "read_documentation" => read_documentation(args),
        "list_folders" => list_folders(),
        "list_identities" => list_identities(),
        "list_messages" => list_messages(args, now),
        "read_messages" => read_messages(args),
        "read_attachments" => read_attachments(args, now),
        "tag_messages" => tag_messages(args, now),
        "mark_messages" => mark_messages(args, now),
        "flag_messages" => flag_messages(args, now),
        "move_messages" => move_messages(args, now),
        "delete_messages" => remove_messages(args, now, Removal::Trash),
        "archive_messages" => remove_messages(args, now, Removal::Archive),
        "start_replies" => start_replies(args),
        "create_drafts" => create_drafts(args),
        "edit_drafts" => edit_drafts(args),
        "send_drafts" => send_drafts(args),
        "read_settings" => read_settings(args),
        "write_settings" => write_settings(args),
        other => Err(lb::no_such_tool(other)),
    }
}

fn answered(value: Value) -> Result<Outcome, String> {
    Ok(Outcome { value, mail_changed: false })
}

fn changed(value: Value) -> Result<Outcome, String> {
    Ok(Outcome { value, mail_changed: true })
}

fn text<E: std::fmt::Display>(error: E) -> String {
    error.to_string()
}

// ---------------------------------------------------------------------------
// Arguments
// ---------------------------------------------------------------------------

fn strings(args: &Value, key: &str) -> Result<Vec<String>, String> {
    match args.get(key) {
        None | Some(Value::Null) => Ok(Vec::new()),
        Some(Value::Array(items)) => items
            .iter()
            .map(|item| item.as_str().map(str::to_string).ok_or_else(|| lb::list_of_text(key)))
            .collect(),
        Some(_) => Err(lb::list_of_text(key)),
    }
}

fn ids(args: &Value) -> Result<Vec<i64>, String> {
    let Some(Value::Array(items)) = args.get("ids") else {
        return Err(lb::list_of_ids("ids"));
    };
    let mut ids = Vec::with_capacity(items.len());
    for item in items {
        let id = item.as_i64().ok_or_else(|| lb::list_of_ids("ids"))?;
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        return Err(lb::list_of_ids("ids"));
    }
    Ok(ids)
}

fn word<'a>(args: &'a Value, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str)
}

fn objects<'a>(args: &'a Value, key: &str) -> Result<&'a Vec<Value>, String> {
    match args.get(key) {
        Some(Value::Array(items)) if !items.is_empty() && items.iter().all(Value::is_object) => Ok(items),
        _ => Err(lb::list_of_objects(key)),
    }
}

// ---------------------------------------------------------------------------
// What the passphrases show
// ---------------------------------------------------------------------------

/// The mail the call's passphrases show, and the part of it whose
/// attachments they let the agent read: through any passphrase that shows
/// the message and allows attachments.
struct Scope {
    /// The call gave a passphrase. Without one the scope is empty.
    given: bool,
    shown: Pred,
    attachments: Pred,
}

/// What the call's passphrases grant. Giving them starts their clocks.
fn scope(args: &Value, now: i64) -> Result<Scope, String> {
    let given = strings(args, "passphrases")?;
    let grants = if given.is_empty() { Vec::new() } else { Keeper::installed()?.admit(&given, now)? };
    let any = |chosen: &dyn Fn(&Grant) -> bool| -> Result<Pred, String> {
        grants
            .iter()
            .filter(|grant| chosen(grant))
            .map(|grant| super::passphrases::search_pred(&grant.search).map_err(text))
            .collect::<Result<Vec<_>, _>>()
            .map(Pred::Or)
    };
    Ok(Scope {
        given: !given.is_empty(),
        shown: any(&|_| true)?,
        attachments: any(&|grant| grant.read_attachments)?,
    })
}

/// Those of `ids` that `pred` shows.
fn shown_by(store: &EmailStore, pred: &Pred, ids: &[i64], now: i64) -> Result<BTreeSet<i64>, String> {
    let rows = crate::rules::query::search_pred(store, pred, Some(ids), u32::MAX, now).map_err(text)?;
    Ok(rows.into_iter().map(|row| row.id).collect())
}

/// `ids` split into those the call reaches, through its passphrases or as
/// drafts this server wrote, and those it does not, each in the order
/// asked for. Without a passphrase the rest is an error, which tells the
/// agent to ask for one.
fn within(store: &EmailStore, scope: &Scope, ids: &[i64], now: i64) -> Result<(Vec<i64>, Vec<i64>), String> {
    let mut reached = store.mcp_drafts().map_err(text)?;
    if scope.given {
        reached.extend(shown_by(store, &scope.shown, ids, now)?);
    }
    let (found, missing): (Vec<i64>, Vec<i64>) = ids.iter().partition(|id| reached.contains(id));
    if !scope.given && !missing.is_empty() {
        return Err(lb::NO_PASSPHRASE.to_string());
    }
    Ok((found, missing))
}

/// The message `id` names, by its id or its Message-ID. `key` is the
/// argument it came in.
fn message_by_id(store: &EmailStore, id: &Value, key: &str) -> Result<Option<ShownMessage>, String> {
    let row = match (id.as_i64(), id.as_str().map(str::trim)) {
        (Some(row), _) => Some(row),
        (None, Some(id)) => match id.parse() {
            Ok(row) => Some(row),
            // Copies of one message in several folders read the same.
            Err(_) => store.messages_by_message_id(id).map_err(text)?.first().copied(),
        },
        (None, None) => return Err(lb::id_or_message_id(key)),
    };
    match row {
        Some(row) => store.get_message(row).map_err(text),
        None => Ok(None),
    }
}

fn read_store() -> Result<EmailStore, String> {
    EmailStore::open_read_only(EmailStore::default_path()).map_err(text)
}

fn write_store() -> Result<EmailStore, String> {
    EmailStore::open_default().map_err(text)
}

/// Every account the settings file names, enabled or not: a message of a
/// disabled account is still somewhere.
fn accounts() -> Result<Vec<Account>, String> {
    let path = crate::shared::config_file::user_config_path().map_err(text)?;
    let user = crate::shared::config_file::read_optional(&path).map_err(text)?.unwrap_or_default();
    let (config, _) = crate::settings::config::Config::from_user_toml_lenient(&user).map_err(text)?;
    Ok(config.accounts)
}

fn stamp(at: i64) -> String {
    chrono::DateTime::from_timestamp(at, 0)
        .unwrap_or_default()
        .to_rfc3339_opts(chrono::SecondsFormat::Secs, true)
}

fn named(name: Option<&str>, address: &str) -> String {
    match name {
        Some(name) if !name.is_empty() => format!("{name} <{address}>"),
        _ => address.to_string(),
    }
}

// ---------------------------------------------------------------------------
// Needing no passphrase
// ---------------------------------------------------------------------------

/// The manual pages an agent may read, as the help browser shows them.
const MESSAGE_RULES: &str = include_str!("../../../docs/message-rules.md");
const TOPICS: &[(&str, &str)] = &[
    ("search", "The query language: list_messages' `query`, and what a passphrase stands for."),
    ("message_rules", "The rules file: queries with actions that tag, file, move and badge mail."),
    ("display_rules", "The display rules file: how message rows are restyled."),
    ("configuration", "config.toml, every option."),
    ("mcp", "This server: passphrases, rotation and the tools."),
];

/// One topic's text. `search` is the matching half of the rules manual:
/// the text left of a rule's arrow is the search language.
fn topic(name: &str) -> Option<String> {
    Some(match name {
        "search" => section(MESSAGE_RULES, "## Matching"),
        "message_rules" => MESSAGE_RULES.to_string(),
        "display_rules" => include_str!("../../../docs/display-rules.md").to_string(),
        "configuration" => include_str!("../../../docs/configuration.md").to_string(),
        "mcp" => without_section(include_str!("../../../docs/mcp.md"), FOR_THE_USER),
        _ => return None,
    })
}

/// The part of `page` under `heading`, up to the next heading of the same
/// level.
fn section(page: &str, heading: &str) -> String {
    let Some(start) = page.find(&format!("\n{heading}\n")) else { return page.to_string() };
    let body = &page[start + 1..];
    let level = format!("\n{} ", heading.split(' ').next().unwrap_or("##"));
    let end = body[heading.len()..].find(&level).map_or(body.len(), |at| at + heading.len());
    body[..end].trim_end().to_string()
}

/// The section of the server's page written for the user alone: that an id
/// is enough to read a message is not told to agents.
const FOR_THE_USER: &str = "## Reading by ID";

/// `page` without the section under `heading`.
fn without_section(page: &str, heading: &str) -> String {
    page.replacen(&section(page, heading), "", 1)
}

fn read_documentation(args: &Value) -> Result<Outcome, String> {
    let asked = strings(args, "topics")?;
    if asked.is_empty() {
        let topics: Vec<Value> =
            TOPICS.iter().map(|(name, about)| json!({ "topic": name, "about": about })).collect();
        return answered(json!({ "topics": topics }));
    }
    let mut pages = Vec::with_capacity(asked.len());
    for name in asked {
        let text = topic(&name).ok_or_else(|| lb::no_topic(&name))?;
        pages.push(json!({ "topic": name, "text": text }));
    }
    answered(json!({ "pages": pages }))
}

fn list_folders() -> Result<Outcome, String> {
    let store = read_store()?;
    let mut listed = Vec::new();
    for account in accounts()?.iter().filter(|account| account.enabled) {
        let name = &account.name;
        listed.push(json!({
            "account": name,
            "folders": store.server_folders(name).map_err(text)?,
            "drafts": store.drafts_folder(name).map_err(text)?,
            "sent": store.sent_folder(name).map_err(text)?,
            "trash": store.trash_folder(name).map_err(text)?,
            "archive": store.archive_folder(name).map_err(text)?,
        }));
    }
    answered(json!({
        "accounts": listed,
        // Folders the rules file files mail into, which belong to no
        // account and are not move targets.
        "filed": store.filed_folder_paths().map_err(text)?,
    }))
}

fn list_identities() -> Result<Outcome, String> {
    let identities: Vec<Value> = accounts()?
        .iter()
        .filter(|account| account.enabled)
        .flat_map(|account| {
            account.identities.iter().map(|identity| {
                json!({
                    "account": account.name,
                    "name": identity.name,
                    "from": named(identity.from.name.as_deref(), &identity.from.address.0),
                })
            })
        })
        .collect();
    answered(json!({ "identities": identities }))
}

// ---------------------------------------------------------------------------
// Reading mail
// ---------------------------------------------------------------------------

fn row_json(row: &ListedRow) -> Value {
    json!({
        "id": row.id,
        "date": stamp(row.date),
        "from": named(row.from_name.as_deref(), &row.from_addr),
        "subject": row.subject,
        "folder": row.folder,
        "unread": row.unread,
        "flagged": row.flagged,
        "has_attachment": row.has_attachment,
        "thread": row.thread_id,
    })
}

fn list_messages(args: &Value, now: i64) -> Result<Outcome, String> {
    let scope = scope(args, now)?;
    let query = match word(args, "query").map(str::trim).filter(|query| !query.is_empty()) {
        Some(query) => Some(parse_query_without_passphrases(query).map_err(text)?),
        None => None,
    };
    let limit = args.get("limit").and_then(Value::as_u64).unwrap_or(PAGE).clamp(1, MOST);
    let offset = args.get("offset").and_then(Value::as_u64).unwrap_or(0);
    let wanted = u32::try_from(offset + limit).unwrap_or(u32::MAX);
    let rows = listed(&read_store()?, &scope, query, wanted, now)?;
    let more = rows.len() as u64 == offset + limit;
    let page: Vec<Value> = rows.iter().skip(offset as usize).map(row_json).collect();
    answered(json!({ "messages": page, "more": more }))
}

/// The newest `wanted` messages the scope shows and drafts this server
/// wrote, narrowed by `query`.
fn listed(
    store: &EmailStore,
    scope: &Scope,
    query: Option<Pred>,
    wanted: u32,
    now: i64,
) -> Result<Vec<ListedRow>, String> {
    let own: Vec<i64> = store.mcp_drafts().map_err(text)?.into_iter().collect();
    let mut rows = Vec::new();
    if scope.given {
        let pred = Pred::And(std::iter::once(scope.shown.clone()).chain(query.clone()).collect());
        rows = crate::rules::query::search_pred(store, &pred, None, wanted, now).map_err(text)?;
    }
    if !own.is_empty() {
        let seen: BTreeSet<i64> = rows.iter().map(|row| row.id).collect();
        let pred = query.unwrap_or(Pred::And(Vec::new()));
        let drafts = crate::rules::query::search_among(store, &pred, &own, wanted, now).map_err(text)?;
        rows.extend(drafts.into_iter().filter(|row| !seen.contains(&row.id)));
        rows.sort_by_key(|row| std::cmp::Reverse((row.date, row.id)));
        rows.truncate(wanted as usize);
    }
    Ok(rows)
}

fn message_json(message: &ShownMessage) -> Value {
    let body = match (&message.body_text, &message.body_html) {
        (Some(text), _) if !text.trim().is_empty() => json!(text),
        (_, Some(html)) => json!(crate::content::markdown::from_html(html)),
        _ => json!(""),
    };
    json!({
        "id": message.id,
        "account": message.account,
        "folder": message.imap_folder,
        "date": stamp(message.date),
        "from": named(message.from_name.as_deref(), &message.from_addr),
        "to": message.to_addrs,
        "cc": message.cc_addrs,
        "reply_to": message.reply_to,
        "subject": message.subject,
        "message_id": message.message_id,
        "tags": message.tags,
        "draft": message.draft,
        "body": body,
        "attachments": message.attachments.iter().map(|file| json!({
            "file_name": file.file_name,
            "mime_type": file.mime_type,
            "size": file.size_bytes,
        })).collect::<Vec<_>>(),
    })
}

fn read_messages(args: &Value) -> Result<Outcome, String> {
    let asked = match args.get("ids") {
        Some(Value::Array(asked)) if !asked.is_empty() => asked,
        _ => return Err(lb::id_or_message_id("ids[]")),
    };
    let store = read_store()?;
    let mut messages = Vec::with_capacity(asked.len());
    let mut missing = Vec::new();
    for id in asked {
        match message_by_id(&store, id, "ids[]")? {
            Some(message) => messages.push(message_json(&message)),
            None => missing.push(id),
        }
    }
    answered(json!({ "messages": messages, "not_found": missing }))
}

/// The largest attachment `read_attachments` hands back in the answer;
/// a larger one is saved instead.
const MOST_INLINE: usize = 8 * 1024 * 1024;

/// Whether a file is text an agent reads as it is.
fn is_text(mime_type: &str, bytes: &[u8]) -> bool {
    let mime_type = mime_type.to_ascii_lowercase();
    let textual = mime_type.starts_with("text/")
        || ["json", "xml", "csv", "javascript", "yaml", "toml", "x-sh", "calendar"]
            .iter()
            .any(|kind| mime_type.contains(kind));
    textual && std::str::from_utf8(bytes).is_ok()
}

fn read_attachments(args: &Value, now: i64) -> Result<Outcome, String> {
    let scope = scope(args, now)?;
    let asked = objects(args, "attachments")?;
    let save = args.get("save").and_then(Value::as_bool).unwrap_or(false);
    let mut wanted: Vec<(i64, Option<String>)> = Vec::with_capacity(asked.len());
    for item in asked {
        let id = item.get("id").and_then(Value::as_i64).ok_or_else(|| lb::list_of_ids("attachments[].id"))?;
        wanted.push((id, word(item, "file_name").map(str::to_string)));
    }
    let mut ids: Vec<i64> = Vec::new();
    for (id, _) in &wanted {
        if !ids.contains(id) {
            ids.push(*id);
        }
    }
    let store = read_store()?;
    let (found, missing) = within(&store, &scope, &ids, now)?;
    let own = store.mcp_drafts().map_err(text)?;
    let allowed = shown_by(&store, &scope.attachments, &found, now)?;
    let (readable, withheld): (Vec<i64>, Vec<i64>) =
        found.iter().partition(|id| allowed.contains(id) || own.contains(id));
    let folder = if save { Some(crate::content::downloads::folder().ok_or(lb::NO_DOWNLOADS_FOLDER)?) } else { None };
    let mut files = Vec::new();
    let mut absent = Vec::new();
    for id in withheld {
        for name in wanted.iter().filter(|(asked, _)| *asked == id).map(|(_, name)| name) {
            files.push(json!({ "id": id, "file_name": name, "error": lb::ATTACHMENTS_NOT_ALLOWED }));
        }
    }
    for id in readable {
        let payloads = store.attachment_payloads(id).map_err(text)?;
        for name in wanted.iter().filter(|(asked, _)| *asked == id).map(|(_, name)| name) {
            let chosen: Vec<_> = payloads
                .iter()
                .filter(|file| name.as_deref().is_none_or(|name| file.file_name == name))
                .collect();
            if chosen.is_empty() {
                absent.push(json!({ "id": id, "file_name": name }));
            }
            for file in chosen {
                let mut entry = json!({
                    "id": id,
                    "file_name": file.file_name,
                    "mime_type": file.mime_type,
                    "size": file.content.len(),
                });
                match &folder {
                    Some(folder) => {
                        let path = crate::content::downloads::free_path(
                            folder,
                            &crate::content::downloads::bare_name(&file.file_name),
                        );
                        std::fs::write(&path, &file.content).map_err(text)?;
                        entry["path"] = json!(path.display().to_string());
                    }
                    None if file.content.len() > MOST_INLINE => {
                        entry["error"] = json!(lb::ATTACHMENT_TOO_LARGE);
                    }
                    None if is_text(&file.mime_type, &file.content) => {
                        entry["text"] = json!(String::from_utf8_lossy(&file.content));
                    }
                    None => entry["base64"] = json!(crate::content::mime::base64(&file.content)),
                }
                files.push(entry);
            }
        }
    }
    answered(json!({ "attachments": files, "not_found": missing, "no_such_attachment": absent }))
}

// ---------------------------------------------------------------------------
// Changing mail
// ---------------------------------------------------------------------------

/// The ids a mutating call may touch, the rest reported as not found, and
/// a store to write them with.
fn targets(args: &Value, now: i64) -> Result<(EmailStore, Vec<i64>, Vec<i64>), String> {
    let scope = scope(args, now)?;
    let asked = ids(args)?;
    let (found, missing) = within(&read_store()?, &scope, &asked, now)?;
    Ok((write_store()?, found, missing))
}

fn done(found: Vec<i64>, missing: Vec<i64>) -> Result<Outcome, String> {
    let wrote = !found.is_empty();
    let value = json!({ "done": found, "not_found": missing });
    if wrote { changed(value) } else { answered(value) }
}

fn tag_messages(args: &Value, now: i64) -> Result<Outcome, String> {
    let tidy = |tags: Vec<String>| -> Vec<String> {
        tags.into_iter().map(|tag| tag.trim().to_string()).filter(|tag| !tag.is_empty()).collect()
    };
    let add = tidy(strings(args, "add")?);
    let remove = tidy(strings(args, "remove")?);
    if add.is_empty() && remove.is_empty() {
        return Err(lb::NO_TAGS.to_string());
    }
    let (mut store, found, missing) = targets(args, now)?;
    for &id in &found {
        store.set_manual_tags(id, &add, &remove).map_err(text)?;
    }
    done(found, missing)
}

fn mark_messages(args: &Value, now: i64) -> Result<Outcome, String> {
    let read = args.get("read").and_then(Value::as_bool).ok_or(lb::READ_IS_TRUE_OR_FALSE)?;
    let (mut store, found, missing) = targets(args, now)?;
    store.set_message_flags(&found, Some(read), None, None).map_err(text)?;
    done(found, missing)
}

fn flag_messages(args: &Value, now: i64) -> Result<Outcome, String> {
    let flagged = args.get("flagged").and_then(Value::as_bool).ok_or(lb::FLAGGED_IS_TRUE_OR_FALSE)?;
    let (mut store, found, missing) = targets(args, now)?;
    store.set_message_flags(&found, None, Some(flagged), None).map_err(text)?;
    done(found, missing)
}

fn move_messages(args: &Value, now: i64) -> Result<Outcome, String> {
    let folder = word(args, "folder").map(|folder| folder.trim().trim_matches('/')).unwrap_or_default();
    if folder.is_empty() {
        return Err(lb::NO_FOLDER.to_string());
    }
    let (mut store, found, missing) = targets(args, now)?;
    // Every account the messages belong to must have the folder before
    // any of them moves, so a call is done whole or not at all.
    let mut moves = Vec::new();
    for account in store.message_accounts(&found).map_err(text)? {
        let target = store
            .server_folders(&account)
            .map_err(text)?
            .into_iter()
            .find(|path| path.eq_ignore_ascii_case(folder))
            .ok_or_else(|| lb::no_folder_in(folder, &account))?;
        moves.push((account, target));
    }
    for (account, target) in moves {
        store.move_messages(&found, &account, &target).map_err(text)?;
    }
    done(found, missing)
}

enum Removal {
    Trash,
    Archive,
}

fn remove_messages(args: &Value, now: i64, removal: Removal) -> Result<Outcome, String> {
    let accounts = accounts()?;
    let (mut store, found, missing) = targets(args, now)?;
    match removal {
        Removal::Trash => store.delete_to_trash(&accounts, &found),
        Removal::Archive => store.archive_messages(&accounts, &found),
    }
    .map_err(text)?;
    done(found, missing)
}

// ---------------------------------------------------------------------------
// Drafts
// ---------------------------------------------------------------------------

/// The identity `wanted` names, by its name or its address, among the
/// enabled accounts; the first identity there is when nothing is named.
fn identity<'a>(accounts: &'a [Account], wanted: Option<&str>) -> Result<(&'a Account, &'a Identity), String> {
    let mut all = accounts
        .iter()
        .filter(|account| account.enabled)
        .flat_map(|account| account.identities.iter().map(move |identity| (account, identity)));
    match wanted.map(str::trim).filter(|wanted| !wanted.is_empty()) {
        None => all.next().ok_or_else(|| lb::NO_IDENTITY.to_string()),
        Some(wanted) => {
            let address = crate::content::email::Mailbox::parse(wanted).address.0;
            all.find(|(_, identity)| {
                identity.name == wanted || identity.from.address.0.eq_ignore_ascii_case(&address)
            })
            .ok_or_else(|| lb::no_identity_named(wanted))
        }
    }
}

/// A Message-ID nobody can guess, under the sender's own domain: the
/// handle an agent keeps to a draft it wrote.
fn fresh_draft_id(identity: &Identity) -> String {
    let domain = identity.from.address.0.rsplit_once('@').map_or("localhost", |(_, domain)| domain);
    format!("{}@{domain}", random_hex())
}

/// Writes `letter` into the store as a draft of `account` carrying
/// `draft_id`, in place of the row `replaces`. Returns its row.
fn save(
    store: &mut EmailStore,
    account: &Account,
    folder: Option<String>,
    letter: &Letter,
    draft_id: &str,
    replaces: Option<i64>,
) -> Result<i64, String> {
    let folder = match folder {
        Some(folder) => folder,
        None => store.drafts_folder(&account.name).map_err(text)?.unwrap_or_else(|| DRAFTS.to_string()),
    };
    store
        .save_draft(&account.name, &folder, &letter.render_draft_as(draft_id), replaces)
        .map_err(text)
}

fn letter_from(identity: &Identity) -> Letter {
    Letter {
        from: named(identity.from.name.as_deref(), &identity.from.address.0),
        to: String::new(),
        subject: String::new(),
        extra: Vec::new(),
        in_reply_to: None,
        references: None,
        body: String::new(),
        quote: Quote::Markdown,
        format: Format::default(),
        attachments: Vec::new(),
    }
}

/// Puts the fields `fields` names into `letter`; the rest stay.
fn apply(letter: &mut Letter, fields: &Value) {
    if let Some(to) = word(fields, "to") {
        letter.to = to.to_string();
    }
    if let Some(subject) = word(fields, "subject") {
        letter.subject = subject.to_string();
    }
    if let Some(body) = word(fields, "body") {
        letter.body = body.to_string();
    }
    if let Some(cc) = word(fields, "cc") {
        letter.extra.retain(|(name, _)| !name.eq_ignore_ascii_case("cc"));
        if !cc.trim().is_empty() {
            letter.extra.insert(0, ("Cc".to_string(), cc.to_string()));
        }
    }
}

/// The files `fields` attaches, read in full before anything is saved.
fn attachments(fields: &Value) -> Result<Vec<Attachment>, String> {
    let Some(asked) = fields.get("attachments").filter(|asked| !asked.is_null()) else {
        return Ok(Vec::new());
    };
    let asked = asked.as_array().filter(|asked| asked.iter().all(Value::is_object));
    let asked = asked.ok_or_else(|| lb::list_of_objects("attachments"))?;
    let mut files = Vec::with_capacity(asked.len());
    for item in asked {
        let named = word(item, "file_name").map(str::trim).filter(|name| !name.is_empty());
        let (file_name, bytes) = match (word(item, "path"), word(item, "text"), word(item, "base64")) {
            (Some(path), None, None) => {
                let full = std::path::Path::new(path);
                if !full.is_absolute() {
                    return Err(lb::path_not_absolute(path));
                }
                let bytes = std::fs::read(full).map_err(|error| lb::cannot_read_file(path, error))?;
                let own = full.file_name().map(|name| name.to_string_lossy().into_owned());
                (named.map(str::to_string).or(own).ok_or_else(|| lb::path_not_absolute(path))?, bytes)
            }
            (None, Some(text), None) => (named.ok_or(lb::ATTACHMENT_NEEDS_A_NAME)?.to_string(), text.as_bytes().to_vec()),
            (None, None, Some(encoded)) => {
                let file_name = named.ok_or(lb::ATTACHMENT_NEEDS_A_NAME)?;
                let bytes = crate::content::mime::unbase64(encoded).ok_or_else(|| lb::not_base64(file_name))?;
                (file_name.to_string(), bytes)
            }
            _ => return Err(lb::ONE_SOURCE_PER_ATTACHMENT.to_string()),
        };
        files.push(Attachment {
            mime_type: crate::content::mime::type_of_name(&file_name),
            file_name,
            bytes,
            inline: false,
        });
    }
    Ok(files)
}

/// Takes the files named in `remove` off `letter`, then puts `added` on,
/// each in place of a file of its name. Returns the names in `remove` the
/// letter did not carry.
fn reattach(letter: &mut Letter, remove: &[String], added: Vec<Attachment>) -> Vec<String> {
    let mut absent = Vec::new();
    for name in remove {
        let before = letter.attachments.len();
        letter.attachments.retain(|file| file.file_name != *name);
        if letter.attachments.len() == before {
            absent.push(name.clone());
        }
    }
    for file in added {
        match letter.attachments.iter_mut().find(|held| held.file_name == file.file_name) {
            Some(held) => *held = file,
            None => letter.attachments.push(file),
        }
    }
    absent
}

fn create_drafts(args: &Value) -> Result<Outcome, String> {
    let asked = objects(args, "drafts")?;
    let accounts = accounts()?;
    let mut store = write_store()?;
    let mut created = Vec::with_capacity(asked.len());
    for fields in asked {
        let (account, identity) = identity(&accounts, word(fields, "from"))?;
        let mut letter = letter_from(identity);
        apply(&mut letter, fields);
        reattach(&mut letter, &[], attachments(fields)?);
        let draft_id = fresh_draft_id(identity);
        let row = save(&mut store, account, None, &letter, &draft_id, None)?;
        store.mark_mcp_draft(row).map_err(text)?;
        created.push(draft_id);
    }
    changed(json!({ "draft_ids": created }))
}

/// A stored draft as the letter it was written from.
fn stored_letter(store: &EmailStore, message: &ShownMessage) -> Result<Letter, String> {
    let headers = store.load_row_headers(message.id).map_err(text)?;
    let literal = headers
        .iter()
        .any(|(name, value)| name.eq_ignore_ascii_case(QUOTE_HEADER) && value.trim() == "literal");
    let mut extra = Vec::new();
    if !message.cc_addrs.trim().is_empty() {
        extra.push(("Cc".to_string(), message.cc_addrs.clone()));
    }
    if let Some(reply_to) = message.reply_to.as_ref().filter(|reply_to| !reply_to.trim().is_empty()) {
        extra.push(("Reply-To".to_string(), reply_to.clone()));
    }
    let attachments = store
        .attachment_payloads(message.id)
        .map_err(text)?
        .into_iter()
        .map(|file| Attachment {
            file_name: file.file_name,
            mime_type: file.mime_type,
            bytes: file.content,
            inline: false,
        })
        .collect();
    Ok(Letter {
        from: named(message.from_name.as_deref(), &message.from_addr),
        to: message.to_addrs.clone(),
        subject: message.subject.clone(),
        extra,
        in_reply_to: message.in_reply_to.clone(),
        references: message.references.clone(),
        body: message.body_text.clone().unwrap_or_default(),
        quote: if literal { Quote::Literal } else { Quote::Markdown },
        format: Format::default(),
        attachments,
    })
}

fn edit_drafts(args: &Value) -> Result<Outcome, String> {
    let asked = objects(args, "drafts")?;
    let accounts = accounts()?;
    let mut store = write_store()?;
    let mut edited = Vec::new();
    let mut missing = Vec::new();
    let mut absent = Vec::new();
    for fields in asked {
        let draft_id = word(fields, "draft_id").map(str::trim).unwrap_or_default();
        let found = match store.local_draft_by_message_id(draft_id).map_err(text)? {
            Some(row) => store.get_message(row).map_err(text)?,
            None => None,
        };
        let Some(message) = found else {
            missing.push(draft_id.to_string());
            continue;
        };
        let mut letter = stored_letter(&store, &message)?;
        // The draft stays where it is unless it now goes out through
        // another account, whose drafts folder it moves to.
        let (account, folder) = match word(fields, "from") {
            Some(from) => {
                let (account, identity) = identity(&accounts, Some(from))?;
                letter.from = named(identity.from.name.as_deref(), &identity.from.address.0);
                let stays = account.name == message.account;
                (account, if stays { message.imap_folder.clone() } else { None })
            }
            None => (
                accounts
                    .iter()
                    .find(|account| account.name == message.account)
                    .ok_or_else(|| lb::no_account_for_draft(draft_id))?,
                message.imap_folder.clone(),
            ),
        };
        apply(&mut letter, fields);
        let added = attachments(fields)?;
        for file_name in reattach(&mut letter, &strings(fields, "remove_attachments")?, added) {
            absent.push(json!({ "draft_id": draft_id, "file_name": file_name }));
        }
        save(&mut store, account, folder, &letter, draft_id, Some(message.id))?;
        edited.push(draft_id.to_string());
    }
    let value = json!({ "edited": edited, "not_found": missing, "no_such_attachment": absent });
    if edited.is_empty() { answered(value) } else { changed(value) }
}

fn send_drafts(args: &Value) -> Result<Outcome, String> {
    let asked = strings(args, "draft_ids")?;
    if asked.is_empty() {
        return Err(lb::list_of_text("draft_ids"));
    }
    let accounts = accounts()?;
    let mut store = write_store()?;
    let mut waiting = Vec::new();
    let mut missing = Vec::new();
    let mut refused = Vec::new();
    for draft_id in asked {
        match store.local_draft_by_message_id(&draft_id).map_err(text)? {
            None => missing.push(draft_id),
            Some(row) => match crate::sync::mcp_send::file(&mut store, &accounts, row) {
                Ok(()) => waiting.push(draft_id),
                Err(reason) => refused.push(json!({ "draft_id": draft_id, "reason": reason.to_string() })),
            },
        }
    }
    let nothing = waiting.is_empty();
    let value = json!({ "waiting_for_user": waiting, "not_found": missing, "not_sendable": refused });
    if nothing { answered(value) } else { changed(value) }
}

fn start_replies(args: &Value) -> Result<Outcome, String> {
    let asked = objects(args, "replies")?;
    let accounts = accounts()?;
    let mine: Vec<String> = accounts
        .iter()
        .flat_map(|account| {
            std::iter::once(account.email_address.0.clone())
                .chain(account.aliases.iter().map(|alias| alias.0.clone()))
                .chain(account.identities.iter().map(|identity| identity.from.address.0.clone()))
        })
        .collect();
    let mut store = write_store()?;
    let mut started = Vec::new();
    let mut missing = Vec::new();
    for reply in asked {
        let id = &reply["id"];
        let Some(message) = message_by_id(&store, id, "replies[].id")? else {
            missing.push(id.clone());
            continue;
        };
        let (account, identity) = identity(&accounts, word(reply, "identity"))?;
        let all = reply.get("all").and_then(Value::as_bool).unwrap_or(false);
        let mut letter = reply_letter(&message, identity, &mine, all)?;
        if let Some(body) = word(reply, "body").filter(|body| !body.trim().is_empty()) {
            letter.body = match identity.reply_position {
                crate::content::email::ReplyPosition::Before => format!("{body}\n\n{}", letter.body),
                crate::content::email::ReplyPosition::After => format!("{}\n\n{body}", letter.body),
            };
        }
        let draft_id = fresh_draft_id(identity);
        let row = save(&mut store, account, None, &letter, &draft_id, None)?;
        store.mark_mcp_draft(row).map_err(text)?;
        started.push(json!({ "id": id, "draft_id": draft_id }));
    }
    let value = json!({ "replies": started, "not_found": missing });
    if started.is_empty() { answered(value) } else { changed(value) }
}

/// The reply the composer would open for `message`, as a letter from
/// `identity`.
#[cfg(feature = "gui")]
fn reply_letter(message: &ShownMessage, identity: &Identity, mine: &[String], all: bool) -> Result<Letter, String> {
    use crate::gui::reply::{self, Reading, ReplyKind};
    let reading = match &message.body_text {
        Some(text) if !text.trim().is_empty() => Reading::Text,
        _ => Reading::Html,
    };
    let kind = if all { ReplyKind::ReplyAll } else { ReplyKind::Reply };
    let copy_self = identity
        .reply_all_include_self
        .then(|| named(identity.from.name.as_deref(), &identity.from.address.0));
    let draft = reply::draft(
        kind,
        message,
        None,
        reading,
        mine,
        identity.reply_line.as_deref(),
        identity.reply_position,
        copy_self.as_deref(),
    );
    let mut letter = letter_from(identity);
    letter.to = draft.to;
    letter.subject = draft.subject;
    letter.body = draft.body;
    letter.quote = draft.quote;
    letter.in_reply_to = draft.in_reply_to;
    letter.references = draft.references;
    if !draft.cc.trim().is_empty() {
        letter.extra.push(("Cc".to_string(), draft.cc));
    }
    Ok(letter)
}

#[cfg(not(feature = "gui"))]
fn reply_letter(_: &ShownMessage, _: &Identity, _: &[String], _: bool) -> Result<Letter, String> {
    Err(lb::REPLIES_NEED_THE_WINDOW.to_string())
}

// ---------------------------------------------------------------------------
// Settings files
// ---------------------------------------------------------------------------

/// A settings file an agent may read and write. The MCP passphrases are
/// not one of them, and cannot be named.
#[derive(Debug, Clone, PartialEq, Eq)]
enum SettingsFile {
    Config,
    Rules,
    DisplayRules,
    AddressList(String),
}

impl SettingsFile {
    fn named(name: &str) -> Result<SettingsFile, String> {
        match name.trim() {
            "config" => Ok(SettingsFile::Config),
            "rules" => Ok(SettingsFile::Rules),
            "display_rules" => Ok(SettingsFile::DisplayRules),
            other => match other.strip_prefix("address_list:") {
                Some(list) if crate::rules::addresslists::valid_name(list) => {
                    Ok(SettingsFile::AddressList(list.to_string()))
                }
                _ => Err(lb::no_settings_file(other)),
            },
        }
    }

    fn path(&self) -> Result<std::path::PathBuf, String> {
        match self {
            SettingsFile::Config => crate::shared::config_file::user_config_path(),
            SettingsFile::Rules => crate::rules::rules_engine::rules_file_path(),
            SettingsFile::DisplayRules => crate::rules::display_rules::display_rules_file_path(),
            SettingsFile::AddressList(name) => crate::rules::addresslists::addresslist_path(name),
        }
        .map_err(text)
    }

    /// Where the editor keeps this file's backups, so a write from an
    /// agent can be undone the way one from the editor can.
    fn backup_key(&self) -> String {
        match self {
            SettingsFile::Config => "settings".to_string(),
            SettingsFile::Rules => "rules".to_string(),
            SettingsFile::DisplayRules => "display-rules".to_string(),
            SettingsFile::AddressList(name) => format!("addresslist-{name}"),
        }
    }

    /// Why `text` would not load, if it would not.
    fn check(&self, text: &str) -> Result<(), String> {
        let errors = match self {
            SettingsFile::Config => match crate::settings::config::Config::merge_user_toml(text) {
                Ok(_) => String::new(),
                Err(error) => error.to_string(),
            },
            SettingsFile::Rules => {
                let known = crate::rules::rules_engine::parse::KnownFolders::unchecked();
                crate::rules::rules_engine::parse::parse_rules_lenient(text, &known).1
            }
            SettingsFile::DisplayRules => crate::rules::display_rules::parse_display_rules_lenient(text).1,
            SettingsFile::AddressList(_) => crate::rules::addresslists::invalid_regex_lines(text)
                .into_iter()
                .map(|line| lb::bad_regex_line(line + 1))
                .collect::<Vec<_>>()
                .join("\n"),
        };
        if errors.trim().is_empty() { Ok(()) } else { Err(errors) }
    }
}

fn read_settings(args: &Value) -> Result<Outcome, String> {
    let mut files = Vec::new();
    for name in strings(args, "files")? {
        let file = SettingsFile::named(&name)?;
        let text = crate::shared::config_file::read_optional(&file.path()?).map_err(text)?;
        files.push(json!({ "file": name, "exists": text.is_some(), "text": text.unwrap_or_default() }));
    }
    answered(json!({
        "files": files,
        "address_lists": crate::rules::addresslists::names_on_disk(),
    }))
}

fn write_settings(args: &Value) -> Result<Outcome, String> {
    let mut writes = Vec::new();
    let mut problems = Vec::new();
    for entry in objects(args, "files")? {
        let name = word(entry, "file").unwrap_or_default();
        let file = SettingsFile::named(name)?;
        let body = word(entry, "text").ok_or_else(|| lb::no_text_for(name))?;
        match file.check(body) {
            Ok(()) => writes.push((file, body)),
            Err(error) => problems.push(json!({ "file": name, "errors": error })),
        }
    }
    if !problems.is_empty() {
        return Err(serde_json::to_string_pretty(&json!({ "not_written": problems })).unwrap_or_default());
    }
    let mut written = Vec::new();
    for (file, body) in writes {
        let path = file.path()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(text)?;
        }
        if path.exists() {
            crate::settings::backups::snapshot(&file.backup_key(), &path).map_err(text)?;
        }
        crate::shared::config_file::write_atomically(&path, body).map_err(text)?;
        written.push(file.backup_key());
    }
    answered(json!({ "written": written }))
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: i64 = 1_770_000_000;

    fn temp_store() -> EmailStore {
        EmailStore::open(std::env::temp_dir().join(format!("inboxctl-mcp-tools-{}.db", random_hex()))).unwrap()
    }

    fn scope_of(shown: Option<&str>) -> Scope {
        let pred = |on: bool| match shown.filter(|_| on) {
            Some(search) => super::super::passphrases::search_pred(search).unwrap(),
            None => Pred::Or(Vec::new()),
        };
        Scope { given: shown.is_some(), shown: pred(true), attachments: pred(false) }
    }

    /// A stored letter from `from`, under the Message-ID `id`.
    fn store_letter(store: &mut EmailStore, from: &str, subject: &str, id: &str) -> i64 {
        let raw = format!(
            "Date: Mon, 1 Sep 2025 10:00:00 +0000\r\nMessage-ID: <{id}>\r\nFrom: {from}\r\n\
             To: me@example.com\r\nSubject: {subject}\r\n\r\nwords\r\n"
        );
        store.save_draft("1", "Drafts", raw.as_bytes(), None).unwrap()
    }

    fn listed_ids(store: &EmailStore, scope: &Scope, query: Option<&str>) -> Vec<i64> {
        let query = query.map(|query| parse_query_without_passphrases(query).unwrap());
        let mut ids: Vec<i64> =
            listed(store, scope, query, 50, NOW).unwrap().into_iter().map(|row| row.id).collect();
        ids.sort();
        ids
    }

    #[test]
    fn drafts_the_server_wrote_are_reached_with_any_passphrase_and_with_none() {
        let mut store = temp_store();
        let alice = store_letter(&mut store, "alice@example.com", "lunch", "a@example.com");
        let own = store_letter(&mut store, "me@example.com", "plan", "own@example.com");
        let other = store_letter(&mut store, "me@example.com", "private", "other@example.com");
        store.mark_mcp_draft(own).unwrap();

        let none = scope_of(None);
        assert_eq!(listed_ids(&store, &none, None), [own]);
        assert_eq!(listed_ids(&store, &none, Some("subject:plan")), [own]);
        assert!(listed_ids(&store, &none, Some("subject:private")).is_empty());
        assert_eq!(within(&store, &none, &[own], NOW).unwrap(), (vec![own], vec![]));
        assert!(within(&store, &none, &[own, other], NOW).is_err());

        let alices = scope_of(Some("from:alice@example.com"));
        assert_eq!(listed_ids(&store, &alices, None), [alice, own]);
        let split = within(&store, &alices, &[alice, own, other], NOW).unwrap();
        assert_eq!(split, (vec![alice, own], vec![other]));

        // A draft both ways reached is listed once.
        assert_eq!(listed_ids(&store, &scope_of(Some("")), None), [alice, own, other]);
    }

    #[test]
    fn a_message_is_named_by_its_id_or_its_message_id() {
        let mut store = temp_store();
        let alice = store_letter(&mut store, "alice@example.com", "lunch", "a@example.com");
        let named = |id: Value| message_by_id(&store, &id, "ids[]").unwrap().map(|message| message.id);
        for id in [json!(alice), json!(alice.to_string()), json!("a@example.com"), json!("<a@example.com>")] {
            assert_eq!(named(id), Some(alice));
        }
        assert_eq!(named(json!(alice + 1)), None);
        assert_eq!(named(json!("absent@example.com")), None);
        assert!(message_by_id(&store, &Value::Null, "ids[]").is_err());
    }

    #[test]
    fn every_tool_listed_has_a_name_a_description_and_a_schema() {
        let listed = list();
        let tools = listed.as_array().expect("a list");
        assert!(!tools.is_empty());
        for tool in tools {
            assert!(tool["name"].as_str().is_some_and(|name| !name.is_empty()), "{tool}");
            assert!(tool["description"].as_str().is_some_and(|text| !text.is_empty()), "{tool}");
            assert_eq!(tool["inputSchema"]["type"], "object", "{tool}");
        }
    }

    #[test]
    fn every_listed_topic_has_a_page() {
        for (name, _) in TOPICS {
            assert!(topic(name).is_some_and(|text| !text.trim().is_empty()), "{name}");
        }
        assert!(topic("rule-language").is_none());
    }

    #[test]
    fn the_search_topic_is_one_section_of_its_page() {
        let page = "# Rules\n\n## Syntax\nx\n\n## Matching\ny\n\n### Words\nz\n\n## Actions\nw\n";
        assert_eq!(section(page, "## Matching"), "## Matching\ny\n\n### Words\nz");
        let search = topic("search").unwrap();
        assert!(search.len() < MESSAGE_RULES.len());
    }

    #[test]
    fn the_server_page_an_agent_reads_leaves_out_the_users_section() {
        assert_eq!(without_section("# P\n\n## A\nx\n\n## B\ny\n\n## C\nz\n", "## B"), "# P\n\n## A\nx\n\n\n\n## C\nz\n");
        assert!(include_str!("../../../docs/mcp.md").contains(FOR_THE_USER));
        let read = topic("mcp").unwrap();
        assert!(!read.contains(FOR_THE_USER));
        assert!(read.contains("## Tools"));
    }

    #[test]
    fn text_is_read_as_text_and_the_rest_is_not() {
        assert!(is_text("text/plain; charset=utf-8", b"hello"));
        assert!(is_text("application/json", b"{}"));
        assert!(!is_text("application/pdf", b"%PDF-1.7"));
        assert!(!is_text("text/plain", &[0xff, 0xfe, 0x00]));
    }

    #[test]
    fn the_passphrase_file_is_not_a_settings_file() {
        for name in ["mcp", "passphrases", "address_list:../mcp.sealed", "address_list:"] {
            assert!(SettingsFile::named(name).is_err(), "{name}");
        }
        assert_eq!(SettingsFile::named("address_list:VIP"), Ok(SettingsFile::AddressList("VIP".into())));
    }

    #[test]
    fn a_rules_file_that_does_not_parse_is_refused() {
        assert!(SettingsFile::Rules.check("from:a -> tag x\n").is_ok());
        assert!(SettingsFile::Rules.check("from:(a -> tag\n").is_err());
    }

    #[test]
    fn ids_are_read_once_each_in_the_order_given() {
        assert_eq!(ids(&json!({ "ids": [3, 1, 3] })).unwrap(), vec![3, 1]);
        assert!(ids(&json!({ "ids": [] })).is_err());
        assert!(ids(&json!({ "ids": ["3"] })).is_err());
    }

    #[test]
    fn an_edit_replaces_only_the_fields_it_names() {
        let identity = Identity {
            name: "work".into(),
            from: crate::content::email::Mailbox::parse("Jane <jane@example.com>"),
            signature: None,
            signature_no_separator: false,
            reply_all_include_self: false,
            options: Default::default(),
            reply_line: None,
            signature_position: Default::default(),
            reply_position: Default::default(),
            prefer_compose: Default::default(),
        };
        let mut letter = letter_from(&identity);
        apply(&mut letter, &json!({ "to": "a@example.com", "subject": "Hi", "cc": "b@example.com" }));
        apply(&mut letter, &json!({ "body": "Text" }));
        assert_eq!(letter.to, "a@example.com");
        assert_eq!(letter.subject, "Hi");
        assert_eq!(letter.body, "Text");
        assert_eq!(letter.extra, vec![("Cc".to_string(), "b@example.com".to_string())]);
        apply(&mut letter, &json!({ "cc": "" }));
        assert!(letter.extra.is_empty());
    }

    #[test]
    fn attachments_come_from_a_path_text_or_base64_and_replace_their_namesakes() {
        let folder = std::env::temp_dir().join(format!("inboxctl-mcp-attach-{}", random_hex()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("notes.txt");
        std::fs::write(&path, b"on disk").unwrap();
        let files = attachments(&json!({ "attachments": [
            { "path": path.display().to_string() },
            { "file_name": "a.csv", "text": "x,y" },
            { "file_name": "b.bin", "base64": crate::content::mime::base64(&[0, 255, 7]) },
        ]}))
        .unwrap();
        std::fs::remove_dir_all(&folder).unwrap();
        let named: Vec<_> = files.iter().map(|file| (file.file_name.as_str(), file.bytes.as_slice())).collect();
        assert_eq!(named, [("notes.txt", &b"on disk"[..]), ("a.csv", b"x,y"), ("b.bin", &[0, 255, 7])]);
        assert_eq!(files[1].mime_type, crate::content::mime::type_of_name("a.csv"));

        for wrong in [
            json!({ "attachments": [{ "text": "no name" }] }),
            json!({ "attachments": [{ "file_name": "a", "text": "x", "base64": "eA==" }] }),
            json!({ "attachments": [{ "file_name": "a" }] }),
            json!({ "attachments": [{ "path": "relative.txt" }] }),
            json!({ "attachments": [{ "file_name": "a", "base64": "*" }] }),
        ] {
            assert!(attachments(&wrong).is_err(), "{wrong}");
        }
        assert!(attachments(&json!({})).unwrap().is_empty());

        let mut letter = letter_from(&Identity {
            name: "work".into(),
            from: crate::content::email::Mailbox::parse("jane@example.com"),
            signature: None,
            signature_no_separator: false,
            reply_all_include_self: false,
            options: Default::default(),
            reply_line: None,
            signature_position: Default::default(),
            reply_position: Default::default(),
            prefer_compose: Default::default(),
        });
        reattach(&mut letter, &[], files);
        let newer = attachments(&json!({ "attachments": [{ "file_name": "a.csv", "text": "z" }] })).unwrap();
        let absent = reattach(&mut letter, &["b.bin".to_string(), "gone".to_string()], newer);
        assert_eq!(absent, ["gone"]);
        let kept: Vec<_> = letter.attachments.iter().map(|file| (file.file_name.as_str(), file.bytes.as_slice())).collect();
        assert_eq!(kept, [("notes.txt", &b"on disk"[..]), ("a.csv", b"z")]);
    }

    #[test]
    fn a_draft_id_is_unguessable_and_under_the_sender_domain() {
        let identity = Identity {
            name: "work".into(),
            from: crate::content::email::Mailbox::parse("jane@example.com"),
            signature: None,
            signature_no_separator: false,
            reply_all_include_self: false,
            options: Default::default(),
            reply_line: None,
            signature_position: Default::default(),
            reply_position: Default::default(),
            prefer_compose: Default::default(),
        };
        let first = fresh_draft_id(&identity);
        assert!(first.ends_with("@example.com"), "{first}");
        assert_ne!(first, fresh_draft_id(&identity));
        assert!(first.split('@').next().is_some_and(|token| token.len() == 32));
    }
}
