//! Handing a message to the account's outgoing server.
//!
//! One submission is one conversation: connect, greet, secure the line,
//! authenticate, name the envelope, send the message, and quit. Nothing is
//! kept between messages — a composer sends once, and a connection held
//! open between sends would only be a connection to time out.
//!
//! The three ways a submission port is secured are all here: a line that
//! is TLS from the first byte (465), one that starts in the clear and is
//! upgraded by STARTTLS (587), and — for a relay on the loopback address,
//! which is the only place it belongs — one that stays in the clear.

use std::error::Error;
use std::io::{Read, Write};
use std::time::Duration;

use crate::content::email::{ConnectionSecurity, Credential, Protocol, ServerConfig};
use crate::content::mime::base64;
use crate::content::mime::Envelope;
use crate::protocol::net::{self, Line, SocketBounds, Wire};
use crate::protocol::oauth::{self, Mechanism};

/// How long a step of the conversation may take. A submission server that
/// has stopped answering must not hold the composer open indefinitely; the
/// writer gets the message back and can try again.
const TIMEOUT: Duration = Duration::from_secs(30);

/// Submits `message` to `server` for the addresses `envelope` names.
///
/// The message is the RFC 5322 bytes exactly as they should arrive; the
/// dot-stuffing DATA needs is applied here, since that is a property of
/// the conversation and not of the message.
pub fn send(
    server: &ServerConfig,
    envelope: &Envelope,
    message: &[u8],
) -> Result<(), Box<dyn Error>> {
    let mut session = open(server, &envelope.sender)?;
    session.command(&format!("MAIL FROM:<{}>", envelope.sender), 250).map_err(about_the_message)?;
    for recipient in &envelope.recipients {
        session.command(&format!("RCPT TO:<{recipient}>"), 250).map_err(about_the_message)?;
    }
    session.command("DATA", 354).map_err(about_the_message)?;
    session.write_message(message)?;
    session
        .reply(250)
        .map_err(|error| about_the_message(within(error, "the message was refused")))?;
    // The message is accepted; a server that then mishandles the goodbye
    // has not unaccepted it, so the send stands either way.
    let _ = session.command("QUIT", 221);
    crate::debug_log!("{}", crate::labels::diagnostics::submitted_recipient_s_via(envelope.recipients.len(), &server.host));
    Ok(())
}

/// Opens the conversation and gets as far as being authenticated, which
/// is everything a submission and a connection check have in common.
fn open(server: &ServerConfig, sender: &str) -> Result<Session<Line>, Box<dyn Error>> {
    if server.protocol != Protocol::Smtp {
        return Err(format!("outgoing protocol {:?} is unsupported; select SMTP", server.protocol).into());
    }
    // `None` where the server wants no credential at all: a relay on the
    // loopback address, which is the one case `security = "none"` is for.
    let credential = server.credential()?;
    crate::debug_log!("{}", crate::labels::diagnostics::connecting_2(&server.host, server.port));
    let stream = net::open_socket_within(&server.host, server.port, SocketBounds::brief(TIMEOUT))?;
    let mut session = Session::new(Line::over(&server.host, server.security, stream)?);
    session.reply(220)?;
    let greeting = client_name(sender);
    let mut capabilities = session.ehlo(&greeting)?;
    if server.security == ConnectionSecurity::StartTls {
        session.command("STARTTLS", 220)?;
        session = Session { line: session.line.secure(&server.host)? };
        capabilities = session.ehlo(&greeting)?;
    }
    if let Some(credential) = credential {
        session.authenticate(&capabilities, server, &credential)?;
    }
    Ok(session)
}

/// Connects, authenticates and says goodbye without naming an envelope, so
/// a connection check exercises the credentials without a message being
/// anywhere near the conversation.
pub fn probe(server: &ServerConfig, sender: &str) -> Result<(), Box<dyn Error>> {
    let mut session = open(server, sender)?;
    let _ = session.command("QUIT", 221);
    Ok(())
}

/// Opens the conversation `send` opens and stops after logging in: the
/// line is secured, the credentials are offered, and the session is closed
/// without a message. It is what the Connection Wizard asks before it
/// writes an account, so a wrong host, port, security setting or password
/// is reported while the reader is still looking at the field it is in.
pub fn check(server: &ServerConfig) -> Result<(), Box<dyn Error>> {
    // EHLO names a domain, and the account's own user name is the only
    // one this conversation knows.
    probe(server, &server.username)
}

/// What the client calls itself in EHLO. A server that checks it at all
/// checks that it looks like a domain, so the sender's own is the one to
/// give.
fn client_name(sender: &str) -> String {
    match sender.rsplit_once('@') {
        Some((_, domain)) if !domain.is_empty() => domain.to_string(),
        _ => "localhost".to_string(),
    }
}

/// A reply carrying a code other than the one the step needed.
#[derive(Debug)]
pub struct Refusal {
    pub code: u16,
    /// The steps the refusal passed through, outermost first, and what the
    /// server said.
    text: String,
    /// The server refused this message itself, not the session: sending
    /// it again unchanged draws the same answer.
    about_the_message: bool,
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.text)
    }
}

impl Error for Refusal {}

/// Whether `error` is a permanent refusal of the message: a 5xx reply to
/// the envelope or the content. A retry cannot change that answer; a
/// timeout, a dropped line or a 4xx may go through later.
pub fn undeliverable(error: &(dyn Error + 'static)) -> bool {
    error
        .downcast_ref::<Refusal>()
        .is_some_and(|refusal| refusal.about_the_message && (500..600).contains(&refusal.code))
}

/// A server's permanent refusal of a message, for tests of what reads one.
#[cfg(test)]
pub(crate) fn refused_message(code: u16, text: &str) -> Box<dyn Error> {
    Box::new(Refusal { code, text: text.to_string(), about_the_message: true })
}

/// Names the step an error happened in, keeping a refusal a refusal.
fn within(error: Box<dyn Error>, step: &str) -> Box<dyn Error> {
    match error.downcast::<Refusal>() {
        Ok(mut refusal) => {
            refusal.text = format!("{step}: {}", refusal.text);
            refusal
        }
        Err(error) => format!("{step}: {error}").into(),
    }
}

/// Marks a refusal as the server's answer to the message.
fn about_the_message(error: Box<dyn Error>) -> Box<dyn Error> {
    match error.downcast::<Refusal>() {
        Ok(mut refusal) => {
            refusal.about_the_message = true;
            refusal
        }
        Err(error) => error,
    }
}

/// One SMTP conversation: commands out, replies in. Generic over what
/// carries it, so the framing — reply parsing, dot-stuffing — is testable
/// over a buffer rather than a socket.
struct Session<S: Read + Write> {
    line: Wire<S>,
}

impl<S: Read + Write> Session<S> {
    fn new(line: S) -> Self {
        Session { line: Wire::new(line) }
    }

    /// Greets the server and hands back what it says it can do, upper-cased
    /// so the capability lines compare regardless of how they are written.
    fn ehlo(&mut self, name: &str) -> Result<Vec<String>, Box<dyn Error>> {
        let reply = self.command(&format!("EHLO {name}"), 250)?;
        Ok(reply.iter().map(|line| line.to_uppercase()).collect())
    }

    /// Names the message's sender to the server, over whichever of the two
    /// mechanisms it offers. PLAIN is one round trip and is what a modern
    /// submission server advertises; LOGIN is there for the ones that
    /// still only offer that.
    ///
    /// The credential lines go out through [`secret`], which keeps what
    /// was sent out of the diagnosis if the server refuses it.
    ///
    /// [`secret`]: Session::secret
    fn authenticate(
        &mut self,
        capabilities: &[String],
        server: &ServerConfig,
        credential: &Credential,
    ) -> Result<(), Box<dyn Error>> {
        let username = &server.username;
        let mechanisms = oauth::offered_mechanisms(capabilities, "AUTH");
        let offered = |name: &str| mechanisms.iter().any(|word| word == name);
        match credential {
            // A token is never offered as a password: the two are spent
            // through different mechanisms, and PLAIN with a token in the
            // password field is a token handed to a server that will only
            // log the failure.
            Credential::Token(token) => {
                let mechanism = Mechanism::choose(&mechanisms);
                let initial = mechanism.initial(server, token);
                self.secret(
                    &format!("AUTH {} {}", mechanism.name(), base64(initial.as_bytes())),
                    235,
                )
                .map_err(|error| oauth::token_refused(error, Some(mechanism)))?;
            }
            Credential::Password(password) if offered("PLAIN") => {
                let credential = format!("\0{username}\0{password}");
                self.secret(&format!("AUTH PLAIN {}", base64(credential.as_bytes())), 235)?;
            }
            Credential::Password(password) if offered("LOGIN") => {
                self.command("AUTH LOGIN", 334)?;
                self.secret(&base64(username.as_bytes()), 334)?;
                self.secret(&base64(password.as_bytes()), 235)?;
            }
            Credential::Password(_) => {
                return Err(format!(
                    "no supported authentication method (server offers: {})",
                    if mechanisms.is_empty() {
                        "nothing".to_string()
                    } else {
                        mechanisms.join(" ")
                    }
                )
                .into());
            }
        }
        crate::debug_log!("{}", crate::labels::diagnostics::authenticated_as(username));
        Ok(())
    }

    /// Sends a command and reads the reply it must get. A refusal is named
    /// for the command it answered, so the debug log says which step of the
    /// conversation the server stopped at.
    fn command(&mut self, command: &str, expected: u16) -> Result<Vec<String>, Box<dyn Error>> {
        let verb = command.split_whitespace().next().unwrap_or("the command").to_string();
        self.send_line(command)?;
        self.reply(expected).map_err(|error| within(error, &verb))
    }

    /// A command carrying a credential: the same exchange, named for the
    /// step rather than quoted, so no part of it reaches a log.
    fn secret(&mut self, command: &str, expected: u16) -> Result<Vec<String>, Box<dyn Error>> {
        self.send_line(command)?;
        self.reply(expected).map_err(|error| within(error, "authentication"))
    }

    fn send_line(&mut self, command: &str) -> std::io::Result<()> {
        self.line.send_line(command)
    }

    /// The message between DATA and the dot that ends it. A line of the
    /// message that begins with a dot gets a second one, so it cannot be
    /// read as the terminator.
    fn write_message(&mut self, message: &[u8]) -> std::io::Result<()> {
        let line = self.line.stream();
        for part in message.split_inclusive(|byte| *byte == b'\n') {
            if part.first() == Some(&b'.') {
                line.write_all(b".")?;
            }
            line.write_all(part)?;
        }
        if !message.ends_with(b"\n") {
            line.write_all(b"\r\n")?;
        }
        line.write_all(b".\r\n")?;
        line.flush()
    }

    /// Reads one reply, however many lines it runs to, and checks its code.
    /// The text of each line comes back without the code in front of it —
    /// which is what the EHLO capabilities are read from.
    fn reply(&mut self, expected: u16) -> Result<Vec<String>, Box<dyn Error>> {
        let mut lines = Vec::new();
        let code = loop {
            let mut line = String::new();
            if self.line.read_line(&mut line)? == 0 {
                return Err("the server closed the connection".into());
            }
            let line = line.trim_end_matches(['\r', '\n']);
            if line.len() < 3 || !line.is_char_boundary(3) {
                return Err(format!("invalid SMTP response: `{line}`").into());
            }
            let code: u16 = line[..3]
                .parse()
                .map_err(|_| format!("invalid SMTP response: `{line}`"))?;
            let rest = &line[3..];
            lines.push(rest.trim_start_matches(['-', ' ']).to_string());
            // A hyphen after the code says the reply carries on; a space
            // (or nothing at all) is its last line.
            if !rest.starts_with('-') {
                break code;
            }
        };
        if code != expected {
            return Err(Box::new(Refusal {
                code,
                text: format!("SMTP error {code}: {}", lines.join("; ")),
                about_the_message: false,
            }));
        }
        Ok(lines)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::content::email::AuthMethod;
    use crate::protocol::net::testing::Transcript;

    /// The submission server the transcripts belong to. Only the fields
    /// authentication reads matter here.
    fn server(auth: AuthMethod) -> ServerConfig {
        ServerConfig {
            protocol: Protocol::Smtp,
            host: "smtp.example.com".into(),
            port: 587,
            security: ConnectionSecurity::StartTls,
            username: "jane".into(),
            auth,
        }
    }

    fn session(transcript: &str) -> Session<Transcript> {
        Session::new(Transcript::new(transcript))
    }

    /// What the client said, as text.
    fn said(session: Session<Transcript>) -> String {
        session.line.into_inner().said()
    }

    #[test]
    fn a_multiline_reply_is_read_to_its_last_line_and_gives_up_its_capabilities() {
        let mut session =
            session("250-mail.example\r\n250-SIZE 35882577\r\n250 AUTH PLAIN LOGIN\r\n");
        let capabilities = session.ehlo("example.com").expect("a complete reply");
        assert_eq!(capabilities.len(), 3);
        assert_eq!(capabilities[2], "AUTH PLAIN LOGIN");
        assert_eq!(said(session), "EHLO example.com\r\n");
    }

    #[test]
    fn a_refusal_is_named_for_the_step_it_answered_and_carries_what_the_server_said() {
        let mut session = session("550 5.7.1 relay not permitted\r\n");
        let error = session
            .command("RCPT TO:<nobody@elsewhere.test>", 250)
            .expect_err("the server refused");
        let error = error.to_string();
        assert!(error.starts_with("RCPT: "), "{error}");
        assert!(error.contains("550"));
        assert!(error.contains("relay not permitted"));
    }

    #[test]
    fn only_a_5xx_to_the_message_is_undeliverable() {
        let refused = |reply: &str| {
            let mut session = session(reply);
            session.command("RCPT TO:<nobody@elsewhere.test>", 250).expect_err("refused")
        };
        let permanent = about_the_message(refused("550 5.1.1 no such user\r\n"));
        assert!(undeliverable(&*permanent));
        assert!(permanent.to_string().contains("no such user"));
        assert!(!undeliverable(&*about_the_message(refused("451 4.3.0 try later\r\n"))));
        // The same code refusing the session, not the message, is worth
        // another try once the account is fixed.
        assert!(!undeliverable(&*refused("535 5.7.8 bad credentials\r\n")));
        assert!(!undeliverable(&*about_the_message("the server closed the connection".into())));
    }

    #[test]
    fn a_refused_credential_is_reported_without_quoting_what_was_sent() {
        let mut session = session("334 VXNlcm5hbWU6\r\n535 5.7.8 bad credentials\r\n");
        let capabilities = vec!["AUTH LOGIN".to_string()];
        // The first line answers AUTH LOGIN itself; the refusal lands on
        // the line that carried the username, which is a secret line.
        let error = session
            .authenticate(
                &capabilities,
                &server(AuthMethod::Password),
                &Credential::Password("hunter2".into()),
            )
            .expect_err("the server refused");
        let error = error.to_string();
        assert!(error.starts_with("authentication: "), "{error}");
        assert!(!error.contains("hunter2"));
    }

    #[test]
    fn a_server_offering_nothing_this_client_speaks_says_so() {
        let mut session = session("");
        let error = session
            .authenticate(
                &["AUTH GSSAPI".to_string()],
                &server(AuthMethod::Password),
                &Credential::Password("hunter2".into()),
            )
            .expect_err("no shared mechanism");
        assert!(error.to_string().contains("GSSAPI"));
    }

    #[test]
    fn plain_authentication_sends_the_credential_as_one_null_separated_word() {
        let mut session = session("235 accepted\r\n");
        session
            .authenticate(
                &["AUTH PLAIN LOGIN".to_string()],
                &server(AuthMethod::Password),
                &Credential::Password("hunter2".into()),
            )
            .expect("accepted");
        let said = said(session);
        assert_eq!(said, format!("AUTH PLAIN {}\r\n", base64(b"\0jane\0hunter2")));
    }

    #[test]
    fn a_line_that_begins_with_a_dot_is_stuffed_so_it_cannot_end_the_message() {
        let mut session = session("");
        session
            .write_message(b"Subject: t\r\n\r\n.hidden\r\nordinary\r\n..two\r\n")
            .expect("written");
        let said = said(session);
        assert!(said.contains("\r\n..hidden\r\n"));
        assert!(said.contains("\r\n...two\r\n"));
        assert!(said.contains("\r\nordinary\r\n"));
        assert!(said.ends_with("\r\n.\r\n"));
    }

    #[test]
    fn a_message_not_ending_in_a_newline_still_gets_its_terminator_on_a_line_of_its_own() {
        let mut session = session("");
        session.write_message(b"no trailing newline").expect("written");
        assert!(said(session).ends_with("no trailing newline\r\n.\r\n"));
    }

    #[test]
    fn a_server_that_hangs_up_mid_reply_is_not_taken_for_success() {
        let mut session = session("");
        let error = session.reply(220).expect_err("nothing was said");
        assert!(error.to_string().contains("closed the connection"));
    }

    #[test]
    fn the_client_names_itself_by_the_senders_domain() {
        assert_eq!(client_name("jane@example.com"), "example.com");
        assert_eq!(client_name("nonsense"), "localhost");
    }

    #[test]
    fn a_token_goes_out_through_xoauth2_where_the_server_offers_it() {
        let mut session = session("235 accepted\r\n");
        session
            .authenticate(
                &["AUTH PLAIN LOGIN XOAUTH2".to_string()],
                &server(AuthMethod::Password),
                &Credential::Token("tok".into()),
            )
            .expect("accepted");
        let said = said(session);
        let expected = base64(crate::protocol::oauth::xoauth2("jane", "tok").as_bytes());
        assert_eq!(said, format!("AUTH XOAUTH2 {expected}\r\n"));
    }

    #[test]
    fn a_server_offering_only_the_standard_mechanism_gets_oauthbearer() {
        let mut session = session("235 accepted\r\n");
        session
            .authenticate(
                &["AUTH PLAIN OAUTHBEARER".to_string()],
                &server(AuthMethod::Password),
                &Credential::Token("tok".into()),
            )
            .expect("accepted");
        let said = said(session);
        let expected =
            base64(crate::protocol::oauth::oauthbearer("jane", "smtp.example.com", 587, "tok").as_bytes());
        assert_eq!(said, format!("AUTH OAUTHBEARER {expected}\r\n"));
    }

    #[test]
    fn a_token_is_never_offered_as_a_password() {
        let mut session = session("235 accepted\r\n");
        session
            .authenticate(
                &["AUTH PLAIN LOGIN".to_string()],
                &server(AuthMethod::Password),
                &Credential::Token("tok".into()),
            )
            .expect("accepted");
        let said = said(session);
        assert!(said.starts_with("AUTH XOAUTH2 "), "{said}");
        assert!(!said.contains("AUTH PLAIN"), "{said}");
    }

    #[test]
    fn a_refused_token_says_which_mechanism_carried_it_and_what_to_do() {
        let mut session = session("535 5.7.8 invalid credentials\r\n");
        let error = session
            .authenticate(
                &["AUTH XOAUTH2".to_string()],
                &server(AuthMethod::Password),
                &Credential::Token("ya29-sekrit".into()),
            )
            .expect_err("the server refused")
            .to_string();
        assert!(error.contains("XOAUTH2"), "{error}");
        assert!(error.contains("oauth login"), "{error}");
        assert!(!error.contains("ya29-sekrit"), "{error}");
    }
}
