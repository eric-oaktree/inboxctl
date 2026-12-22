//! An IMAP session that keeps the flag changes a server pushes.
//!
//! A server may send an untagged `FETCH` at any time for the selected
//! mailbox: another client marked a message, or a `NOTIFY` subscription
//! reported a `FlagChange`. The `imap` crate routes only `EXISTS`, `RECENT`,
//! `EXPUNGE` and `STATUS` that way. A `FETCH` landing inside `SELECT`,
//! `UID SEARCH`, `NOOP` or `CAPABILITY` fails that command with "Encountered
//! unexpected parse response". The commands below read the response
//! themselves: a pushed `FETCH` with a UID and flags is queued as a flag
//! update for the selected mailbox, and the command carries on.

use std::collections::HashSet;
use std::error::Error;
use std::net::TcpStream;
use std::ops::{Deref, DerefMut};

use imap::error::{ParseError, Result as ImapResult};
use imap::types::{Flag, Mailbox};
use imap_proto::{AttributeValue, Capability, MailboxDatum, Response, ResponseCode};

use crate::content::email::MessageFlags;

type Inner = imap::Session<native_tls::TlsStream<TcpStream>>;

/// A flag state the server pushed for one message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PushedFlags {
    pub folder: String,
    pub uidvalidity: u32,
    pub uid: u32,
    pub flags: MessageFlags,
}

/// The mailbox pushed `FETCH` responses belong to.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Selected {
    folder: String,
    uidvalidity: u32,
}

pub struct ImapSession {
    inner: Inner,
    selected: Option<Selected>,
    pushed: Vec<PushedFlags>,
}

impl Deref for ImapSession {
    type Target = Inner;

    fn deref(&self) -> &Inner {
        &self.inner
    }
}

impl DerefMut for ImapSession {
    fn deref_mut(&mut self) -> &mut Inner {
        &mut self.inner
    }
}

/// The capabilities a server announced, compared without regard to case.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Capabilities(HashSet<String>);

impl Capabilities {
    pub fn has_str(&self, name: impl AsRef<str>) -> bool {
        self.0.contains(&name.as_ref().to_ascii_uppercase())
    }
}

impl ImapSession {
    pub fn new(inner: Inner) -> Self {
        ImapSession { inner, selected: None, pushed: Vec::new() }
    }

    /// Selects a mailbox. Pushed changes read from here on belong to it.
    pub fn select(&mut self, folder: &str) -> Result<Mailbox, Box<dyn Error>> {
        self.select_with(folder, "")
    }

    /// Selects a mailbox with CONDSTORE enabled.
    pub fn select_condstore(&mut self, folder: &str) -> Result<Mailbox, Box<dyn Error>> {
        self.select_with(folder, " (CONDSTORE)")
    }

    fn select_with(&mut self, folder: &str, modifier: &str) -> Result<Mailbox, Box<dyn Error>> {
        let command = format!("SELECT {}{modifier}", crate::protocol::imap_client::quote_mailbox(folder)?);
        // The server closes the old mailbox as soon as SELECT starts, even
        // when the new one is refused.
        self.selected = None;
        let lines = self.inner.run_command_and_read_response(command)?;
        let mailbox = parse_mailbox(&lines)?;
        self.selected = mailbox
            .uid_validity
            .map(|uidvalidity| Selected { folder: folder.to_string(), uidvalidity });
        Ok(mailbox)
    }

    pub fn capabilities(&mut self) -> ImapResult<Capabilities> {
        let lines = self.inner.run_command_and_read_response("CAPABILITY")?;
        let mut names = HashSet::new();
        route(&lines, self.selected.as_ref(), &mut self.pushed, |response| match response {
            Response::Capabilities(list) => {
                names.extend(list.iter().map(capability_name));
                None
            }
            other => Some(other),
        })?;
        Ok(Capabilities(names))
    }

    pub fn noop(&mut self) -> ImapResult<()> {
        let lines = self.inner.run_command_and_read_response("NOOP")?;
        route(&lines, self.selected.as_ref(), &mut self.pushed, Some)
    }

    pub fn uid_search(&mut self, query: impl AsRef<str>) -> ImapResult<HashSet<u32>> {
        let lines = self
            .inner
            .run_command_and_read_response(format!("UID SEARCH {}", query.as_ref()))?;
        let mut ids = HashSet::new();
        route(&lines, self.selected.as_ref(), &mut self.pushed, |response| match response {
            Response::IDs(found) => {
                ids.extend(found);
                None
            }
            other => Some(other),
        })?;
        Ok(ids)
    }

    pub fn run_command_and_check_ok(&mut self, command: impl AsRef<str>) -> ImapResult<()> {
        self.run_command_and_read_response(command).map(|_| ())
    }

    /// Runs a raw command and hands back its response unchanged, keeping
    /// any pushed flag changes it carried.
    pub fn run_command_and_read_response(&mut self, command: impl AsRef<str>) -> ImapResult<Vec<u8>> {
        let lines = self.inner.run_command_and_read_response(command)?;
        collect_pushes(&lines, self.selected.as_ref(), &mut self.pushed);
        Ok(lines)
    }

    /// The flag changes pushed since the last call, oldest first.
    pub fn take_pushed_flags(&mut self) -> Vec<PushedFlags> {
        std::mem::take(&mut self.pushed)
    }
}

fn capability_name(capability: &Capability<'_>) -> String {
    match capability {
        Capability::Imap4rev1 => "IMAP4REV1".to_string(),
        Capability::Auth(mechanism) => format!("AUTH={}", mechanism.to_ascii_uppercase()),
        Capability::Atom(atom) => atom.to_ascii_uppercase(),
    }
}

/// The flag state a `FETCH` reports, when it names the message by UID.
/// A `FETCH` without a UID names it by sequence number, which this client
/// does not track.
fn pushed_flags(attributes: &[AttributeValue<'_>]) -> Option<(u32, MessageFlags)> {
    let uid = attributes.iter().find_map(|attribute| match attribute {
        AttributeValue::Uid(uid) => Some(*uid),
        _ => None,
    })?;
    let flags = attributes.iter().find_map(|attribute| match attribute {
        AttributeValue::Flags(flags) => Some(flags),
        _ => None,
    })?;
    let flags: Vec<Flag<'static>> = flags.iter().map(|flag| Flag::from(flag.to_string())).collect();
    Some((uid, crate::protocol::imap_client::convert_flags(&flags)))
}

fn queue(
    attributes: &[AttributeValue<'_>],
    selected: Option<&Selected>,
    pushed: &mut Vec<PushedFlags>,
) {
    let (Some(selected), Some((uid, flags))) = (selected, pushed_flags(attributes)) else {
        return;
    };
    pushed.push(PushedFlags {
        folder: selected.folder.clone(),
        uidvalidity: selected.uidvalidity,
        uid,
        flags,
    });
}

/// Reads a command's untagged responses. `solicited` takes the ones the
/// command asked for and returns the rest. Of those, a `FETCH` is queued
/// and mailbox updates are skipped. Anything else fails the command.
fn route<'a>(
    mut lines: &'a [u8],
    selected: Option<&Selected>,
    pushed: &mut Vec<PushedFlags>,
    mut solicited: impl FnMut(Response<'a>) -> Option<Response<'a>>,
) -> ImapResult<()> {
    while !lines.is_empty() {
        let Ok((rest, response)) = imap_proto::parse_response(lines) else {
            return Err(imap::Error::Parse(ParseError::Invalid(lines.to_vec())));
        };
        lines = rest;
        match solicited(response) {
            None => {}
            Some(Response::Fetch(_, attributes)) => queue(&attributes, selected, pushed),
            Some(
                Response::Expunge(_)
                | Response::Data { .. }
                | Response::MailboxData(
                    MailboxDatum::Exists(_)
                    | MailboxDatum::Recent(_)
                    | MailboxDatum::Flags(_)
                    | MailboxDatum::Status { .. },
                ),
            ) => {}
            Some(other) => return Err(other.into()),
        }
    }
    Ok(())
}

/// Queues the pushed `FETCH` responses of a raw command. The caller reads
/// the response text itself, so a line this parser cannot read stops the
/// search rather than failing the command.
fn collect_pushes(mut lines: &[u8], selected: Option<&Selected>, pushed: &mut Vec<PushedFlags>) {
    while let Ok((rest, response)) = imap_proto::parse_response(lines) {
        if let Response::Fetch(_, attributes) = response {
            queue(&attributes, selected, pushed);
        }
        if rest.is_empty() {
            break;
        }
        lines = rest;
    }
}

/// Reads a `SELECT` response. A `FETCH` inside one is dropped: it may
/// describe the mailbox being left or the one being entered. CONDSTORE
/// sync reads such a change again on the next pass.
fn parse_mailbox(lines: &[u8]) -> ImapResult<Mailbox> {
    let mut mailbox = Mailbox::default();
    route(lines, None, &mut Vec::new(), |response| match response {
        Response::Data { code, .. } => {
            match code {
                Some(ResponseCode::UidValidity(value)) => mailbox.uid_validity = Some(value),
                Some(ResponseCode::UidNext(value)) => mailbox.uid_next = Some(value),
                Some(ResponseCode::Unseen(value)) => mailbox.unseen = Some(value),
                Some(ResponseCode::PermanentFlags(flags)) => mailbox
                    .permanent_flags
                    .extend(flags.into_iter().map(|flag| Flag::from(flag.to_string()))),
                _ => {}
            }
            None
        }
        Response::MailboxData(MailboxDatum::Exists(count)) => {
            mailbox.exists = count;
            None
        }
        Response::MailboxData(MailboxDatum::Recent(count)) => {
            mailbox.recent = count;
            None
        }
        Response::MailboxData(MailboxDatum::Flags(flags)) => {
            mailbox.flags.extend(flags.into_iter().map(|flag| Flag::from(flag.to_string())));
            None
        }
        other => Some(other),
    })?;
    Ok(mailbox)
}

#[cfg(test)]
mod tests {
    use super::{collect_pushes, parse_mailbox, route, PushedFlags, Selected};
    use imap::types::Flag;
    use imap_proto::Response;

    fn inbox() -> Selected {
        Selected { folder: "INBOX".to_string(), uidvalidity: 7 }
    }

    const FASTMAIL_PUSH: &[u8] =
        b"* 2064 FETCH (FLAGS (\\Deleted $X-ME-Annot-2 $CanUnsubscribe $IsMailingList) UID 68610 MODSEQ (920599))\r\n";

    #[test]
    fn a_pushed_fetch_inside_a_search_is_queued_for_the_selected_mailbox() {
        let lines = [b"* SEARCH 4 9\r\n".as_slice(), FASTMAIL_PUSH].concat();
        let mut pushed = Vec::new();
        let mut ids = Vec::new();
        route(&lines, Some(&inbox()), &mut pushed, |response| match response {
            Response::IDs(found) => {
                ids.extend(found);
                None
            }
            other => Some(other),
        })
        .expect("the push does not fail the search");

        assert_eq!(ids, vec![4, 9]);
        assert_eq!(pushed.len(), 1);
        let PushedFlags { folder, uidvalidity, uid, flags } = &pushed[0];
        assert_eq!((folder.as_str(), *uidvalidity, *uid), ("INBOX", 7, 68610));
        assert!(flags.deleted);
        assert!(!flags.seen);
    }

    #[test]
    fn a_fetch_without_a_uid_or_a_selected_mailbox_is_dropped() {
        let mut pushed = Vec::new();
        route(b"* 3 FETCH (FLAGS (\\Seen))\r\n", Some(&inbox()), &mut pushed, Some).unwrap();
        route(FASTMAIL_PUSH, None, &mut pushed, Some).unwrap();
        assert!(pushed.is_empty());
    }

    #[test]
    fn a_response_nothing_routes_still_fails_the_command() {
        let lines = b"* LIST () \"/\" INBOX\r\n";
        let error = route(lines, Some(&inbox()), &mut Vec::new(), Some).unwrap_err();
        assert!(crate::protocol::imap_client::is_unroutable_response(&error));
    }

    #[test]
    fn a_select_response_reads_through_a_pushed_fetch() {
        let lines = [
            b"* FLAGS (\\Seen \\Deleted)\r\n".as_slice(),
            FASTMAIL_PUSH,
            b"* 12 EXISTS\r\n",
            b"* OK [UIDVALIDITY 1234] Ok\r\n",
            b"* OK [PERMANENTFLAGS (\\Seen \\*)] Ok\r\n",
        ]
        .concat();
        let mailbox = parse_mailbox(&lines).expect("the push does not fail the select");
        assert_eq!(mailbox.exists, 12);
        assert_eq!(mailbox.uid_validity, Some(1234));
        assert!(mailbox.permanent_flags.contains(&Flag::MayCreate));
    }

    #[test]
    fn a_raw_command_keeps_its_pushes_and_skips_what_it_cannot_parse() {
        let lines = [
            b"* STATUS INBOX (HIGHESTMODSEQ 5)\r\n".as_slice(),
            FASTMAIL_PUSH,
        ]
        .concat();
        let mut pushed = Vec::new();
        collect_pushes(&lines, Some(&inbox()), &mut pushed);
        assert_eq!(pushed.len(), 1);

        let mut pushed = Vec::new();
        collect_pushes(b"garbage\r\n", Some(&inbox()), &mut pushed);
        assert!(pushed.is_empty());
    }
}
