//! What every protocol client needs from the network before it can speak its
//! own protocol: a bounded socket, TLS over it, a line-oriented conversation,
//! an HTTP agent, and the switch that bars the process from all of it.
//!
//! Nothing here knows IMAP from POP3 from SMTP. Reply parsing, login and
//! everything else a protocol defines stays with the client that speaks it.

use std::error::Error;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use crate::content::email::ConnectionSecurity;

/// Whether this process is barred from talking to a mail server. A store
/// selected with `--db` is a curated one — a demo, a screenshot, a
/// benchmark — and synchronizing configured accounts into it would both
/// overwrite the curation and put real mail in a file meant to be shown
/// around. `--online` alongside `--db` opts back in.
static OFFLINE: AtomicBool = AtomicBool::new(false);

/// Bars this process from synchronizing. Set at startup, before any worker
/// thread exists; nothing turns it back off.
pub fn set_offline() {
    OFFLINE.store(true, Ordering::Relaxed);
}

pub fn offline() -> bool {
    OFFLINE.load(Ordering::Relaxed)
}

/// How long the TCP handshake may take before the server counts as
/// unreachable. Without it a black-holed route holds the worker for however
/// long the kernel is willing to retransmit a SYN.
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(30);

/// How long one socket read or write may stall. This bounds a single syscall
/// and not a whole command, so a bulk FETCH or a large RETR may still run for
/// minutes as long as bytes keep arriving; what it rules out is a read that
/// never returns.
pub const IO_TIMEOUT: Duration = Duration::from_secs(60);

/// When the kernel starts probing a silent connection, how often it retries,
/// and how many failures condemn it. A synchronization connection spends
/// almost all its life parked in IDLE or between downloads, where nothing is
/// exchanged for minutes at a time, and a link that dies without a FIN (a
/// sleep, a changed network, a NAT table dropping the flow) is invisible to
/// the socket until something is sent. These probes turn that into an error
/// instead of a thread that waits forever.
const KEEPALIVE_IDLE: Duration = Duration::from_secs(60);
const KEEPALIVE_INTERVAL: Duration = Duration::from_secs(10);
const KEEPALIVE_RETRIES: u32 = 6;

/// The bounds a socket is opened under.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SocketBounds {
    pub connect: Duration,
    /// One read or one write, never a whole command.
    pub io: Duration,
    /// Whether the kernel probes the connection while it is silent.
    pub keepalive: bool,
}

impl SocketBounds {
    /// A connection that is held: synchronization, which idles and downloads.
    pub const HELD: SocketBounds =
        SocketBounds { connect: CONNECT_TIMEOUT, io: IO_TIMEOUT, keepalive: true };

    /// A conversation that is over in a few exchanges. Each step gets `step`
    /// and no probes are armed, since nothing waits on a silent line.
    pub const fn brief(step: Duration) -> SocketBounds {
        SocketBounds { connect: step, io: step, keepalive: false }
    }
}

/// Opens a bounded TCP connection for a held session: every resolved address
/// is tried in turn, and the one that answers carries timeouts and keepalive
/// probes from the moment it is handed on.
pub fn open_socket(host: &str, port: u16) -> Result<TcpStream, Box<dyn Error>> {
    open_socket_within(host, port, SocketBounds::HELD)
}

/// [`open_socket`] under bounds the caller names.
pub fn open_socket_within(
    host: &str,
    port: u16,
    bounds: SocketBounds,
) -> Result<TcpStream, Box<dyn Error>> {
    let mut last_error = None;
    for address in (host, port).to_socket_addrs()? {
        match TcpStream::connect_timeout(&address, bounds.connect) {
            Ok(socket) => {
                socket.set_read_timeout(Some(bounds.io))?;
                socket.set_write_timeout(Some(bounds.io))?;
                if bounds.keepalive {
                    let keepalive = socket2::TcpKeepalive::new()
                        .with_time(KEEPALIVE_IDLE)
                        .with_interval(KEEPALIVE_INTERVAL)
                        .with_retries(KEEPALIVE_RETRIES);
                    socket2::SockRef::from(&socket).set_tcp_keepalive(&keepalive)?;
                }
                return Ok(socket);
            }
            Err(error) => last_error = Some(error),
        }
    }
    Err(Box::new(last_error.unwrap_or_else(|| {
        io::Error::new(io::ErrorKind::NotFound, format!("no address for {host}:{port}"))
    })))
}

/// TLS over an open socket, verified against `host`.
pub fn tls(host: &str, stream: TcpStream) -> Result<native_tls::TlsStream<TcpStream>, Box<dyn Error>> {
    Ok(native_tls::TlsConnector::new()?.connect(host, stream)?)
}

/// The connection under a conversation, in the clear or under TLS.
pub enum Line {
    Plain(TcpStream),
    Tls(native_tls::TlsStream<TcpStream>),
}

impl Line {
    /// The line a freshly opened socket starts as. Only `Tls` is secured from
    /// the first byte; a STARTTLS line starts in the clear and is upgraded
    /// once the protocol has asked for it, through [`Wire::secure`].
    pub fn over(
        host: &str,
        security: ConnectionSecurity,
        socket: TcpStream,
    ) -> Result<Line, Box<dyn Error>> {
        match security {
            ConnectionSecurity::Tls => Ok(Line::Tls(tls(host, socket)?)),
            _ => Ok(Line::Plain(socket)),
        }
    }
}

impl Read for Line {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        match self {
            Line::Plain(stream) => stream.read(buffer),
            Line::Tls(stream) => stream.read(buffer),
        }
    }
}

impl Write for Line {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        match self {
            Line::Plain(stream) => stream.write(buffer),
            Line::Tls(stream) => stream.write(buffer),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Line::Plain(stream) => stream.flush(),
            Line::Tls(stream) => stream.flush(),
        }
    }
}

/// The two directions of a CRLF conversation: whole lines out, buffered
/// reads in. Generic over what carries it, so a protocol's framing is
/// testable over a buffer instead of a socket.
pub struct Wire<S: Read + Write> {
    reader: BufReader<S>,
}

impl<S: Read + Write> Wire<S> {
    pub fn new(stream: S) -> Self {
        Wire { reader: BufReader::new(stream) }
    }

    /// Writes one command and its CRLF, and flushes.
    pub fn send_line(&mut self, command: &str) -> io::Result<()> {
        let stream = self.reader.get_mut();
        stream.write_all(command.as_bytes())?;
        stream.write_all(b"\r\n")?;
        stream.flush()
    }

    /// Appends the next line, terminator included, to `line`. Zero bytes
    /// read means the server hung up.
    pub fn read_line(&mut self, line: &mut String) -> io::Result<usize> {
        self.reader.read_line(line)
    }

    /// [`read_line`](Wire::read_line) for a line that need not be text.
    pub fn read_raw_line(&mut self, line: &mut Vec<u8>) -> io::Result<usize> {
        self.reader.read_until(b'\n', line)
    }

    /// The outgoing side, for a payload that is not one command line.
    pub fn stream(&mut self) -> &mut S {
        self.reader.get_mut()
    }

    /// What carried the conversation. Anything read ahead and not yet
    /// consumed is lost.
    pub fn into_inner(self) -> S {
        self.reader.into_inner()
    }
}

impl Wire<Line> {
    /// The plain connection back out, to be handed to TLS. Only ever called
    /// straight after the server has agreed to the upgrade, where it has
    /// said nothing further and there is nothing buffered to lose.
    pub fn into_plain(self) -> Result<TcpStream, Box<dyn Error>> {
        match self.into_inner() {
            Line::Plain(stream) => Ok(stream),
            Line::Tls(_) => Err("the connection is already secured".into()),
        }
    }

    /// The same conversation under TLS: the second half of STLS or STARTTLS.
    pub fn secure(self, host: &str) -> Result<Wire<Line>, Box<dyn Error>> {
        Ok(Wire::new(Line::Tls(tls(host, self.into_plain()?)?)))
    }
}

/// A ureq agent builder that verifies TLS with the platform's trust store,
/// which is what every HTTP caller in the mail path wants. Timeouts and
/// redirect policy differ per caller and are added by it.
pub fn http_agent_builder() -> Result<ureq::AgentBuilder, Box<dyn Error>> {
    Ok(ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(native_tls::TlsConnector::new()?)))
}

/// An agent for one short request and its answer: `timeout` bounds the
/// connection and, separately, the whole call.
pub fn http_agent(timeout: Duration) -> Result<ureq::Agent, Box<dyn Error>> {
    Ok(http_agent_builder()?.timeout_connect(timeout).timeout(timeout).build())
}

/// Percent-encodes everything outside the RFC 3986 unreserved set.
pub fn url_encode(value: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            other => {
                out.push('%');
                out.push(HEX[usize::from(other >> 4)] as char);
                out.push(HEX[usize::from(other & 0x0f)] as char);
            }
        }
    }
    out
}

/// True where `host` is `suffix` or a name under it, so `imap.gmail.com`
/// matches `gmail.com` and `notgmail.com` does not. `suffix` is expected in
/// lower case; `host` is taken as written.
pub fn host_matches(host: &str, suffix: &str) -> bool {
    let host = host.trim().trim_end_matches('.');
    if host.len() == suffix.len() {
        return host.eq_ignore_ascii_case(suffix);
    }
    // A name under the suffix: the suffix at the end, with a dot before it.
    host.len() > suffix.len()
        && host.is_char_boundary(host.len() - suffix.len())
        && host[host.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
        && host.as_bytes()[host.len() - suffix.len() - 1] == b'.'
}

/// A conversation with no socket under it, for the tests of whatever speaks
/// over a [`Wire`].
#[cfg(test)]
pub(crate) mod testing {
    use std::io::{self, Cursor, Read, Write};

    /// The server's side is read from a canned transcript; the client's side
    /// is kept for the test to read back.
    pub(crate) struct Transcript {
        server: Cursor<Vec<u8>>,
        client: Vec<u8>,
    }

    impl Transcript {
        pub(crate) fn new(server: &str) -> Self {
            Transcript { server: Cursor::new(server.as_bytes().to_vec()), client: Vec::new() }
        }

        /// What the client said, as text.
        pub(crate) fn said(self) -> String {
            String::from_utf8(self.client).expect("the client wrote UTF-8")
        }
    }

    impl Read for Transcript {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            self.server.read(buffer)
        }
    }

    impl Write for Transcript {
        fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
            self.client.write(buffer)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testing::Transcript;
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn a_wire_sends_whole_lines_and_reads_them_back_one_at_a_time() {
        let mut wire = Wire::new(Transcript::new("first\r\nsecond\r\n"));
        wire.send_line("HELLO").expect("written");
        wire.send_line("").expect("an empty line is still a line");
        let mut line = String::new();
        assert!(wire.read_line(&mut line).expect("a line") > 0);
        assert_eq!(line, "first\r\n");
        let mut raw = Vec::new();
        wire.read_raw_line(&mut raw).expect("a line");
        assert_eq!(raw, b"second\r\n");
        line.clear();
        assert_eq!(wire.read_line(&mut line).expect("end of transcript"), 0);
        assert_eq!(wire.into_inner().said(), "HELLO\r\n\r\n");
    }

    #[test]
    fn a_payload_written_to_the_stream_lands_between_the_lines_around_it() {
        let mut wire = Wire::new(Transcript::new(""));
        wire.send_line("DATA").expect("written");
        wire.stream().write_all(b"body\r\n").expect("written");
        wire.send_line(".").expect("written");
        assert_eq!(wire.into_inner().said(), "DATA\r\nbody\r\n.\r\n");
    }

    /// A listener on the loopback address and a socket opened to it.
    fn loopback(bounds: SocketBounds) -> (TcpListener, TcpStream) {
        let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
        let port = listener.local_addr().expect("bound").port();
        let socket = open_socket_within("127.0.0.1", port, bounds).expect("the listener answers");
        (listener, socket)
    }

    #[test]
    fn an_opened_socket_carries_the_bounds_it_was_opened_under() {
        let (_listener, held) = loopback(SocketBounds::HELD);
        assert_eq!(held.read_timeout().expect("readable"), Some(IO_TIMEOUT));
        assert_eq!(held.write_timeout().expect("readable"), Some(IO_TIMEOUT));
        assert!(socket2::SockRef::from(&held).keepalive().expect("readable"));

        let step = Duration::from_secs(7);
        let (_listener, brief) = loopback(SocketBounds::brief(step));
        assert_eq!(brief.read_timeout().expect("readable"), Some(step));
        assert_eq!(brief.write_timeout().expect("readable"), Some(step));
        assert!(!socket2::SockRef::from(&brief).keepalive().expect("readable"));
    }

    #[test]
    fn a_port_nobody_listens_on_is_an_error_and_not_a_wait() {
        let port = {
            let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a free port");
            listener.local_addr().expect("bound").port()
        };
        assert!(open_socket_within("127.0.0.1", port, SocketBounds::brief(Duration::from_secs(2)))
            .is_err());
    }

    #[test]
    fn a_plain_line_is_left_in_the_clear_until_the_protocol_upgrades_it() {
        let (_listener, socket) = loopback(SocketBounds::HELD);
        let line = Line::over("127.0.0.1", ConnectionSecurity::StartTls, socket).expect("no I/O");
        assert!(matches!(line, Line::Plain(_)));
        // And the plain socket comes back out for the upgrade.
        assert!(Wire::new(line).into_plain().is_ok());
    }

    #[test]
    fn url_encoding_escapes_everything_outside_the_unreserved_set() {
        assert_eq!(url_encode("u123/ab+c"), "u123%2Fab%2Bc");
        assert_eq!(url_encode("plain-id_0.k~"), "plain-id_0.k~");
        assert_eq!(url_encode("jane doe@example.com"), "jane%20doe%40example.com");
        assert_eq!(url_encode("ż"), "%C5%BC");
    }

    #[test]
    fn a_host_matches_its_suffix_or_a_name_under_it_and_nothing_else() {
        assert!(host_matches("gmail.com", "gmail.com"));
        assert!(host_matches("imap.gmail.com", "gmail.com"));
        assert!(host_matches(" IMAP.Gmail.COM. ", "gmail.com"));
        assert!(!host_matches("notgmail.com", "gmail.com"));
        assert!(!host_matches("gmail.com.evil.test", "gmail.com"));
        assert!(!host_matches("com", "gmail.com"));
    }
}
