//! Minimal POP3 access: connect, name what the mailbox holds, and fetch raw
//! messages for ingestion.
//!
//! One pass is one conversation: connect, read the greeting, secure the line,
//! authenticate, ask what is there, download what the store is missing, and
//! quit. The three ways an incoming port is secured are all here: a line that
//! is TLS from the first byte (995), one that starts in the clear and is
//! upgraded by STLS (110), and one that stays in the clear, which belongs
//! only on a relay the reader runs themselves.
//!
//! What POP3 cannot do shapes the rest of the client. There is one mailbox,
//! so nothing here lists folders. There is no server-side flag a client may
//! write, so nothing here stores one. The only identity a message carries
//! between passes is its UIDL string, which is why [`Session::entries`] joins
//! LIST against UIDL and refuses a server that will not give one.

use std::error::Error;
use std::io::{Read, Write};

use crate::content::email::{Account, ConnectionSecurity, Credential, Protocol, ServerConfig};
use crate::content::mime::base64;
use crate::protocol::net::{self, Wire};
use crate::protocol::oauth::{self, Mechanism};
use crate::protocol::progress::SyncStage;

pub use crate::protocol::net::Line;

/// A POP3 session over a real socket, secured or in the clear.
pub type Pop3Session = Session<Line>;

/// One message as the mailbox lists it: the number this conversation refers
/// to it by, the identity it keeps between conversations, and its size.
///
/// The number is good only for the length of one session; the server is free
/// to renumber between them. The UIDL is what says whether the store already
/// holds this message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MessageEntry {
    pub number: u32,
    pub uidl: String,
    pub size_bytes: u64,
}

/// Opens and authenticates a POP3 session against the account's incoming
/// server, leaving it in the transaction state.
pub fn connect(account: &Account) -> Result<Pop3Session, Box<dyn Error>> {
    connect_to(&account.incoming)
}

/// [`connect`], reporting how far the connection has got. Opening the line
/// and spending the credential are separate waits, and a caller that draws
/// the state is told when one ends and the next begins; a slow server and a
/// refused password look the same from the window otherwise.
pub fn connect_reporting(
    account: &Account,
    on_stage: impl FnMut(SyncStage),
) -> Result<Pop3Session, Box<dyn Error>> {
    connect_to_reporting(&account.incoming, on_stage)
}

/// [`connect`] against one server block, which is what a connection check
/// has and an account does not.
pub fn connect_to(server: &ServerConfig) -> Result<Pop3Session, Box<dyn Error>> {
    connect_to_reporting(server, |_| {})
}

/// [`connect_to`], reporting the stage the connection has reached.
pub fn connect_to_reporting(
    server: &ServerConfig,
    mut on_stage: impl FnMut(SyncStage),
) -> Result<Pop3Session, Box<dyn Error>> {
    if server.protocol != Protocol::Pop3 {
        return Err(
            format!("incoming protocol {:?} is invalid for a POP3 connection", server.protocol)
                .into(),
        );
    }

    // Settled before the socket is opened: an account whose credentials
    // cannot be produced should say so without holding a connection open
    // while a keychain is unlocked.
    let credential =
        server.credential()?.ok_or("auth method does not yield a password")?;

    crate::debug_log!("{}", crate::labels::diagnostics::connecting_2(&server.host, server.port));
    on_stage(SyncStage::Connecting);
    let socket = net::open_socket(&server.host, server.port)?;
    let mut session = Session::new(Line::over(&server.host, server.security, socket)?);
    let greeting = session.reply_ok()?;
    if server.security == ConnectionSecurity::StartTls {
        session.command("STLS")?;
        session = Session { line: session.line.secure(&server.host)? };
    }
    let capabilities = session.capabilities();
    on_stage(SyncStage::Authenticating);
    session.authenticate(server, &credential, &capabilities, &greeting)?;
    crate::debug_log!("{}", crate::labels::diagnostics::logged_as(&server.username));
    Ok(session)
}

/// The login this client will attempt.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Login {
    /// SASL over the named mechanism, which is how a bearer token is spent.
    Sasl(Mechanism),
    /// APOP: the password is proved by digesting it with the timestamp the
    /// greeting offered, so it never crosses the link.
    Apop,
    /// USER then PASS.
    UserPass,
}

/// Picks the login for a credential and what the server said about itself.
///
/// A token goes out through SASL or not at all. XOAUTH2 comes first for the
/// same reason it does over IMAP and SMTP: Google speaks only that, and a
/// server that names neither mechanism is more likely to be one of the
/// providers that took XOAUTH2 without advertising it. A password prefers
/// APOP wherever the greeting offered a timestamp, since that keeps the
/// password off the link even when the link is in the clear.
pub fn choose_login(
    has_token: bool,
    capabilities: &[String],
    apop_timestamp: Option<&str>,
) -> Login {
    if has_token {
        return Login::Sasl(Mechanism::choose(&oauth::offered_mechanisms(capabilities, "SASL")));
    }
    match apop_timestamp {
        Some(_) => Login::Apop,
        None => Login::UserPass,
    }
}

/// The `<...>` timestamp an APOP-capable greeting carries, without its angle
/// brackets. A greeting that carries no address-shaped token offers no APOP,
/// and the `@` is what tells the two apart: RFC 1939 specifies a msgid, and a
/// server that writes some other bracketed word is not offering a challenge.
pub fn apop_timestamp(greeting: &str) -> Option<&str> {
    let start = greeting.find('<')?;
    let rest = &greeting[start + 1..];
    let end = rest.find('>')?;
    let stamp = &rest[..end];
    stamp.contains('@').then_some(stamp)
}

/// The APOP digest: MD5 of the greeting's timestamp followed by the shared
/// secret, written as lowercase hexadecimal.
pub fn apop_digest(timestamp: &str, password: &str) -> String {
    let mut input = String::with_capacity(timestamp.len() + password.len() + 2);
    input.push('<');
    input.push_str(timestamp);
    input.push('>');
    input.push_str(password);
    md5(input.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect()
}

/// What a status line says when it is not a refusal.
#[derive(Debug, PartialEq, Eq)]
enum Reply {
    /// `+OK`, with whatever text followed it.
    Ok(String),
    /// `+`, a SASL challenge. Both mechanisms this client speaks say
    /// everything in their first response, so a challenge always means the
    /// server is about to refuse and wants an empty line first.
    Challenge,
}

/// One POP3 conversation: commands out, replies in. Generic over what carries
/// it, so the framing, the multi-line terminator and the login choice are all
/// testable over a buffer instead of a socket.
pub struct Session<S: Read + Write> {
    line: Wire<S>,
}

impl<S: Read + Write> Session<S> {
    pub fn new(line: S) -> Self {
        Session { line: Wire::new(line) }
    }

    /// What the server can do, as CAPA names it. A server old enough to have
    /// no CAPA command answers `-ERR`, which is not a failure of the
    /// connection: it says the client must decide on its own.
    pub fn capabilities(&mut self) -> Vec<String> {
        if self.send_line("CAPA").is_err() || !matches!(self.reply(), Ok(Reply::Ok(_))) {
            return Vec::new();
        }
        match self.multiline() {
            Ok(body) => String::from_utf8_lossy(&body)
                .lines()
                .map(|line| line.trim_end().to_string())
                .filter(|line| !line.is_empty())
                .collect(),
            Err(_) => Vec::new(),
        }
    }

    /// Proves who the client is, over whichever login [`choose_login`] picked
    /// for this credential and this server.
    fn authenticate(
        &mut self,
        server: &ServerConfig,
        credential: &Credential,
        capabilities: &[String],
        greeting: &str,
    ) -> Result<(), Box<dyn Error>> {
        let username = &server.username;
        let timestamp = apop_timestamp(greeting);
        let has_token = matches!(credential, Credential::Token(_));
        match (choose_login(has_token, capabilities, timestamp), credential) {
            (Login::Sasl(mechanism), Credential::Token(token)) => {
                self.sasl(mechanism.name(), &mechanism.initial(server, token))
                    .map_err(|error| oauth::token_refused(error, Some(mechanism)))?;
            }
            (Login::Apop, Credential::Password(password)) => {
                let digest = apop_digest(
                    timestamp.expect("APOP is only chosen where the greeting offered one"),
                    password,
                );
                self.secret(&format!("APOP {username} {digest}"))?;
            }
            (_, Credential::Password(password)) => {
                self.command(&format!("USER {username}"))?;
                self.secret(&format!("PASS {password}"))?;
            }
            // A token has no USER/PASS spelling: offering one as a password
            // hands the token to a server that can only log the failure.
            (login, Credential::Token(_)) => {
                return Err(format!("an OAuth token cannot be spent over {login:?}").into());
            }
        }
        crate::debug_log!("{}", crate::labels::diagnostics::authenticated_as(username));
        Ok(())
    }

    /// One SASL exchange. The initial response carries the whole credential;
    /// a challenge coming back means the server is refusing it and wants the
    /// empty line that lets it say why.
    fn sasl(&mut self, mechanism: &str, initial: &str) -> Result<(), Box<dyn Error>> {
        self.send_line(&format!("AUTH {mechanism} {}", base64(initial.as_bytes())))?;
        match self.reply().map_err(|error| -> Box<dyn Error> {
            format!("authentication: {error}").into()
        })? {
            Reply::Ok(_) => Ok(()),
            Reply::Challenge => {
                self.send_line("")?;
                match self.reply() {
                    Ok(_) => Ok(()),
                    Err(error) => Err(format!("authentication: {error}").into()),
                }
            }
        }
    }

    /// Every message the mailbox holds, by the number this session refers to
    /// it by, with the identity that outlives the session.
    ///
    /// A server that will not answer UIDL is refused here. Without it the
    /// only identity a message has is its number, which the server may
    /// reassign between sessions, and downloading against numbers would put a
    /// second copy of the mailbox in the store on every pass.
    pub fn entries(&mut self) -> Result<Vec<MessageEntry>, Box<dyn Error>> {
        self.command("LIST")?;
        let sizes = parse_numbered(&self.multiline()?);
        self.command("UIDL").map_err(|error| {
            format!(
                "{error}; this server does not support UIDL, and without it a message \
                 cannot be recognized between sessions"
            )
        })?;
        let uidls = parse_numbered(&self.multiline()?);
        Ok(join_entries(&sizes, &uidls))
    }

    /// The full raw message, headers and body, as RETR gives it.
    pub fn retrieve(&mut self, number: u32) -> Result<Vec<u8>, Box<dyn Error>> {
        self.command(&format!("RETR {number}"))?;
        self.multiline()
    }

    /// A message's headers, plus the first `lines` lines of its body. Reads a
    /// message without committing to its size, which is what a connection
    /// check wants and what a mailbox holding a very large message needs.
    pub fn top(&mut self, number: u32, lines: u32) -> Result<Vec<u8>, Box<dyn Error>> {
        self.command(&format!("TOP {number} {lines}"))?;
        self.multiline()
    }

    /// Marks a message for deletion. Nothing is removed until QUIT: a session
    /// that ends any other way leaves the mailbox as it found it.
    pub fn delete(&mut self, number: u32) -> Result<(), Box<dyn Error>> {
        self.command(&format!("DELE {number}"))?;
        Ok(())
    }

    /// Ends the session, which is also what commits every DELE it issued.
    pub fn quit(&mut self) -> Result<(), Box<dyn Error>> {
        self.command("QUIT")?;
        Ok(())
    }

    /// Sends a command and reads the status line it must get. A refusal is
    /// named for the command it answered, so the log says which step of the
    /// conversation the server stopped at.
    fn command(&mut self, command: &str) -> Result<String, Box<dyn Error>> {
        let verb = command.split_whitespace().next().unwrap_or("the command").to_string();
        self.send_line(command)?;
        self.reply_ok().map_err(|error| format!("{verb}: {error}").into())
    }

    /// A command that holds a credential: the same exchange, named for the
    /// step it is, so no part of what was sent reaches a log.
    fn secret(&mut self, command: &str) -> Result<String, Box<dyn Error>> {
        self.send_line(command)?;
        self.reply_ok().map_err(|error| format!("authentication: {error}").into())
    }

    fn reply_ok(&mut self) -> Result<String, Box<dyn Error>> {
        match self.reply()? {
            Reply::Ok(text) => Ok(text),
            Reply::Challenge => Err("unexpected authentication challenge".into()),
        }
    }

    /// Reads one status line. `-ERR` becomes the error, with whatever the
    /// server said after it.
    fn reply(&mut self) -> Result<Reply, Box<dyn Error>> {
        let mut line = String::new();
        if self.line.read_line(&mut line)? == 0 {
            return Err("the server closed the connection".into());
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if let Some(text) = line.strip_prefix("+OK") {
            return Ok(Reply::Ok(text.trim_start().to_string()));
        }
        if let Some(text) = line.strip_prefix("-ERR") {
            return Err(format!("POP3 error:{}", pad(text)).into());
        }
        if line == "+" || line.starts_with("+ ") {
            return Ok(Reply::Challenge);
        }
        Err(format!("invalid POP3 response: `{line}`").into())
    }

    /// Reads a multi-line response up to the line holding one period, and
    /// gives back the body with the terminator gone and every stuffed leading
    /// period put back to one.
    fn multiline(&mut self) -> Result<Vec<u8>, Box<dyn Error>> {
        let mut body = Vec::new();
        loop {
            let mut line = Vec::new();
            if self.line.read_raw_line(&mut line)? == 0 {
                return Err("the server closed the connection mid-response".into());
            }
            let content = strip_newline(&line);
            if content == b"." {
                return Ok(body);
            }
            match content.first() {
                Some(b'.') => body.extend_from_slice(&content[1..]),
                _ => body.extend_from_slice(content),
            }
            body.extend_from_slice(b"\r\n");
        }
    }

    fn send_line(&mut self, command: &str) -> std::io::Result<()> {
        self.line.send_line(command)
    }
}

fn pad(text: &str) -> String {
    match text.trim() {
        "" => String::new(),
        text => format!(" {text}"),
    }
}

fn strip_newline(line: &[u8]) -> &[u8] {
    let mut end = line.len();
    while end > 0 && matches!(line[end - 1], b'\r' | b'\n') {
        end -= 1;
    }
    &line[..end]
}

/// The `<number> <value>` lines LIST and UIDL both answer with. A line that
/// carries no number is skipped: some servers write a header line first.
fn parse_numbered(body: &[u8]) -> Vec<(u32, String)> {
    String::from_utf8_lossy(body)
        .lines()
        .filter_map(|line| {
            let mut words = line.split_whitespace();
            let number: u32 = words.next()?.parse().ok()?;
            Some((number, words.next()?.to_string()))
        })
        .collect()
}

/// Pairs the sizes LIST gave with the identities UIDL gave. A message the
/// server numbered in one answer and not the other is left out: without both
/// halves it can be neither recognized nor recorded at its size.
fn join_entries(sizes: &[(u32, String)], uidls: &[(u32, String)]) -> Vec<MessageEntry> {
    let mut entries: Vec<MessageEntry> = uidls
        .iter()
        .filter_map(|(number, uidl)| {
            let size = sizes.iter().find(|(listed, _)| listed == number)?;
            Some(MessageEntry {
                number: *number,
                uidl: uidl.clone(),
                size_bytes: size.1.parse().unwrap_or(0),
            })
        })
        .collect();
    entries.sort_by_key(|entry| entry.number);
    entries
}

/// MD5 (RFC 1321), the digest APOP is specified over and the only use this
/// program has for it. It is written here because it has one caller and the
/// algorithm is fixed.
fn md5(data: &[u8]) -> [u8; 16] {
    const SHIFTS: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, //
        5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, //
        4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, //
        6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    const SINES: [u32; 64] = [
        0xd76aa478, 0xe8c7b756, 0x242070db, 0xc1bdceee, 0xf57c0faf, 0x4787c62a, 0xa8304613,
        0xfd469501, 0x698098d8, 0x8b44f7af, 0xffff5bb1, 0x895cd7be, 0x6b901122, 0xfd987193,
        0xa679438e, 0x49b40821, 0xf61e2562, 0xc040b340, 0x265e5a51, 0xe9b6c7aa, 0xd62f105d,
        0x02441453, 0xd8a1e681, 0xe7d3fbc8, 0x21e1cde6, 0xc33707d6, 0xf4d50d87, 0x455a14ed,
        0xa9e3e905, 0xfcefa3f8, 0x676f02d9, 0x8d2a4c8a, 0xfffa3942, 0x8771f681, 0x6d9d6122,
        0xfde5380c, 0xa4beea44, 0x4bdecfa9, 0xf6bb4b60, 0xbebfbc70, 0x289b7ec6, 0xeaa127fa,
        0xd4ef3085, 0x04881d05, 0xd9d4d039, 0xe6db99e5, 0x1fa27cf8, 0xc4ac5665, 0xf4292244,
        0x432aff97, 0xab9423a7, 0xfc93a039, 0x655b59c3, 0x8f0ccc92, 0xffeff47d, 0x85845dd1,
        0x6fa87e4f, 0xfe2ce6e0, 0xa3014314, 0x4e0811a1, 0xf7537e82, 0xbd3af235, 0x2ad7d2bb,
        0xeb86d391,
    ];

    let mut message = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    message.push(0x80);
    while message.len() % 64 != 56 {
        message.push(0);
    }
    message.extend_from_slice(&bits.to_le_bytes());

    let mut state: [u32; 4] = [0x67452301, 0xefcdab89, 0x98badcfe, 0x10325476];
    for block in message.as_chunks::<64>().0.iter() {
        let mut words = [0u32; 16];
        for (index, word) in words.iter_mut().enumerate() {
            *word = u32::from_le_bytes(
                block[index * 4..index * 4 + 4].try_into().expect("four bytes"),
            );
        }
        let [mut a, mut b, mut c, mut d] = state;
        for round in 0..64 {
            let (mixed, word) = match round / 16 {
                0 => ((b & c) | (!b & d), round),
                1 => ((d & b) | (!d & c), (5 * round + 1) % 16),
                2 => (b ^ c ^ d, (3 * round + 5) % 16),
                _ => (c ^ (b | !d), (7 * round) % 16),
            };
            let mixed = mixed
                .wrapping_add(a)
                .wrapping_add(SINES[round])
                .wrapping_add(words[word]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(mixed.rotate_left(SHIFTS[round]));
        }
        state[0] = state[0].wrapping_add(a);
        state[1] = state[1].wrapping_add(b);
        state[2] = state[2].wrapping_add(c);
        state[3] = state[3].wrapping_add(d);
    }

    let mut digest = [0u8; 16];
    for (index, word) in state.iter().enumerate() {
        digest[index * 4..index * 4 + 4].copy_from_slice(&word.to_le_bytes());
    }
    digest
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::email::AuthMethod;
    use crate::protocol::net::testing::Transcript;

    fn session(transcript: &str) -> Session<Transcript> {
        Session::new(Transcript::new(transcript))
    }

    /// What the client said, as text.
    fn said(session: Session<Transcript>) -> String {
        session.line.into_inner().said()
    }

    /// The mailbox the transcripts belong to. Only the fields the login reads
    /// matter here.
    fn server(auth: AuthMethod) -> ServerConfig {
        ServerConfig {
            protocol: Protocol::Pop3,
            host: "pop.example.com".into(),
            port: 995,
            security: ConnectionSecurity::Tls,
            username: "jane".into(),
            auth,
        }
    }

    #[test]
    fn a_multiline_response_ends_at_the_lone_period_and_gives_back_stuffed_lines_unstuffed() {
        let mut session = session(
            "+OK 42 octets\r\nSubject: t\r\n\r\n.hidden\r\nordinary\r\n...two\r\n.\r\n+OK bye\r\n",
        );
        let raw = session.retrieve(3).expect("the message");
        let text = String::from_utf8(raw).expect("the message is text");
        assert!(text.contains("\r\nhidden\r\n"), "{text}");
        assert!(text.contains("\r\nordinary\r\n"), "{text}");
        assert!(text.ends_with("..two\r\n"), "{text}");
        // The conversation is still usable: the terminator was consumed and
        // nothing after it was.
        assert!(session.command("QUIT").is_ok());
        assert_eq!(said(session), "RETR 3\r\nQUIT\r\n");
    }

    #[test]
    fn a_refusal_is_named_for_the_step_it_answered_and_carries_what_the_server_said() {
        let mut session = session("-ERR no such message\r\n");
        let error = session.retrieve(9).expect_err("the server refused").to_string();
        assert!(error.starts_with("RETR: "), "{error}");
        assert!(error.contains("no such message"), "{error}");
    }

    #[test]
    fn a_server_that_hangs_up_is_not_taken_for_success() {
        let mut silent = session("");
        let error = silent.command("STAT").expect_err("nothing was said").to_string();
        assert!(error.contains("closed the connection"), "{error}");

        let mut truncated = session("+OK here it comes\r\nSubject: t\r\n");
        let error = truncated.retrieve(1).expect_err("no terminator").to_string();
        assert!(error.contains("closed the connection"), "{error}");
    }

    #[test]
    fn the_mailbox_listing_pairs_each_size_with_the_identity_that_outlives_the_session() {
        let mut session = session(
            "+OK 2 messages\r\n1 1200\r\n3 980\r\n.\r\n\
             +OK\r\n1 QhdPYR:00WBw1Ph7x7\r\n3 QhdPYS:00WBw1Ph7x8\r\n.\r\n",
        );
        let entries = session.entries().expect("a listing");
        assert_eq!(
            entries,
            vec![
                MessageEntry {
                    number: 1,
                    uidl: "QhdPYR:00WBw1Ph7x7".into(),
                    size_bytes: 1200,
                },
                MessageEntry {
                    number: 3,
                    uidl: "QhdPYS:00WBw1Ph7x8".into(),
                    size_bytes: 980,
                },
            ]
        );
        assert_eq!(said(session), "LIST\r\nUIDL\r\n");
    }

    #[test]
    fn a_server_without_uidl_is_refused_because_nothing_would_recognize_a_message() {
        let mut session = session("+OK 1 message\r\n1 1200\r\n.\r\n-ERR unknown command\r\n");
        let error = session.entries().expect_err("no identity to sync against").to_string();
        assert!(error.contains("UIDL"), "{error}");
    }

    #[test]
    fn a_message_numbered_by_only_one_of_the_two_answers_is_left_out() {
        let sizes = [(1, "100".to_string()), (2, "200".to_string())];
        let uidls = [(2, "b".to_string()), (7, "g".to_string())];
        let entries = join_entries(&sizes, &uidls);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].number, 2);
    }

    #[test]
    fn a_server_with_no_capa_command_reports_nothing_rather_than_failing() {
        let mut session = session("-ERR unknown command\r\n");
        assert!(session.capabilities().is_empty());
        // The connection survives it, which is the point of not failing.
        assert_eq!(said(session), "CAPA\r\n");
    }

    #[test]
    fn capabilities_are_read_from_the_multiline_reply() {
        let mut session =
            session("+OK capability list follows\r\nTOP\r\nUIDL\r\nSASL PLAIN XOAUTH2\r\n.\r\n");
        let capabilities = session.capabilities();
        assert_eq!(capabilities, ["TOP", "UIDL", "SASL PLAIN XOAUTH2"]);
        assert_eq!(oauth::offered_mechanisms(&capabilities, "SASL"), ["PLAIN", "XOAUTH2"]);
    }

    #[test]
    fn a_token_picks_a_sasl_mechanism_and_a_password_never_does() {
        let xoauth2 = ["SASL PLAIN XOAUTH2".to_string()];
        let bearer = ["SASL PLAIN OAUTHBEARER".to_string()];
        let both = ["SASL XOAUTH2 OAUTHBEARER".to_string()];
        assert_eq!(choose_login(true, &xoauth2, None), Login::Sasl(Mechanism::XOAuth2));
        assert_eq!(choose_login(true, &bearer, None), Login::Sasl(Mechanism::OAuthBearer));
        assert_eq!(choose_login(true, &both, None), Login::Sasl(Mechanism::XOAuth2));
        // A server that named no mechanism at all, or answered no CAPA.
        assert_eq!(choose_login(true, &[], None), Login::Sasl(Mechanism::XOAuth2));
        // A token is spent through SASL even where the greeting offers APOP.
        assert_eq!(choose_login(true, &[], Some("1.2@host")), Login::Sasl(Mechanism::XOAuth2));
    }

    #[test]
    fn a_password_prefers_apop_wherever_the_greeting_offered_a_timestamp() {
        assert_eq!(choose_login(false, &[], Some("1896.697170952@dbc")), Login::Apop);
        assert_eq!(choose_login(false, &[], None), Login::UserPass);
        // A capability list changes nothing for a password login.
        assert_eq!(
            choose_login(false, &["SASL XOAUTH2".to_string()], None),
            Login::UserPass
        );
    }

    #[test]
    fn only_an_address_shaped_token_in_the_greeting_is_an_apop_challenge() {
        assert_eq!(
            apop_timestamp("POP3 server ready <1896.697170952@dbc.mtview.ca.us>"),
            Some("1896.697170952@dbc.mtview.ca.us")
        );
        assert_eq!(apop_timestamp("POP3 server ready"), None);
        assert_eq!(apop_timestamp("Dovecot <ready> here"), None);
    }

    /// The worked example in RFC 1939 section 7: the timestamp, the shared
    /// secret `tanstaaf`, and the digest a client is expected to send.
    #[test]
    fn the_apop_digest_matches_the_worked_example_in_the_specification() {
        assert_eq!(
            apop_digest("1896.697170952@dbc.mtview.ca.us", "tanstaaf"),
            "c4c9334bac560ecc979e58001b3e22fb"
        );
    }

    /// Two of the test vectors published in RFC 1321 appendix A.5, which is
    /// what says this digest is MD5 and not something close to it.
    #[test]
    fn the_digest_matches_the_published_md5_vectors() {
        let hex = |data: &[u8]| {
            md5(data).iter().map(|byte| format!("{byte:02x}")).collect::<String>()
        };
        assert_eq!(hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(
            hex(b"12345678901234567890123456789012345678901234567890\
                  123456789012345678901234567890"),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }

    #[test]
    fn a_token_goes_out_through_sasl_and_is_never_offered_as_a_password() {
        let mut session = session("+OK authenticated\r\n");
        session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Token("ya29-sekrit".into()),
                &["SASL PLAIN XOAUTH2".to_string()],
                "ready <1.2@pop.example.com>",
            )
            .expect("accepted");
        let said = said(session);
        let expected = base64(crate::protocol::oauth::xoauth2("jane", "ya29-sekrit").as_bytes());
        assert_eq!(said, format!("AUTH XOAUTH2 {expected}\r\n"));
        assert!(!said.contains("PASS"), "{said}");
        assert!(!said.contains("APOP"), "{said}");
    }

    #[test]
    fn the_standard_mechanism_carries_the_token_where_it_is_the_only_one_offered() {
        let mut session = session("+OK authenticated\r\n");
        session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Token("tok".into()),
                &["SASL PLAIN OAUTHBEARER".to_string()],
                "ready",
            )
            .expect("accepted");
        let expected =
            base64(crate::protocol::oauth::oauthbearer("jane", "pop.example.com", 995, "tok").as_bytes());
        assert_eq!(said(session), format!("AUTH OAUTHBEARER {expected}\r\n"));
    }

    #[test]
    fn a_refused_token_says_which_mechanism_carried_it_without_quoting_it() {
        // The server answers the initial response with a challenge, which is
        // how a SASL refusal reaches the client: an empty line, then the error.
        let mut session = session("+ eyJzdGF0dXMiOiJpbnZhbGlkX3Rva2VuIn0=\r\n-ERR invalid\r\n");
        let error = session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Token("ya29-sekrit".into()),
                &["SASL XOAUTH2".to_string()],
                "ready",
            )
            .expect_err("the server refused")
            .to_string();
        assert!(error.contains("XOAUTH2"), "{error}");
        assert!(error.contains("oauth login"), "{error}");
        assert!(!error.contains("ya29-sekrit"), "{error}");
    }

    #[test]
    fn a_password_is_proved_by_digest_where_the_greeting_offered_one() {
        let mut session = session("+OK maildrop has 1 message\r\n");
        session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Password("tanstaaf".into()),
                &[],
                "POP3 server ready <1896.697170952@dbc.mtview.ca.us>",
            )
            .expect("accepted");
        let said = said(session);
        assert_eq!(
            said,
            "APOP jane c4c9334bac560ecc979e58001b3e22fb\r\n"
        );
        assert!(!said.contains("tanstaaf"), "{said}");
    }

    #[test]
    fn a_greeting_with_no_challenge_falls_back_to_user_and_pass() {
        let mut session = session("+OK\r\n+OK maildrop has 1 message\r\n");
        session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Password("hunter2".into()),
                &[],
                "POP3 server ready",
            )
            .expect("accepted");
        assert_eq!(said(session), "USER jane\r\nPASS hunter2\r\n");
    }

    #[test]
    fn a_refused_password_is_reported_without_quoting_what_was_sent() {
        let mut session = session("+OK\r\n-ERR authentication failed\r\n");
        let error = session
            .authenticate(
                &server(AuthMethod::Password),
                &Credential::Password("hunter2".into()),
                &[],
                "POP3 server ready",
            )
            .expect_err("the server refused")
            .to_string();
        assert!(error.starts_with("authentication: "), "{error}");
        assert!(!error.contains("hunter2"), "{error}");
    }

    #[test]
    fn a_message_is_read_without_its_body_by_asking_for_the_top_of_it() {
        let mut session = session("+OK\r\nSubject: t\r\nFrom: a@example.com\r\n.\r\n");
        let raw = session.top(4, 0).expect("the headers");
        assert!(String::from_utf8_lossy(&raw).contains("Subject: t"));
        assert_eq!(said(session), "TOP 4 0\r\n");
    }

    #[test]
    fn a_removal_is_marked_and_only_the_goodbye_commits_it() {
        let mut session = session("+OK message 2 deleted\r\n+OK bye\r\n");
        session.delete(2).expect("marked");
        session.quit().expect("committed");
        assert_eq!(said(session), "DELE 2\r\nQUIT\r\n");
    }
}
