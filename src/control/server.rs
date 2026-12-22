//! The listening half of the control socket.
//!
//! One thread accepts connections; each connection gets a thread of its
//! own that reads requests, runs them, and writes an answer per request.
//! The pauses a script asks for are taken on that thread, so a demo that
//! types slowly costs the window nothing between keystrokes.

use std::error::Error;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;
use std::thread;

use crate::control::command::{self, Step};
use crate::control::{Dispatch, Envelope, Reply, Request, Response};

/// Only the account running the window may work it: the socket is a way
/// into the interface, and the interface reads mail.
const SOCKET_MODE: u32 = 0o600;

/// Starts listening at `path`, handing every action to `dispatch`.
///
/// The socket file is replaced if a previous run left one behind and
/// nothing is listening on it; a socket something *is* listening on is an
/// error, because that is a second window already holding the address.
pub fn serve(path: &Path, dispatch: Dispatch) -> Result<(), Box<dyn Error>> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    if path.exists() {
        if UnixStream::connect(path).is_ok() {
            return Err(format!("{} is already being listened on", path.display()).into());
        }
        fs::remove_file(path)?;
    }
    let listener = UnixListener::bind(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(SOCKET_MODE))?;

    let dispatch = Arc::new(dispatch);
    let owned: PathBuf = path.to_path_buf();
    thread::Builder::new()
        .name("control-socket".to_string())
        .spawn(move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let dispatch = Arc::clone(&dispatch);
                let name = owned.clone();
                let spawned = thread::Builder::new()
                    .name("control-connection".to_string())
                    .spawn(move || {
                        if let Err(error) = converse(stream, &dispatch) {
                            crate::debug_log!("{}", crate::labels::diagnostics::control_connection_ended(name.display(), &error));
                        }
                    });
                if spawned.is_err() {
                    crate::debug_log!("{}", crate::labels::diagnostics::cannot_answer_control_connection_no_thread());
                }
            }
        })?;
    Ok(())
}

/// Reads requests off one connection until it closes.
fn converse(stream: UnixStream, dispatch: &Dispatch) -> Result<(), Box<dyn Error>> {
    let reader = BufReader::new(stream.try_clone()?);
    let mut writer = stream;
    for line in reader.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let response = match serde_json::from_str::<Request>(&line) {
            Ok(request) => run(request, dispatch),
            Err(error) => Response::failed(format!("cannot read the request: {error}")),
        };
        writeln!(writer, "{}", serde_json::to_string(&response)?)?;
        writer.flush()?;
    }
    Ok(())
}

/// Runs one request to its end and reports what it produced.
pub fn run(request: Request, dispatch: &Dispatch) -> Response {
    let steps = match command::plan(&request.command, &request.args) {
        Ok(steps) => steps,
        Err(error) => return Response::failed(error),
    };
    let mut result = serde_json::Value::Null;
    for step in steps {
        match step {
            Step::Sleep(pause) => thread::sleep(pause),
            Step::Answer(value) => result = value,
            Step::Perform(action) => {
                let (sender, receiver) = mpsc::channel();
                if !dispatch(Envelope { action, reply: Reply(sender) }) {
                    return Response::failed("the window is no longer listening");
                }
                match receiver.recv() {
                    Ok(Ok(value)) => {
                        // A step that has nothing to say leaves the answer
                        // to the step that did, so `send-keys` reports the
                        // press it ended on instead of a run of nulls.
                        if !value.is_null() {
                            result = value;
                        }
                    }
                    Ok(Err(error)) => return Response::failed(error),
                    Err(_) => return Response::failed("the window dropped the request"),
                }
            }
        }
    }
    Response::done(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    use crate::control::Action;

    /// A stand-in window: records what it was asked and answers at once.
    fn recorder() -> (Dispatch, Arc<Mutex<Vec<String>>>) {
        let seen = Arc::new(Mutex::new(Vec::new()));
        let into = Arc::clone(&seen);
        let dispatch: Dispatch = Box::new(move |envelope: Envelope| {
            into.lock().expect("lock").push(format!("{:?}", envelope.action));
            match envelope.action {
                Action::Ping => envelope.reply.ok(serde_json::json!("pong")),
                _ => envelope.reply.done(),
            }
            true
        });
        (dispatch, seen)
    }

    fn request(command: &str, args: &[&str]) -> Request {
        Request {
            command: command.to_string(),
            args: args.iter().map(|arg| arg.to_string()).collect(),
        }
    }

    #[test]
    fn a_request_reports_what_its_last_speaking_step_produced() {
        let (dispatch, seen) = recorder();
        let response = run(request("ping", &[]), &dispatch);
        assert!(response.ok, "{response:?}");
        assert_eq!(response.result, serde_json::json!("pong"));
        assert_eq!(seen.lock().expect("lock").len(), 1);
    }

    #[test]
    fn a_command_the_window_refuses_ends_the_request_there() {
        let dispatch: Dispatch = Box::new(|envelope: Envelope| {
            envelope.reply.failed("the window has no message open");
            true
        });
        let response = run(request("status", &[]), &dispatch);
        assert!(!response.ok);
        assert_eq!(response.error.as_deref(), Some("the window has no message open"));
    }

    #[test]
    fn a_window_that_has_gone_is_reported_rather_than_waited_for() {
        let dispatch: Dispatch = Box::new(|_| false);
        let response = run(request("ping", &[]), &dispatch);
        assert!(!response.ok);
        assert!(response.error.expect("a reason").contains("no longer listening"));
    }

    #[test]
    fn a_reply_dropped_without_an_answer_does_not_hang_the_connection() {
        let dispatch: Dispatch = Box::new(|envelope: Envelope| {
            drop(envelope.reply);
            true
        });
        let response = run(request("ping", &[]), &dispatch);
        assert!(!response.ok);
        assert!(response.error.expect("a reason").contains("dropped"));
    }

    #[test]
    fn a_pause_is_taken_by_the_connection_and_not_asked_of_the_window() {
        let (dispatch, seen) = recorder();
        let started = Instant::now();
        let response = run(request("wait", &["80ms"]), &dispatch);
        assert!(response.ok);
        assert!(started.elapsed() >= Duration::from_millis(80));
        assert!(seen.lock().expect("lock").is_empty());
    }

    #[test]
    fn a_command_that_does_not_parse_never_reaches_the_window() {
        let (dispatch, seen) = recorder();
        let response = run(request("wait", &["whenever"]), &dispatch);
        assert!(!response.ok);
        assert!(seen.lock().expect("lock").is_empty());
    }
}
