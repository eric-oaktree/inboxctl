//! The speaking half of the control socket.
//!
//! `inboxctl-cli` opens a connection, writes one request, reads one
//! answer, and exits. A script that wants a session keeps a [`Client`] and
//! writes several.

use std::error::Error;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use crate::control::{Request, Response};

/// How long a window is given to answer one request. A request may be a
/// whole typed sentence, so this is generous; it is here to keep a script
/// from hanging on a window that has stopped answering.
const REPLY_TIMEOUT: Duration = Duration::from_secs(300);

/// How often [`wait_for_start`] tries the socket again.
const RETRY_INTERVAL: Duration = Duration::from_millis(50);

pub struct Client {
    reader: BufReader<UnixStream>,
    writer: UnixStream,
}

impl Client {
    pub fn connect(path: &Path) -> Result<Self, Box<dyn Error>> {
        let stream = UnixStream::connect(path)
            .map_err(|error| format!("cannot reach {}: {error}", path.display()))?;
        stream.set_read_timeout(Some(REPLY_TIMEOUT))?;
        Ok(Client { reader: BufReader::new(stream.try_clone()?), writer: stream })
    }

    /// Sends one command and returns what the window said.
    pub fn send(&mut self, command: &str, args: &[String]) -> Result<Response, Box<dyn Error>> {
        let request = Request { command: command.to_string(), args: args.to_vec() };
        writeln!(self.writer, "{}", serde_json::to_string(&request)?)?;
        self.writer.flush()?;
        let mut line = String::new();
        if self.reader.read_line(&mut line)? == 0 {
            return Err("the window closed the connection without answering".into());
        }
        Ok(serde_json::from_str(&line)?)
    }
}

/// Waits until the window at `path` answers, or until `timeout` runs out.
///
/// A demo script starts the window and its first command in the same
/// breath; this is what makes the second one wait for the first. The
/// socket appears before the window is drawn, so what is waited for is the
/// answer it gives, and never the file.
pub fn wait_for_start(path: &Path, timeout: Duration) -> Result<(), Box<dyn Error>> {
    let deadline = Instant::now() + timeout;
    // What went wrong last time round, so a timeout can say why.
    let mut last;
    loop {
        match Client::connect(path).and_then(|mut client| client.send("ping", &[])) {
            Ok(response) if response.ok => return Ok(()),
            Ok(response) => last = response.error.unwrap_or_default(),
            Err(error) => last = error.to_string(),
        }
        if Instant::now() >= deadline {
            return Err(format!(
                "{} did not answer within {:.0?}: {last}",
                path.display(),
                timeout
            )
            .into());
        }
        std::thread::sleep(RETRY_INTERVAL);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn waiting_for_a_window_that_never_starts_ends_with_the_reason() {
        let missing = std::env::temp_dir().join("inboxctl-control-absent.sock");
        let _ = std::fs::remove_file(&missing);
        let error = wait_for_start(&missing, Duration::from_millis(120))
            .expect_err("nothing is listening there");
        let error = error.to_string();
        assert!(error.contains("did not answer"), "{error}");
        // The last thing that went wrong is carried, so a script can say why
        // it gave up.
        assert!(error.contains("cannot reach"), "{error}");
    }
}
