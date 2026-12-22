//! The control socket.
//!
//! inboxctl listens on a Unix socket so that something outside the window
//! can ask it questions and, in a demo build, work it. Two callers are
//! planned for it: `inboxctl-cli`, which turns a shell line into one
//! request, and the MCP server (see [`mcp`]).
//!
//! The wire is one JSON object per line in each direction, so a script in
//! any language can speak it without a library. A request names a command
//! and its words; the answer says whether the command ran and what it
//! produced.
//!
//! One request may take a while: `send-keys a 50ms b` is two presses with a
//! pause between them. The pauses are the connection thread's, never the
//! window's, so a script that spaces its keystrokes out over a minute
//! leaves the window as responsive as it was.
//!
//! Everything that works the window, as opposed to reading it, is compiled
//! only under `--cfg demo` (see [`demo`] and `task demo:build`). A release build
//! answers `ping` and `status` and refuses the rest by name.

pub mod client;
pub mod command;
#[cfg(demo)]
pub mod demo;
pub mod mcp;
pub mod server;

use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc;

use serde::{Deserialize, Serialize};

/// What one request asks for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
}

/// What one request produced.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub ok: bool,
    /// What the command produced. `null` for a command whose whole answer
    /// is that it ran.
    #[serde(default)]
    pub result: serde_json::Value,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl Response {
    pub fn done(result: serde_json::Value) -> Self {
        Response { ok: true, result, error: None }
    }

    pub fn failed(error: impl Into<String>) -> Self {
        Response {
            ok: false,
            result: serde_json::Value::Null,
            error: Some(error.into()),
        }
    }
}

/// What the window is asked to do. Reading the window is always available;
/// working it is [`Action::Demo`], which exists only in a demo build.
#[derive(Debug, Clone, PartialEq)]
pub enum Action {
    /// Answers `"pong"`. A script waits for the window to start by
    /// retrying this until it is answered.
    Ping,
    /// What the window is showing, as a JSON object.
    Status,
    /// Mail changed in the store behind the window's back: the MCP server
    /// wrote it. The window shows it afresh and pushes it to the server.
    MailChanged,
    #[cfg(demo)]
    Demo(demo::DemoAction),
}

/// What the window sends back: a value, or why it could not.
pub type Answer = Result<serde_json::Value, String>;

/// The other end of one request, held until the window has an answer.
///
/// A screenshot answers once the frame it names has reached the screen,
/// never when the request arrives, so the reply travels into the paint
/// path and is answered from there. Dropping one without answering
/// tells the waiting connection the request was abandoned.
#[derive(Debug)]
pub struct Reply(mpsc::Sender<Answer>);

impl Reply {
    pub fn ok(self, value: serde_json::Value) {
        let _ = self.0.send(Ok(value));
    }

    pub fn done(self) {
        self.ok(serde_json::Value::Null);
    }

    pub fn failed(self, message: impl Into<String>) {
        let _ = self.0.send(Err(message.into()));
    }
}

/// One action on its way to the window, with the reply channel it is
/// answered on.
#[derive(Debug)]
pub struct Envelope {
    pub action: Action,
    pub reply: Reply,
}

/// Hands an action to the window. `false` says the window is gone, which
/// ends the connection that was speaking to it.
pub type Dispatch = Box<dyn Fn(Envelope) -> bool + Send + Sync + 'static>;

/// Where the socket lives when `[remote] socket` is left empty.
pub fn default_socket_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(crate::shared::dirs::app_state_dir()?.join("control.sock"))
}

/// The socket a configured path names. An empty path is the default one,
/// and a leading `~` is the home directory, because this path is as often
/// typed on a command line as written in a file.
pub fn socket_path(configured: &str) -> Result<PathBuf, Box<dyn Error>> {
    let configured = configured.trim();
    if configured.is_empty() {
        return default_socket_path();
    }
    if let Some(rest) = configured.strip_prefix("~/") {
        let home = dirs::home_dir().ok_or("cannot determine home directory")?;
        return Ok(home.join(rest));
    }
    Ok(PathBuf::from(configured))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_configured_socket_path_is_taken_as_written_and_an_empty_one_is_the_default() {
        assert_eq!(socket_path("/tmp/demo.sock").unwrap(), PathBuf::from("/tmp/demo.sock"));
        // Surrounding space is a typo; the name is what is left.
        assert_eq!(socket_path("  /tmp/demo.sock ").unwrap(), PathBuf::from("/tmp/demo.sock"));
        assert_eq!(socket_path("").unwrap(), default_socket_path().unwrap());
    }

    #[test]
    fn a_home_relative_socket_path_is_expanded() {
        let expanded = socket_path("~/run/inboxctl.sock").unwrap();
        assert!(expanded.is_absolute());
        assert!(expanded.ends_with("run/inboxctl.sock"));
        assert!(!expanded.to_string_lossy().contains('~'));
    }

    #[test]
    fn a_failed_response_carries_its_reason_and_a_done_one_does_not() {
        let failed = Response::failed("no such command");
        assert!(!failed.ok);
        assert_eq!(failed.error.as_deref(), Some("no such command"));

        let done = Response::done(serde_json::json!({"messages": 3}));
        assert!(done.ok);
        assert!(done.error.is_none());
        assert_eq!(done.result["messages"], 3);
    }

    #[test]
    fn a_request_without_arguments_still_reads() {
        let request: Request = serde_json::from_str(r#"{"command":"ping"}"#).expect("reads");
        assert_eq!(request.command, "ping");
        assert!(request.args.is_empty());
    }
}
