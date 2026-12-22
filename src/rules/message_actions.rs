//! What a display rule's `action` clause asks a program, and what it may
//! answer.
//!
//! Some mail is a set of controls. A failed CI run carries a repository and
//! a run id, and the only useful response is to start the run again. The
//! rule language does no capturing: a rule names a program, and the program
//! reads the message and decides what to offer. Parsing a run id out of a
//! body belongs in the reader's own script, in whatever language they like,
//! where it can change without a release of this program.
//!
//! # The contract
//!
//! The program is run with the message as one JSON object on stdin. It
//! exits 0 with one JSON object on stdout:
//!
//! ```json
//! { "buttons": [{"label": "Retry", "command": "gh run rerun -R o/r 341"}],
//!   "body": [{"text": "coverage failed\n", "color": "red"},
//!            {"text": "o/r"}, " run ", {"text": "341", "bold": true}] }
//! ```
//!
//! Every field is optional, so `{}` is a valid way to offer nothing.
//!
//! A third field is not drawn at all. `code` is a one-time code the
//! program read out of the message, handed to the system so the browser
//! asking for one can offer it:
//!
//! ```json
//! { "code": {"value": "481923", "domain": "accounts.example.net"} }
//! ```
//!
//! That is also why these programs run for mail as it arrives and not
//! only for the message someone opened: a code is wanted while the
//! browser is still asking, which is well before the message is read.
//!
//! `body` is one string, or a flat list of runs, each a string or an object
//! carrying `text` with `color`, `background` and `bold`. There is no
//! nesting: the block is one stream of text and the newlines in it make the
//! lines, so a run may hold a newline and two runs may sit on one line.
//!
//! Every string is read for ANSI escapes as well, which is how a tool run
//! behind a button keeps the colors it printed.
//!
//! # Room to grow
//!
//! A field or an attribute this version does not know is ignored. A program
//! written for a later release keeps working here, and one written today
//! keeps working after that release adds to either shape.
//!
//! A line's color is kept as the reader wrote it and resolved when it is
//! drawn, not here. The named colors belong to the active theme, and an
//! answer is cached for as long as the message stays open.

use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};

use crate::command::{self, End};
use crate::rules::rules_engine::eval::MessageFacts;
use crate::store::ShownMessage;

/// How long a program has to answer, and how long a button's command has to
/// run. Long enough for a network round trip, short enough that a program
/// which hangs does not hold a worker thread for the session.
pub const TIMEOUT: Duration = Duration::from_secs(10);

/// The directory a bare action name is looked up in, beside the
/// `display-rules` file that names it.
pub fn actions_dir_path() -> Result<PathBuf, Box<dyn std::error::Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("actions"))
}

// ---------------------------------------------------------------- request

/// The message, as the action program sees it.
#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct ActionRequest {
    pub id: i64,
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    pub subject: String,
    /// RFC 3339, in the offset the reader's machine is in.
    pub date: String,
    pub account: String,
    /// The server folder, absent for a message that never came from one.
    pub folder: Option<String>,
    pub tags: Vec<String>,
    /// `seen`, `answered`, `draft`, `flagged`, and `flagged:<n>` when the
    /// flag carries a color.
    pub flags: Vec<String>,
    /// Every header, by lowercased name. A name that repeats, as `Received`
    /// does, arrives as its values joined by newlines.
    pub headers: std::collections::BTreeMap<String, String>,
    pub body_text: String,
    pub attachments: Vec<Attachment>,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Address {
    pub name: Option<String>,
    pub addr: String,
}

/// An attachment's description. The bytes stay in the store; a program that
/// wants them can ask for the message by id.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub mime_type: String,
    pub size: i64,
}

/// Builds the request from the two records that together describe a
/// message: [`ShownMessage`] carries the addresses and the attachments,
/// [`MessageFacts`] carries the headers and the flags.
pub fn request_for(message: &ShownMessage, facts: &MessageFacts) -> ActionRequest {
    let mut headers: std::collections::BTreeMap<String, String> = std::collections::BTreeMap::new();
    for (name, value) in &facts.headers {
        headers
            .entry(name.to_lowercase())
            .and_modify(|kept| {
                kept.push('\n');
                kept.push_str(value);
            })
            .or_insert_with(|| value.clone());
    }

    let mut flags = Vec::new();
    if facts.seen {
        flags.push("seen".to_string());
    }
    if facts.answered {
        flags.push("answered".to_string());
    }
    if facts.draft {
        flags.push("draft".to_string());
    }
    if facts.flagged {
        flags.push("flagged".to_string());
        if facts.flag_color != 0 {
            flags.push(format!("flagged:{}", facts.flag_color));
        }
    }

    ActionRequest {
        id: message.id,
        from: Address { name: message.from_name.clone(), addr: message.from_addr.clone() },
        to: addresses(&message.to_addrs),
        cc: addresses(&message.cc_addrs),
        subject: message.subject.clone(),
        date: format_date(message.date),
        account: message.account.clone(),
        folder: message.imap_folder.clone(),
        tags: message.tags.clone(),
        flags,
        headers,
        body_text: message.body_text.clone().unwrap_or_default(),
        attachments: message
            .attachments
            .iter()
            .map(|file| Attachment {
                name: file.file_name.clone(),
                mime_type: file.mime_type.clone(),
                size: file.size_bytes,
            })
            .collect(),
    }
}

/// Splits a stored address list into its parts.
///
/// The store keeps these as one comma-separated string. A display name
/// carrying a comma is quoted there, so a quoted run is not split.
fn addresses(list: &str) -> Vec<Address> {
    let mut parts: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for c in list.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                current.push(c);
            }
            ',' if !quoted => {
                parts.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    parts.push(current);
    parts.into_iter().filter_map(|part| one_address(part.trim())).collect()
}

/// `Name <addr>` or a bare address.
fn one_address(text: &str) -> Option<Address> {
    if text.is_empty() {
        return None;
    }
    match (text.rfind('<'), text.rfind('>')) {
        (Some(open), Some(close)) if close > open => {
            let addr = text[open + 1..close].trim().to_string();
            let name = text[..open].trim().trim_matches('"').trim().to_string();
            Some(Address { name: (!name.is_empty()).then_some(name), addr })
        }
        _ => Some(Address { name: None, addr: text.to_string() }),
    }
}

fn format_date(seconds: i64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_opt(seconds, 0).single() {
        Some(when) => when.to_rfc3339(),
        // A date the calendar cannot place still leaves a message worth
        // offering an action on.
        None => String::new(),
    }
}

// ------------------------------------------------------------------ reply

/// What one action program answered.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ActionReply {
    #[serde(default)]
    pub buttons: Vec<ActionButton>,
    #[serde(default)]
    pub body: ActionBody,
    /// A verification code the program read out of the message, handed
    /// to the system so a browser can offer it where one is asked for.
    #[serde(default)]
    pub code: Option<VerificationCode>,
}

/// A one-time code a program found, and the site it belongs to.
///
/// Written as the code itself, or as an object when the program knows
/// which site asked for it:
///
/// ```json
/// { "code": "123456" }
/// { "code": {"value": "123456", "domain": "example.com"} }
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerificationCode {
    pub value: String,
    /// The site the code logs into. A code bound to one is only offered
    /// there, which is what keeps a phished page from being handed the
    /// code meant for the real site.
    pub domain: Option<String>,
}

/// The longest a code may be. Codes run four to eight characters; a
/// program handing over a paragraph has found something else.
const CODE_MAX: usize = 32;

impl VerificationCode {
    /// The code as it will be handed over, or why it cannot be.
    ///
    /// A program that answers with a whole line, an empty string or a
    /// domain that is not one has misread the message, and saying so
    /// under the message beats a notification nobody can act on.
    pub fn checked(self) -> Result<Self, String> {
        let value = self.value.trim().to_string();
        if value.is_empty() {
            return Err("`code` is empty".to_string());
        }
        if value.chars().count() > CODE_MAX {
            return Err(format!("`code` is longer than {CODE_MAX} characters"));
        }
        if value.chars().any(|c| c.is_control() || c == char::REPLACEMENT_CHARACTER) {
            return Err(format!("`code` holds more than a code: {value:?}"));
        }
        let domain = match self.domain {
            None => None,
            Some(domain) => {
                let domain = domain.trim().trim_start_matches('@').to_lowercase();
                if domain.is_empty() {
                    None
                } else if !is_domain(&domain) {
                    return Err(format!("`domain` is not a host name: {domain:?}"));
                } else {
                    Some(domain)
                }
            }
        };
        Ok(VerificationCode { value, domain })
    }
}

/// A host name, loosely: labels of letters, digits and hyphens, at least
/// two of them. Loose on purpose — this only keeps a sentence out of the
/// field the system reads as a site.
fn is_domain(text: &str) -> bool {
    let labels: Vec<&str> = text.split('.').collect();
    labels.len() >= 2
        && labels.iter().all(|label| {
            !label.is_empty()
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        })
}

// A code is written as the code itself, or as an object carrying the
// site as well. Read by hand for the same reason the block is: an
// untagged enum would read a mistyped shape as the other arm rather
// than complain about it.
impl<'de> Deserialize<'de> for VerificationCode {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(value) => Ok(VerificationCode { value, domain: None }),
            serde_json::Value::Object(fields) => {
                let value = match fields.get("value") {
                    Some(serde_json::Value::String(value)) => value.clone(),
                    Some(other) => {
                        return Err(serde::de::Error::custom(
                            format!("`code.value` is a string, not {}", kind_of(other)),
                        ));
                    }
                    None => {
                        return Err(serde::de::Error::custom(
                            "`code` written as an object needs `value`".to_string(),
                        ));
                    }
                };
                let domain = match fields.get("domain") {
                    None | Some(serde_json::Value::Null) => None,
                    Some(serde_json::Value::String(domain)) => Some(domain.clone()),
                    Some(other) => {
                        return Err(serde::de::Error::custom(
                            format!("`code.domain` is a string, not {}", kind_of(other)),
                        ));
                    }
                };
                Ok(VerificationCode { value, domain })
            }
            other => Err(serde::de::Error::custom(
                format!("`code` is a string or an object, not {}", kind_of(&other)),
            )),
        }
    }
}

/// A button to draw, and what to run when it is pressed.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct ActionButton {
    pub label: String,
    pub command: String,
}

use crate::ansi::{kind_of, span_from_value};
pub use crate::ansi::{Span, Styled};

/// The block a program asked to show.
///
/// One string is the whole block. A list is the block in styled pieces.
/// Either way the text is a stream and its newlines make the lines, so
/// there is no nesting: a span may hold a newline, and two spans may sit
/// on one line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ActionBody {
    Text(String),
    Spans(Vec<Span>),
}

// Read by hand, not by `#[serde(untagged)]`. Serde builds a struct
// from a sequence of its fields as readily as from an object, so an
// untagged `Span` would quietly read `["x"]` as a run of text `x`, and
// `["x", true]` as a bold one. The block has one level, and a nested list
// is a mistake worth naming.
impl<'de> Deserialize<'de> for ActionBody {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        match serde_json::Value::deserialize(deserializer)? {
            serde_json::Value::String(text) => Ok(ActionBody::Text(text)),
            serde_json::Value::Array(items) => items
                .into_iter()
                .map(span_from_value)
                .collect::<Result<Vec<Span>, String>>()
                .map(ActionBody::Spans)
                .map_err(serde::de::Error::custom),
            other => Err(serde::de::Error::custom(format!(
                "`body` is a string or a list of runs, not {}",
                kind_of(&other)
            ))),
        }
    }
}

impl Default for ActionBody {
    fn default() -> Self {
        ActionBody::Spans(Vec::new())
    }
}

impl ActionBody {
    /// True when the program offered no block at all.
    pub fn is_empty(&self) -> bool {
        match self {
            ActionBody::Text(text) => text.is_empty(),
            ActionBody::Spans(spans) => spans.is_empty(),
        }
    }

    /// The block as the runs it is drawn as, with the escapes in any plain
    /// string read as style.
    pub fn into_spans(self) -> Vec<Span> {
        let spans = match self {
            ActionBody::Text(text) => return crate::ansi::spans(&text),
            ActionBody::Spans(spans) => spans,
        };
        spans.into_iter().flat_map(Span::read_escapes).collect()
    }
}

// --------------------------------------------------------------- outcome

/// Everything the programs named by one message's rules produced.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MessageActions {
    pub buttons: Vec<ActionButton>,
    pub body: Vec<Span>,
    /// What went wrong, per program. A rule that names a program which is
    /// missing, unrunnable or answers nonsense says so in the pane instead
    /// of leaving the reader with a message that quietly grew no buttons.
    pub notes: Vec<String>,
    /// The codes the programs read out of the message, in the order the
    /// rules named them. These are not drawn: they are handed to the
    /// system for a browser to offer.
    pub codes: Vec<VerificationCode>,
}

impl MessageActions {
    pub fn is_empty(&self) -> bool {
        self.buttons.is_empty() && self.body.is_empty() && self.notes.is_empty()
    }
}

/// What the programs `names` name look like on disk right now: the write
/// time of the file each one resolves to, in the order the names came in.
///
/// A name that resolves to nothing, or to a file whose time cannot be
/// read, stamps as `None`. Two runs of this compare equal exactly when
/// none of the programs has been written since, which is what lets a
/// remembered answer be dropped when the program that produced it is
/// edited — the reader who fixes a script sees the fix without restarting
/// the session or touching the rules.
pub fn stamps(names: &[String], actions_dir: &Path) -> Vec<Option<SystemTime>> {
    names
        .iter()
        .map(|name| {
            let program = command::resolve_program(actions_dir, name)?;
            std::fs::metadata(program).and_then(|data| data.modified()).ok()
        })
        .collect()
}

/// Runs one action program and reads its answer.
///
/// `name` is what the rule wrote: an absolute path, or a file in
/// `actions_dir`.
pub fn ask(
    name: &str,
    actions_dir: &Path,
    request: &[u8],
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<ActionReply, String> {
    let Some(program) = command::resolve_program(actions_dir, name) else {
        return Err(format!("action `{name}`: no such program in {}", actions_dir.display()));
    };
    if !command::is_executable(&program) {
        return Err(format!("action `{name}`: {} is not executable", program.display()));
    }
    let ran = command::run_with_input(
        std::process::Command::new(&program),
        request,
        TIMEOUT,
        cancel,
    )
    .map_err(|error| format!("action `{name}`: {error}"))?;

    match ran.ended {
        End::Cancelled => Err(format!("action `{name}` was cancelled")),
        End::TimedOut => {
            Err(format!("action `{name}` did not answer within {}s", TIMEOUT.as_secs()))
        }
        End::Exited if !ran.success() => Err(match ran.first_error_line() {
            Some(reason) => format!("action `{name}` failed: {reason}"),
            None => format!(
                "action `{name}` failed: exited with {}",
                ran.status.map_or_else(|| "no status".to_string(), |status| status.to_string())
            ),
        }),
        End::Exited => parse_reply(&ran.stdout).map_err(|error| format!("action `{name}`: {error}")),
    }
}

/// Reads a program's answer, treating an empty one as an offer of nothing.
pub fn parse_reply(stdout: &[u8]) -> Result<ActionReply, String> {
    let text = std::str::from_utf8(stdout).map_err(|_| "answer is not UTF-8".to_string())?;
    if text.trim().is_empty() {
        return Ok(ActionReply::default());
    }
    serde_json::from_str(text).map_err(|error| format!("answer is not the expected JSON: {error}"))
}

/// Asks every program `names` lists and gathers one answer for the message.
///
/// A program that fails does not stop the others: its complaint becomes a
/// note and the remaining programs still contribute their buttons. Buttons
/// and lines arrive in the order the rules named the programs.
pub fn run_actions(
    names: &[String],
    actions_dir: &Path,
    request: &ActionRequest,
    cancel: &(dyn Fn() -> bool + Sync),
) -> MessageActions {
    let mut out = MessageActions::default();
    let body = match serde_json::to_vec(request) {
        Ok(body) => body,
        Err(error) => {
            out.notes.push(format!("the message could not be described: {error}"));
            return out;
        }
    };
    for name in names {
        if cancel() {
            break;
        }
        match ask(name, actions_dir, &body, cancel) {
            Ok(reply) => {
                out.buttons.extend(reply.buttons);
                out.body.extend(reply.body.into_spans());
                match reply.code.map(VerificationCode::checked) {
                    Some(Ok(code)) => out.codes.push(code),
                    Some(Err(complaint)) => out
                        .notes
                        .push(format!("action `{name}`: {complaint}")),
                    None => {}
                }
            }
            Err(note) => out.notes.push(note),
        }
    }
    out
}

/// What a pressed button left behind: the runs the block shows, and
/// whether they are worth keeping.
#[derive(Debug, Clone, PartialEq)]
pub struct CommandOutput {
    pub spans: Vec<Span>,
    /// False for a stand-in that says the command printed nothing. It
    /// belongs to the press, not to the message: remembered, it would take
    /// the program's own block's place every time the message is opened
    /// again.
    pub remember: bool,
}

impl CommandOutput {
    fn kept(spans: Vec<Span>) -> Self {
        CommandOutput { spans, remember: true }
    }
}

/// Turns a pressed button's command into the runs the block shows.
///
/// A tool prints its color as escapes, so stdout is read the same way any
/// other string is. Stderr is shown in the failure color whatever it holds.
pub fn ran_to_output(ran: &command::Ran, command: &str) -> CommandOutput {
    match ran.ended {
        End::Cancelled => CommandOutput::kept(vec![Span::failed("cancelled")]),
        End::TimedOut => CommandOutput::kept(vec![Span::failed(format!(
            "`{command}` did not finish within {}s",
            TIMEOUT.as_secs()
        ))]),
        End::Exited if ran.success() => {
            let text = String::from_utf8_lossy(&ran.stdout);
            let trimmed = text.trim_end_matches(['\n', '\r']);
            if trimmed.trim().is_empty() {
                // A press that printed nothing still did something, and a
                // block that stayed blank would read as a button that did
                // not work.
                return CommandOutput {
                    spans: vec![Span::Plain("(no output)".to_string())],
                    remember: false,
                };
            }
            CommandOutput::kept(crate::ansi::spans(trimmed))
        }
        End::Exited => {
            let lines = ran.error_lines();
            if lines.is_empty() {
                return CommandOutput::kept(vec![Span::failed(format!(
                    "`{command}` exited with {}",
                    ran.status.map_or_else(|| "no status".to_string(), |status| status.to_string())
                ))]);
            }
            CommandOutput::kept(vec![Span::failed(lines.join("\n"))])
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-stamps-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| (*name).to_string()).collect()
    }

    #[test]
    fn a_program_that_has_not_been_written_stamps_the_same_twice() {
        let dir = scratch("unchanged");
        std::fs::write(dir.join("act"), "#!/bin/sh\n").expect("write");

        let first = stamps(&names(&["act"]), &dir);
        assert_eq!(first.len(), 1);
        assert!(first[0].is_some(), "a program on disk has a time");
        assert_eq!(stamps(&names(&["act"]), &dir), first);
    }

    #[test]
    fn writing_a_program_changes_its_stamp() {
        let dir = scratch("written");
        let program = dir.join("act");
        std::fs::write(&program, "#!/bin/sh\n").expect("write");
        let before = stamps(&names(&["act"]), &dir);

        // Two writes inside one filesystem tick carry one time, so the
        // second is placed far enough ahead to be a different one.
        let later = std::time::SystemTime::now() + Duration::from_secs(5);
        std::fs::write(&program, "#!/usr/bin/env ruby\n").expect("rewrite");
        std::fs::File::open(&program)
            .expect("open")
            .set_times(std::fs::FileTimes::new().set_modified(later))
            .expect("set time");

        assert_ne!(stamps(&names(&["act"]), &dir), before);
    }

    #[test]
    fn a_program_that_is_not_there_stamps_as_nothing_until_it_appears() {
        let dir = scratch("appearing");
        let missing = stamps(&names(&["act"]), &dir);
        assert_eq!(missing, vec![None]);

        std::fs::write(dir.join("act"), "#!/bin/sh\n").expect("write");
        assert_ne!(stamps(&names(&["act"]), &dir), missing);
    }

    #[test]
    fn a_stamp_is_kept_per_name_in_the_order_asked() {
        let dir = scratch("order");
        std::fs::write(dir.join("first"), "#!/bin/sh\n").expect("write");

        let read = stamps(&names(&["missing", "first"]), &dir);
        assert_eq!(read.len(), 2);
        assert_eq!(read[0], None);
        assert!(read[1].is_some());
    }

    fn body(json: &[u8]) -> Vec<Span> {
        parse_reply(json).expect("a reply").body.into_spans()
    }

    fn text_of(spans: &[Span]) -> String {
        spans.iter().map(Span::text).collect()
    }

    #[test]
    fn a_reply_may_offer_nothing() {
        assert_eq!(parse_reply(b"{}").unwrap(), ActionReply::default());
        assert_eq!(parse_reply(b"").unwrap(), ActionReply::default());
        assert_eq!(parse_reply(b"  \n ").unwrap(), ActionReply::default());
    }

    #[test]
    fn the_block_may_be_one_string_and_its_newlines_are_the_lines() {
        let spans = body(br#"{"body":"first\nsecond"}"#);
        // One run: the lines are in the text, not in the structure.
        assert_eq!(spans.len(), 1);
        assert_eq!(text_of(&spans), "first\nsecond");
        assert!(body(br#"{"body":""}"#).is_empty());
    }

    #[test]
    fn the_block_may_be_a_flat_list_of_runs() {
        let spans = body(
            br#"{"body":[{"text":"hello","color":"red"},
                        " ",
                        {"text":"world","color":"blue","bold":true}]}"#,
        );
        assert_eq!(spans.len(), 3);
        assert_eq!(text_of(&spans), "hello world");
        assert_eq!(spans[0].color(), Some(crate::color::DEFAULT_PALETTE.red));
        assert_eq!(spans[1].color(), None, "a bare string asks for nothing");
        assert!(spans[2].bold());
        assert_ne!(spans[0].color(), spans[2].color());
    }

    #[test]
    fn a_run_may_carry_the_newline_that_ends_its_line() {
        // Runs and lines are independent: one run can cover two lines.
        let spans = body(br#"{"body":[{"text":"first\nsecond","color":"red"}]}"#);
        assert_eq!(spans.len(), 1);
        assert_eq!(text_of(&spans), "first\nsecond");
        assert!(spans[0].color().is_some(), "the color covers both lines");
    }

    #[test]
    fn a_run_asks_for_nothing_it_did_not_name() {
        let spans = body(br#"{"body":[{"text":"x"}]}"#);
        assert!(!spans[0].bold());
        assert_eq!(spans[0].color(), None);
        assert_eq!(spans[0].background(), None);
        assert!(spans[0].is_plain(), "nothing named means nothing to draw");
    }

    #[test]
    fn a_run_carries_bold_color_and_background() {
        let spans =
            body(br##"{"body":[{"text":"x","bold":true,"color":"red","background":"#001122"}]}"##);
        assert!(spans[0].bold());
        assert_eq!(spans[0].color(), Some(crate::color::DEFAULT_PALETTE.red));
        assert_eq!(spans[0].background(), Some((0x00, 0x11, 0x22)));
    }

    #[test]
    fn a_color_this_theme_does_not_know_leaves_the_run_plain() {
        let spans = body(br#"{"body":[{"text":"x","color":"chartreuse"}]}"#);
        assert_eq!(spans[0].color(), None);
        let hex = body(br##"{"body":[{"text":"x","color":"#6cc644"}]}"##);
        assert_eq!(hex[0].color(), Some((0x6c, 0xc6, 0x44)));
    }

    #[test]
    fn escapes_in_a_plain_string_are_read_as_style() {
        // A script may color by printing instead of building objects.
        let spans = body(br#"{"body":"\u001b[31mFAIL\u001b[0m ok"}"#);
        assert_eq!(text_of(&spans), "FAIL ok", "the escapes are not drawn");
        assert_eq!(spans[0].color(), Some(crate::color::DEFAULT_PALETTE.red));
        assert_eq!(spans[1].color(), None);
    }

    #[test]
    fn escapes_inside_a_run_keep_what_the_run_already_asked_for() {
        let spans = body(br#"{"body":[{"text":"a\u001b[31mb","bold":true}]}"#);
        assert_eq!(text_of(&spans), "ab");
        assert!(spans.iter().all(Span::bold), "the run's own bold survives");
        assert_eq!(spans[0].color(), None);
        assert_eq!(spans[1].color(), Some(crate::color::DEFAULT_PALETTE.red));
    }

    #[test]
    fn an_attribute_this_release_does_not_know_is_ignored() {
        let spans = body(br#"{"body":[{"text":"x","color":"red","underline":true}]}"#);
        assert_eq!(spans[0].color(), Some(crate::color::DEFAULT_PALETTE.red));
    }

    #[test]
    fn either_half_of_a_reply_stands_alone() {
        let buttons = parse_reply(br#"{"buttons":[{"label":"Retry","command":"gh run rerun"}]}"#)
            .expect("buttons alone");
        assert_eq!(buttons.buttons.len(), 1);
        assert_eq!(buttons.buttons[0].label, "Retry");
        assert!(buttons.body.is_empty());

        let only = parse_reply(br#"{"body":"a block"}"#).expect("body alone");
        assert!(only.buttons.is_empty());
        assert_eq!(text_of(&only.body.into_spans()), "a block");
    }

    #[test]
    fn a_field_this_version_does_not_know_is_ignored() {
        // A program written for a later release must keep working here.
        let reply = parse_reply(
            br#"{"buttons":[{"label":"Retry","command":"x","icon":"arrow"}],
                 "body":[{"text":"t"}],
                 "title":"CI"}"#,
        )
        .expect("unknown fields ignored");
        assert_eq!(reply.buttons[0].label, "Retry");
        assert_eq!(text_of(&reply.body.into_spans()), "t");
    }

    #[test]
    fn an_answer_that_is_not_the_expected_shape_is_refused() {
        assert!(parse_reply(b"not json").is_err());
        assert!(parse_reply(br#"{"buttons":3}"#).is_err());
        // A button without a command has nothing to run.
        assert!(parse_reply(br#"{"buttons":[{"label":"Retry"}]}"#).is_err());
        // A nested list is not a run: the block has one level.
        assert!(parse_reply(br#"{"body":[["x"]]}"#).is_err());
        assert!(parse_reply(&[0xff, 0xfe]).is_err());
    }

    #[test]
    fn an_address_list_splits_on_commas_outside_quotes() {
        let parsed = addresses("Ada <ada@x.se>, bob@y.se");
        assert_eq!(parsed.len(), 2);
        assert_eq!(parsed[0].name.as_deref(), Some("Ada"));
        assert_eq!(parsed[0].addr, "ada@x.se");
        assert_eq!(parsed[1].name, None);
        assert_eq!(parsed[1].addr, "bob@y.se");

        let quoted = addresses("\"Kaminski, Alexander\" <a@x.se>, b@y.se");
        assert_eq!(quoted.len(), 2, "a comma inside quotes does not split");
        assert_eq!(quoted[0].name.as_deref(), Some("Kaminski, Alexander"));
        assert_eq!(quoted[1].addr, "b@y.se");

        assert!(addresses("").is_empty());
    }

    /// The status is what decides success, so a `Ran` built for a test
    /// needs one to reach the stdout arm.
    fn exited(stdout: &[u8], stderr: &[u8], code: i32) -> command::Ran {
        use std::os::unix::process::ExitStatusExt;
        command::Ran {
            status: Some(std::process::ExitStatus::from_raw(code << 8)),
            stdout: stdout.to_vec(),
            stderr: stderr.to_vec(),
            ended: End::Exited,
        }
    }

    #[test]
    fn a_commands_own_colors_reach_the_block() {
        let ran = exited(b"\x1b[32mpassed\x1b[0m 12 tests", b"", 0);
        let spans = ran_to_output(&ran, "cargo test").spans;
        assert_eq!(text_of(&spans), "passed 12 tests", "no escapes are drawn");
        assert_eq!(spans[0].color(), Some(crate::color::DEFAULT_PALETTE.green));
        assert_eq!(spans[1].color(), None);
    }

    #[test]
    fn a_pressed_command_that_printed_nothing_says_so_without_being_remembered() {
        let ran = exited(b"", b"", 0);
        let output = ran_to_output(&ran, "x");
        assert_eq!(text_of(&output.spans), "(no output)");
        assert!(!output.remember, "the stand-in belongs to the press, not the message");
    }

    #[test]
    fn a_failing_command_shows_its_complaint_in_the_failure_color() {
        let ran = exited(b"", b"gh: no such run\n", 1);
        let output = ran_to_output(&ran, "gh run rerun");
        assert_eq!(text_of(&output.spans), "gh: no such run");
        assert!(output.spans[0].color().is_some());
        assert!(output.remember, "a complaint is kept with the message");
    }
}
