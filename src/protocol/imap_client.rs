//! Minimal IMAP access: connect, list, and fetch raw headers for ingestion.

use std::error::Error;
use std::net::TcpStream;

use crate::content::email::{
    Account, ConnectionSecurity, Credential, MessageFlags, Protocol, ServerConfig, SpecialUse,
};
use crate::protocol::net::{self, IO_TIMEOUT};
use crate::protocol::oauth::{self, Mechanism};
use crate::protocol::progress::SyncStage;

pub use crate::protocol::imap_session::{ImapSession, PushedFlags};
// The window and backfill policy lives with the rest of the IMAP sync; the
// names stay reachable here for the callers that learned them here.
pub use crate::sync::imap::{
    fetch_new_on_session, fetch_new_on_session_with_progress,
    fetch_new_on_session_with_progress_condstore, SyncFetch, SyncScope, SyncState,
};

/// The synchronization socket, kept beside the session so its timeouts can
/// be put back. `imap`'s IDLE handle sets a read timeout for the wait and
/// then clears it outright on the way out, which leaves every read after the
/// first IDLE unbounded again. Duplicating the descriptor shares the
/// underlying socket's options, so restoring them here restores them for the
/// session that is reading through the TLS stream.
pub struct SocketControl {
    socket: TcpStream,
}

impl SocketControl {
    /// Re-applies the read and write timeouts an IDLE wait cleared.
    pub fn restore_timeouts(&self) -> Result<(), Box<dyn Error>> {
        self.socket.set_read_timeout(Some(IO_TIMEOUT))?;
        self.socket.set_write_timeout(Some(IO_TIMEOUT))?;
        Ok(())
    }
}

/// Raw fetch result for one message, ready for `store::NewMessage` parsing.
#[derive(Debug)]
pub struct FetchedMessage {
    pub uid: u32,
    pub flags: MessageFlags,
    pub size_bytes: u64,
    /// Full raw RFC 5322 message (headers + body).
    pub raw: Vec<u8>,
}

/// Takes one fetched batch, headed by the highest UID it covers.
pub type OnBatch<'a> = dyn FnMut(u32, &[FetchedMessage]) -> Result<(), Box<dyn Error>> + 'a;

/// Opens and authenticates an IMAP session without selecting a mailbox.
/// Callers that repeatedly synchronize can retain this session and use IDLE
/// between fetches instead of reconnecting for every poll.
pub fn connect(account: &Account) -> Result<ImapSession, Box<dyn Error>> {
    Ok(connect_with_control(account)?.0)
}

/// Connects and also hands back the socket, for the one caller that idles:
/// the IDLE wait clears the read timeout, and only the socket can put it
/// back. Every other caller runs commands back to back and wants `connect`.
pub fn connect_with_control(
    account: &Account,
) -> Result<(ImapSession, SocketControl), Box<dyn Error>> {
    connect_with_control_reporting(account, |_| {})
}

/// [`connect_with_control`], reporting how far the connection has got. The
/// two steps take separate waits — a slow server and a refused credential
/// look the same from the window otherwise — so a caller that draws the
/// state is told when the socket work ends and the credential is spent.
pub fn connect_with_control_reporting(
    account: &Account,
    mut on_stage: impl FnMut(SyncStage),
) -> Result<(ImapSession, SocketControl), Box<dyn Error>> {
    let server = &account.incoming;
    if server.protocol != Protocol::Imap {
        return Err(format!("unsupported incoming protocol: {:?}", server.protocol).into());
    }
    let start_tls = match server.security {
        ConnectionSecurity::Tls => false,
        ConnectionSecurity::StartTls => true,
        ConnectionSecurity::None => return Err(crate::labels::accounts::IMAP_SECURITY.into()),
    };

    // Settled before the socket is opened: an account whose credentials
    // cannot be produced should say so without holding a connection open
    // while a keychain is unlocked.
    let credential =
        server.credential()?.ok_or("auth method does not yield a password")?;

    crate::debug_log!("{}", crate::labels::diagnostics::connecting(&server.host, server.port));
    on_stage(SyncStage::Connecting);
    let socket = net::open_socket(&server.host, server.port)?;
    let control = SocketControl { socket: socket.try_clone()? };
    // STARTTLS upgrades the same session. The server sends only one greeting.
    let client = if start_tls {
        let mut client = imap::Client::new(socket);
        client.read_greeting()?;
        client.secure(&server.host, &native_tls::TlsConnector::new()?)?
    } else {
        let mut client = imap::Client::new(net::tls(&server.host, socket)?);
        client.read_greeting()?;
        client
    };
    on_stage(SyncStage::Authenticating);
    let session = match credential {
        Credential::Password(password) => client
            .login(&server.username, &password)
            .map(ImapSession::new)
            .map_err(|(err, _client)| err)?,
        Credential::Token(token) => authenticate_with_token(client, server, &token)?,
    };
    crate::debug_log!("{}", crate::labels::diagnostics::logged_as(&server.username));
    Ok((session, control))
}

/// Spends the access token, trying each mechanism in turn.
///
/// Which one a server takes cannot be read before logging in, since the
/// typed capability list belongs to a session and this is the step before
/// there is one. So the order is the answer: XOAUTH2 first, because Gmail
/// speaks only that and it is the one most providers still offer, then the
/// standard OAUTHBEARER. A refused AUTHENTICATE leaves the connection
/// usable, so the second attempt goes down the same socket.
fn authenticate_with_token(
    client: imap::Client<native_tls::TlsStream<TcpStream>>,
    server: &ServerConfig,
    token: &str,
) -> Result<ImapSession, Box<dyn Error>> {
    let mut client = client;
    let mut refusal = None;
    for mechanism in Mechanism::ALL {
        let response = mechanism.initial(server, token);
        match client.authenticate(mechanism.name(), &SaslInitial::new(response)) {
            Ok(session) => return Ok(ImapSession::new(session)),
            Err((error, returned)) => {
                crate::debug_log!("{}", crate::labels::diagnostics::refused(mechanism.name(), describe_error(&error)));
                refusal = Some((error, mechanism));
                client = returned;
            }
        }
    }
    let (error, mechanism) = refusal.expect("the mechanism list is never empty");
    Err(oauth::token_refused(describe_error(&error), Some(mechanism)))
}

/// A SASL exchange that says everything in its first response.
///
/// Both mechanisms here are one-shot: the client sends the credential and
/// the server either accepts it or answers with a challenge describing the
/// failure, which the client must acknowledge with an empty line before the
/// error reaches it. Anything after the first response is therefore that
/// acknowledgement.
struct SaslInitial {
    response: std::cell::RefCell<Option<String>>,
}

impl SaslInitial {
    fn new(response: String) -> Self {
        SaslInitial { response: std::cell::RefCell::new(Some(response)) }
    }
}

impl imap::Authenticator for SaslInitial {
    type Response = String;

    fn process(&self, _challenge: &[u8]) -> String {
        self.response.borrow_mut().take().unwrap_or_default()
    }
}

/// Names an IMAP failure for the log. The `imap` crate keeps the response
/// that defeated it out of the message — a parse failure displays as
/// "Encountered unexpected parse response" and nothing else — so a line
/// about one says nothing about which response arrived. This puts it back.
pub fn describe_error(error: &(dyn Error + 'static)) -> String {
    use imap::error::ParseError;
    match error.downcast_ref::<imap::Error>() {
        Some(imap::Error::Parse(ParseError::Unexpected(response))) => {
            format!("{error}: {response}")
        }
        Some(imap::Error::Parse(ParseError::Invalid(bytes))) => {
            format!("{error}: {}", String::from_utf8_lossy(bytes).trim_end())
        }
        _ => error.to_string(),
    }
}

/// Whether a failure is the crate declining a response rather than the
/// connection going wrong: a server push (a NOTIFY event, an expunge) can
/// arrive inside another command's response, where the crate has no route
/// for it and fails that command. The response is consumed either way, so
/// the connection is still good and the command can simply be run again.
pub fn is_unroutable_response(error: &(dyn Error + 'static)) -> bool {
    use imap::error::ParseError;
    matches!(
        error.downcast_ref::<imap::Error>(),
        Some(imap::Error::Parse(ParseError::Unexpected(_)))
    )
}

/// Whether a failure is the server refusing the command (a tagged NO or
/// BAD) rather than the connection going wrong. The session is still good;
/// the command will not be taken by asking again.
pub fn is_refusal(error: &(dyn Error + 'static)) -> bool {
    matches!(error.downcast_ref::<imap::Error>(), Some(imap::Error::No(_) | imap::Error::Bad(_)))
}

/// Logs out, counting a bare `* BYE` as the end of the conversation.
///
/// RFC 3501 ends a logout with an untagged BYE and a tagged OK, and some
/// servers (Proton Mail Bridge among them) send the BYE without its text
/// and close the connection. The crate's parser refuses that line, so the
/// logout reports a parse error after the server has already finished
/// with the session; nothing is left to do but close the socket.
pub fn logout(session: &mut ImapSession) -> Result<(), Box<dyn Error>> {
    match session.logout() {
        Ok(()) => Ok(()),
        Err(error) if is_bare_bye(&error) => Ok(()),
        Err(error) => Err(error.into()),
    }
}

fn is_bare_bye(error: &imap::Error) -> bool {
    use imap::error::ParseError;
    match error {
        imap::Error::Parse(ParseError::Invalid(bytes)) => {
            bytes.split(|byte| *byte == b'\n').any(|line| line.trim_ascii() == b"* BYE")
        }
        _ => false,
    }
}

/// Requests server-pushed change notifications for the selected mailbox and
/// every other mailbox in the user's personal namespace. Call only when the
/// server advertises the RFC 5465 `NOTIFY` capability.
pub fn enable_push_notifications(session: &mut ImapSession) -> Result<(), Box<dyn Error>> {
    session.run_command_and_check_ok(
        "NOTIFY SET (selected (MessageNew (UID FLAGS) MessageExpunge FlagChange)) \
         (personal (MessageNew MessageExpunge FlagChange))",
    )?;
    Ok(())
}

/// One queued flag change as it goes to the server.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlagUpdate {
    pub uid: u32,
    pub read: Option<bool>,
    pub flagged: Option<bool>,
    /// The numbered flag to leave the message carrying. Only meaningful
    /// beside `flagged`, and only sent to a mailbox that accepts keywords.
    pub color: Option<u8>,
}

/// Applies queued user flag changes to a mailbox. Returns `false` when the
/// mailbox's UIDVALIDITY changed, in which case the queued UIDs are obsolete.
pub fn set_message_flags(
    session: &mut ImapSession,
    folder: &str,
    uidvalidity: u32,
    updates: &[FlagUpdate],
) -> Result<bool, Box<dyn Error>> {
    if updates.is_empty() {
        return Ok(true);
    }
    let Some(mailbox) = select_if_valid(session, folder, uidvalidity)? else {
        return Ok(false);
    };

    for (read, flagged, command) in [
        (Some(true), None, "+FLAGS.SILENT (\\Seen)"),
        (Some(false), None, "-FLAGS.SILENT (\\Seen)"),
        (None, Some(true), "+FLAGS.SILENT (\\Flagged)"),
        (None, Some(false), "-FLAGS.SILENT (\\Flagged)"),
    ] {
        let sets = uid_sets(
            updates
                .iter()
                .filter(|update| {
                    read.is_some_and(|value| update.read == Some(value))
                        || flagged.is_some_and(|value| update.flagged == Some(value))
                })
                .map(|update| update.uid),
        );
        for set in sets {
            session.uid_store(set, command)?;
        }
    }

    // A mailbox that does not advertise `\*` in PERMANENTFLAGS keeps no
    // keyword it is sent: the STORE succeeds and the keyword is gone by the
    // next fetch. The numbered flag stays local there rather than being
    // written into a hole.
    if !accepts_keywords(&mailbox) {
        return Ok(true);
    }
    for color in distinct_colors(updates) {
        // Every write states the whole target: the keywords this color
        // wants go on, and every keyword the numbered flags claim but this
        // color does not comes off, so no part of a previous color lingers.
        let wanted = crate::content::email::keywords_for_flag_color(color);
        let unwanted: Vec<&str> = crate::content::email::flag_color_keywords()
            .filter(|keyword| !wanted.contains(keyword))
            .collect();
        let sets =
            uid_sets(updates.iter().filter(|update| update.color == Some(color)).map(|update| update.uid));
        for set in sets {
            if !wanted.is_empty() {
                session.uid_store(&set, format!("+FLAGS.SILENT ({})", wanted.join(" ")))?;
            }
            if !unwanted.is_empty() {
                session.uid_store(&set, format!("-FLAGS.SILENT ({})", unwanted.join(" ")))?;
            }
        }
    }
    Ok(true)
}

/// Selects `folder` and hands back the mailbox, or `None` where its
/// UIDVALIDITY is no longer the one the queued UIDs were recorded under.
fn select_if_valid(
    session: &mut ImapSession,
    folder: &str,
    uidvalidity: u32,
) -> Result<Option<imap::types::Mailbox>, Box<dyn Error>> {
    let mailbox = session.select(folder)?;
    Ok((mailbox.uid_validity == Some(uidvalidity)).then_some(mailbox))
}

/// A comma-separated UID set, written into one buffer.
pub(crate) fn uid_set(uids: impl IntoIterator<Item = u32>) -> String {
    use std::fmt::Write;
    let mut set = String::new();
    for uid in uids {
        if !set.is_empty() {
            set.push(',');
        }
        let _ = write!(set, "{uid}");
    }
    set
}

/// The longest UID set one write command carries. RFC 7162 asks clients to
/// keep a command line within 8192 octets, and servers enforce limits near
/// it (Dovecot refuses lines past 20 000 bytes). The margin leaves room for
/// the command name, the flags and a quoted target mailbox.
const MAX_UID_SET_BYTES: usize = 7_000;

/// The UIDs as compact sets for write commands: sorted, duplicates dropped,
/// consecutive UIDs written as one `first:last` range, and split so no set
/// passes `MAX_UID_SET_BYTES`. No UIDs give no sets.
pub(crate) fn uid_sets(uids: impl IntoIterator<Item = u32>) -> Vec<String> {
    uid_sets_within(uids, MAX_UID_SET_BYTES)
}

fn uid_sets_within(uids: impl IntoIterator<Item = u32>, max_bytes: usize) -> Vec<String> {
    let mut sorted: Vec<u32> = uids.into_iter().collect();
    sorted.sort_unstable();
    sorted.dedup();

    let mut ranges: Vec<(u32, u32)> = Vec::new();
    for uid in sorted {
        match ranges.last_mut() {
            Some((_, last)) if last.checked_add(1) == Some(uid) => *last = uid,
            _ => ranges.push((uid, uid)),
        }
    }

    let mut sets = Vec::new();
    let mut set = String::new();
    for (first, last) in ranges {
        let item = if first == last { first.to_string() } else { format!("{first}:{last}") };
        if !set.is_empty() && set.len() + 1 + item.len() > max_bytes {
            sets.push(std::mem::take(&mut set));
        }
        if !set.is_empty() {
            set.push(',');
        }
        set.push_str(&item);
    }
    if !set.is_empty() {
        sets.push(set);
    }
    sets
}

/// Flags the set `\Deleted` and expunges it. UID EXPUNGE (UIDPLUS) removes
/// these and nothing else; plain EXPUNGE also takes whatever another client
/// flagged, and is the fallback for a server without the extension.
fn expunge_uids(session: &mut ImapSession, uid_set: &str) -> Result<(), Box<dyn Error>> {
    session.uid_store(uid_set, "+FLAGS.SILENT (\\Deleted)")?;
    if session
        .run_command_and_check_ok(format!("UID EXPUNGE {uid_set}"))
        .is_err()
    {
        session.expunge()?;
    }
    Ok(())
}

/// Whether the mailbox lets a client create keywords of its own (`\*` in
/// PERMANENTFLAGS). A server that says nothing at all is taken at its word
/// and gets no keywords.
fn accepts_keywords(mailbox: &imap::types::Mailbox) -> bool {
    mailbox.permanent_flags.contains(&imap::types::Flag::MayCreate)
}

/// The numbered flags this batch sets, each once, smallest first.
fn distinct_colors(updates: &[FlagUpdate]) -> Vec<u8> {
    let mut colors: Vec<u8> = updates.iter().filter_map(|update| update.color).collect();
    colors.sort_unstable();
    colors.dedup();
    colors
}

/// Moves messages out of a mailbox. Returns `false` when the mailbox's
/// UIDVALIDITY changed, in which case the queued UIDs are obsolete.
pub fn move_messages(
    session: &mut ImapSession,
    folder: &str,
    uidvalidity: u32,
    uids: &[u32],
    target: &str,
) -> Result<bool, Box<dyn Error>> {
    if uids.is_empty() {
        return Ok(true);
    }
    if select_if_valid(session, folder, uidvalidity)?.is_none() {
        return Ok(false);
    }
    let target = quote_mailbox(target)?;
    let mut server_moves = true;
    for set in uid_sets(uids.iter().copied()) {
        if server_moves
            && session
                .run_command_and_check_ok(format!("UID MOVE {set} {target}"))
                .is_ok()
        {
            continue;
        }
        // Server without the MOVE extension: copy, then delete the
        // originals. UID EXPUNGE (UIDPLUS) only removes the moved messages;
        // plain EXPUNGE is the final fallback. The remaining sets skip MOVE.
        server_moves = false;
        session.run_command_and_check_ok(format!("UID COPY {set} {target}"))?;
        expunge_uids(session, &set)?;
    }
    Ok(true)
}

/// Removes messages from a mailbox for good: flagged `\Deleted`, then
/// expunged. Returns `false` when the mailbox's UIDVALIDITY changed, in
/// which case the queued UIDs name nothing.
pub fn delete_messages(
    session: &mut ImapSession,
    folder: &str,
    uidvalidity: u32,
    uids: &[u32],
) -> Result<bool, Box<dyn Error>> {
    if uids.is_empty() {
        return Ok(true);
    }
    if select_if_valid(session, folder, uidvalidity)?.is_none() {
        return Ok(false);
    }
    for set in uid_sets(uids.iter().copied()) {
        expunge_uids(session, &set)?;
    }
    Ok(true)
}

/// Puts a message the outgoing server has already taken into `folder`,
/// read: the writer has seen it. The mailbox is quoted the way every
/// other command here quotes one; the library wraps the name in quotes
/// itself, so only the escaping is done here.
pub fn append_sent(
    session: &mut ImapSession,
    folder: &str,
    message: &[u8],
) -> Result<(), Box<dyn Error>> {
    let quoted = quote_mailbox(folder)?;
    let inner = &quoted[1..quoted.len() - 1];
    session.append_with_flags(inner, message, &[imap::types::Flag::Seen])?;
    Ok(())
}

/// Creates a mailbox on the server. The name is the full path the server
/// spells it with, hierarchy delimiter and all.
pub fn create_folder(session: &mut ImapSession, folder: &str) -> Result<(), Box<dyn Error>> {
    session.run_command_and_check_ok(create_command(folder)?)?;
    Ok(())
}

/// Removes a mailbox and every message in it. The caller asks first: this
/// is the one folder operation the server cannot undo.
pub fn delete_folder(session: &mut ImapSession, folder: &str) -> Result<(), Box<dyn Error>> {
    session.run_command_and_check_ok(delete_command(folder)?)?;
    Ok(())
}

/// Renames a mailbox, moving its messages with it. Renaming INBOX is a
/// server-side move of its messages into a new mailbox, which is what the
/// protocol says it does; nothing here treats it as a special case.
pub fn rename_folder(
    session: &mut ImapSession,
    folder: &str,
    target: &str,
) -> Result<(), Box<dyn Error>> {
    session.run_command_and_check_ok(rename_command(folder, target)?)?;
    Ok(())
}

fn create_command(folder: &str) -> Result<String, Box<dyn Error>> {
    Ok(format!("CREATE {}", quote_mailbox(folder)?))
}

fn delete_command(folder: &str) -> Result<String, Box<dyn Error>> {
    Ok(format!("DELETE {}", quote_mailbox(folder)?))
}

fn rename_command(folder: &str, target: &str) -> Result<String, Box<dyn Error>> {
    Ok(format!(
        "RENAME {} {}",
        quote_mailbox(folder)?,
        quote_mailbox(target)?
    ))
}

/// A mailbox as LIST reported it: its path, and the role the server
/// declared for it, when it declared one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredFolder {
    pub path: String,
    /// The RFC 6154 SPECIAL-USE attribute the server sent for this
    /// mailbox. `None` covers both a server that sends none at all and a
    /// folder the reader made, which has no role.
    pub special_use: Option<SpecialUse>,
}

/// Lists every selectable mailbox exposed by the account, with the role
/// the server gave it. Container-only hierarchy nodes marked
/// `\\NoSelect` are omitted.
pub fn list_folders(session: &mut ImapSession) -> Result<Vec<DiscoveredFolder>, Box<dyn Error>> {
    let names = session.list(None, Some("*"))?;
    let mut folders = names
        .iter()
        .filter(|name| is_selectable_folder(name.attributes()))
        .map(|name| DiscoveredFolder {
            path: name.name().to_string(),
            special_use: special_use_of(name.attributes()),
        })
        .collect::<Vec<_>>();
    folders.sort_by(|left, right| match (
        left.path.eq_ignore_ascii_case("INBOX"),
        right.path.eq_ignore_ascii_case("INBOX"),
    ) {
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        _ => left.path.cmp(&right.path),
    });
    Ok(folders)
}

/// The first SPECIAL-USE role among a mailbox's name attributes. A server
/// may send several attributes and only one of them is a role; the rest
/// (`\\HasChildren`, `\\Marked`) say nothing about what the folder holds.
fn special_use_of(attributes: &[imap::types::NameAttribute<'_>]) -> Option<SpecialUse> {
    attributes.iter().find_map(|attribute| match attribute {
        imap::types::NameAttribute::Custom(name) => SpecialUse::parse(name),
        _ => None,
    })
}

fn is_selectable_folder(attributes: &[imap::types::NameAttribute<'_>]) -> bool {
    !attributes
        .iter()
        .any(|attribute| matches!(attribute, imap::types::NameAttribute::NoSelect))
}

/// Every UID the server still holds between `first` and `last`, for
/// reconciling stored rows against server-side expunges.
///
/// The range is the store's own window rather than the whole mailbox. While
/// the backfill pass is still walking down a large folder, a `UID SEARCH
/// ALL` would answer with two hundred thousand numbers on every IDLE
/// wake-up, and all but the window is about mail the store never claimed to
/// have.
pub fn live_uids_in(
    session: &mut ImapSession,
    first: u32,
    last: u32,
) -> Result<Vec<u32>, Box<dyn Error>> {
    if last < first {
        return Ok(Vec::new());
    }
    Ok(session
        .uid_search(format!("UID {first}:{last}"))?
        .into_iter()
        .collect())
}

pub(crate) fn select_condstore(session: &mut ImapSession, folder: &str) -> Result<(), Box<dyn Error>> {
    session.select_condstore(folder)?;
    Ok(())
}

pub(crate) fn highest_modseq(
    session: &mut ImapSession,
    folder: &str,
) -> Result<Option<u64>, Box<dyn Error>> {
    let response = session.run_command_and_read_response(format!(
        "STATUS {} (HIGHESTMODSEQ)",
        quote_mailbox(folder)?,
    ))?;
    Ok(parse_highest_modseq(&response))
}

/// A folder's change snapshot in one round trip, without selecting it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FolderStatus {
    pub uidvalidity: Option<u32>,
    pub highest_modseq: Option<u64>,
    /// Message count (STATUS MESSAGES), for detecting server-side expunges
    /// without selecting the folder.
    pub messages: Option<u32>,
}

/// Asks the server whether a folder changed, via `STATUS (UIDVALIDITY
/// HIGHESTMODSEQ)`. `Ok(None)` when the STATUS command itself fails (some
/// servers refuse it for certain mailboxes) so callers fall back to a full
/// folder pass instead of treating it as a connection error.
pub fn folder_status(
    session: &mut ImapSession,
    folder: &str,
) -> Result<Option<FolderStatus>, Box<dyn Error>> {
    let command = format!(
        "STATUS {} (MESSAGES UIDVALIDITY HIGHESTMODSEQ)",
        quote_mailbox(folder)?,
    );
    let response = match session.run_command_and_read_response(command) {
        Ok(response) => response,
        Err(imap::Error::No(_) | imap::Error::Bad(_)) => return Ok(None),
        Err(error) => return Err(error.into()),
    };
    let text = String::from_utf8_lossy(&response).to_ascii_uppercase();
    Ok(Some(FolderStatus {
        uidvalidity: parse_status_number(&text, "UIDVALIDITY"),
        highest_modseq: parse_status_number(&text, "HIGHESTMODSEQ"),
        messages: parse_status_number(&text, "MESSAGES "),
    }))
}

fn parse_status_number<T: std::str::FromStr>(response: &str, field: &str) -> Option<T> {
    // The response may also contain unsolicited STATUS lines. The solicited
    // STATUS response is the last one before the tagged completion.
    let (_, suffix) = response.rsplit_once(field)?;
    let digits = suffix
        .trim_start()
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    digits.parse().ok()
}

pub(crate) fn quote_mailbox(folder: &str) -> Result<String, Box<dyn Error>> {
    if folder.bytes().any(|byte| matches!(byte, b'\r' | b'\n' | 0)) {
        return Err("invalid mailbox name".into());
    }
    Ok(format!(
        "\"{}\"",
        folder.replace('\\', "\\\\").replace('"', "\\\"")
    ))
}

fn parse_highest_modseq(response: &[u8]) -> Option<u64> {
    let response = String::from_utf8_lossy(response).to_ascii_uppercase();
    // The response may also contain unsolicited STATUS lines. The solicited
    // STATUS response is the last one before the tagged completion.
    let (_, suffix) = response.rsplit_once("HIGHESTMODSEQ")?;
    let suffix = suffix.trim_start();
    let digits = suffix
        .chars()
        .take_while(char::is_ascii_digit)
        .collect::<String>();
    digits.parse().ok()
}

pub(crate) fn collect_messages(items: &imap::types::ZeroCopy<Vec<imap::types::Fetch>>, out: &mut Vec<FetchedMessage>) {
    for item in items.iter() {
        let Some(uid) = item.uid else { continue };
        let Some(raw) = item.body() else { continue };
        out.push(FetchedMessage {
            uid,
            flags: convert_flags(item.flags()),
            size_bytes: item.size.unwrap_or(0) as u64,
            raw: raw.to_vec(),
        });
    }
}

pub(crate) fn convert_flags(flags: &[imap::types::Flag]) -> MessageFlags {
    use imap::types::Flag;
    let mut out = MessageFlags::default();
    for flag in flags {
        match flag {
            Flag::Seen => out.seen = true,
            Flag::Answered => out.answered = true,
            Flag::Flagged => out.flagged = true,
            Flag::Draft => out.draft = true,
            Flag::Deleted => out.deleted = true,
            _ => {}
        }
    }
    out.color = crate::content::email::flag_color_from_keywords(flags.iter().filter_map(|flag| {
        match flag {
            Flag::Custom(name) => Some(name.as_ref()),
            _ => None,
        }
    }));
    out
}

#[cfg(test)]
mod tests {
    use imap::types::NameAttribute;

    use super::{
        create_command, delete_command, describe_error, distinct_colors, is_selectable_folder,
        is_unroutable_response, parse_highest_modseq, quote_mailbox, rename_command,
        special_use_of, uid_set, uid_sets, uid_sets_within, FlagUpdate, MAX_UID_SET_BYTES,
    };
    use crate::content::email::SpecialUse;

    fn update(uid: u32, color: Option<u8>) -> FlagUpdate {
        FlagUpdate { uid, read: None, flagged: Some(true), color }
    }

    #[test]
    fn a_batch_stores_each_numbered_flag_once() {
        let updates = [
            update(1, Some(4)),
            update(2, Some(0)),
            update(3, Some(4)),
            update(4, None),
            update(5, Some(9)),
        ];
        // One +FLAGS/-FLAGS pair per distinct target, not per message, and
        // a mark that touched no number asks for none.
        assert_eq!(distinct_colors(&updates), vec![0, 4, 9]);
    }

    #[test]
    fn a_batch_that_numbers_nothing_stores_no_keyword() {
        assert!(distinct_colors(&[update(1, None), update(2, None)]).is_empty());
    }

    #[test]
    fn condstore_snapshot_is_parsed_from_status_response() {
        let response = b"* STATUS Other (HIGHESTMODSEQ 12)\r\n\
            * STATUS INBOX (UIDVALIDITY 7 HIGHESTMODSEQ 918273)\r\na1 OK done\r\n";
        assert_eq!(parse_highest_modseq(response), Some(918_273));
        assert_eq!(parse_highest_modseq(b"a1 OK no mod-sequence\r\n"), None);
    }

    #[test]
    fn condstore_mailbox_names_are_safely_quoted() {
        assert_eq!(quote_mailbox("Lists/Team \\\"A\\\"").unwrap(), "\"Lists/Team \\\\\\\"A\\\\\\\"\"");
        assert!(quote_mailbox("bad\r\nname").is_err());
    }

    #[test]
    fn a_declined_response_is_named_in_the_message() {
        use imap::error::ParseError;
        let pushed = "Fetch(3, [Uid(917), Flags([Seen])])".to_string();
        let error = imap::Error::Parse(ParseError::Unexpected(pushed.clone()));
        assert!(describe_error(&error).ends_with(&pushed));
        assert!(is_unroutable_response(&error));

        let error = imap::Error::Parse(ParseError::Invalid(b"* 3 GARBAGE\r\n".to_vec()));
        assert!(describe_error(&error).ends_with("* 3 GARBAGE"));
        // Nothing the connection can be trusted to have consumed cleanly.
        assert!(!is_unroutable_response(&error));

        let error = imap::Error::No("mailbox is gone".to_string());
        assert_eq!(describe_error(&error), error.to_string());
        assert!(!is_unroutable_response(&error));
    }

    #[test]
    fn folder_listing_skips_only_non_selectable_containers() {
        assert!(is_selectable_folder(&[]));
        assert!(is_selectable_folder(&[NameAttribute::NoInferiors]));
        assert!(!is_selectable_folder(&[NameAttribute::NoSelect]));
    }

    #[test]
    fn a_listed_folder_carries_the_role_its_server_declared() {
        use std::borrow::Cow;
        let gmail_all = [
            NameAttribute::NoInferiors,
            NameAttribute::Custom(Cow::Borrowed("\\HasNoChildren")),
            NameAttribute::Custom(Cow::Borrowed("\\All")),
        ];
        assert_eq!(special_use_of(&gmail_all), Some(SpecialUse::All));
        assert_eq!(
            special_use_of(&[NameAttribute::Custom(Cow::Borrowed("\\trash"))]),
            Some(SpecialUse::Trash),
            "the attribute is the server's to spell"
        );
        assert_eq!(special_use_of(&[NameAttribute::Marked]), None);
        assert_eq!(
            special_use_of(&[NameAttribute::Custom(Cow::Borrowed("\\Important"))]),
            None,
            "an attribute that is no role leaves the folder without one"
        );
    }

    #[test]
    fn a_folder_command_quotes_the_mailbox_it_names() {
        let created = create_command("Work/Clients").expect("a plain name is valid");
        assert!(created.starts_with("CREATE "));
        assert!(created.ends_with(&quote_mailbox("Work/Clients").expect("valid")));
    }

    #[test]
    fn a_renamed_folder_carries_both_names_quoted_apart() {
        let renamed = rename_command("Old Name", "New Name").expect("plain names are valid");
        let old = quote_mailbox("Old Name").expect("valid");
        let new = quote_mailbox("New Name").expect("valid");
        assert!(renamed.contains(&format!("{old} {new}")));
    }

    #[test]
    fn a_mailbox_name_carrying_a_line_break_reaches_no_command() {
        assert!(create_command("Work\r\nLOGOUT").is_err());
        assert!(delete_command("Work\nLOGOUT").is_err());
        assert!(rename_command("Work", "Other\nLOGOUT").is_err());
    }

    #[test]
    fn a_uid_set_is_the_uids_joined_by_commas_in_the_order_given() {
        assert_eq!(uid_set([7, 3, 4_000_000_000]), "7,3,4000000000");
        assert_eq!(uid_set([9]), "9");
        assert!(uid_set([]).is_empty());
    }

    /// Every UID a list of sets names, as a server reads them.
    fn expand(sets: &[String]) -> Vec<u32> {
        let mut uids = Vec::new();
        for set in sets {
            for item in set.split(',') {
                match item.split_once(':') {
                    Some((first, last)) => {
                        uids.extend(first.parse::<u32>().unwrap()..=last.parse::<u32>().unwrap())
                    }
                    None => uids.push(item.parse().unwrap()),
                }
            }
        }
        uids
    }

    #[test]
    fn consecutive_uids_become_one_range_and_duplicates_go() {
        assert_eq!(uid_sets([7, 3, 5, 4, 4, 4_000_000_000]), ["3:5,7,4000000000"]);
        assert_eq!(uid_sets([u32::MAX - 1, u32::MAX]), [format!("{}:{}", u32::MAX - 1, u32::MAX)]);
        assert!(uid_sets([]).is_empty());
    }

    #[test]
    fn a_large_scattered_batch_splits_into_sets_within_the_limit() {
        // Every other UID: no ranges form, so the text is as long as it gets.
        let uids: Vec<u32> = (0..20_000).map(|n| 1_000_000 + n * 2).collect();
        let sets = uid_sets(uids.iter().copied());
        assert!(sets.len() > 1);
        assert!(sets.iter().all(|set| set.len() <= MAX_UID_SET_BYTES));
        assert_eq!(expand(&sets), uids);
    }

    #[test]
    fn sets_fill_up_to_the_limit_before_splitting() {
        let sets = uid_sets_within([10, 12, 14, 16], 5);
        assert_eq!(sets, ["10,12", "14,16"]);
        let sets = uid_sets_within([10, 11, 12, 20], 7);
        assert_eq!(sets, ["10:12", "20"]);
    }
}
