//! The control socket end to end: a listener on a real Unix socket, a
//! client speaking to it over a real connection, and a stand-in window
//! answering from another thread.
//!
//! The window itself is not here, since it needs a display. Everything
//! between the shell line and `App` is.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use inboxctl::control::client::{self, Client};
use inboxctl::control::{Action, Dispatch, Envelope};

fn socket(name: &str) -> std::path::PathBuf {
    let path = std::env::temp_dir()
        .join(format!("inboxctl-control-{}-{name}.sock", std::process::id()));
    let _ = std::fs::remove_file(&path);
    path
}

/// A window that answers `ping` and records everything it was asked.
fn window() -> (Dispatch, Arc<Mutex<Vec<String>>>) {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let into = Arc::clone(&seen);
    let dispatch: Dispatch = Box::new(move |envelope: Envelope| {
        into.lock().expect("lock").push(format!("{:?}", envelope.action));
        match envelope.action {
            Action::Ping => envelope.reply.ok(serde_json::json!("pong")),
            Action::Status => envelope.reply.ok(serde_json::json!({ "rows": 7 })),
            Action::MailChanged => envelope.reply.done(),
            #[cfg(demo)]
            Action::Demo(_) => envelope.reply.done(),
        }
        true
    });
    (dispatch, seen)
}

#[test]
fn a_client_reaches_the_window_over_the_socket_and_reads_its_answer() {
    let path = socket("answers");
    let (dispatch, seen) = window();
    inboxctl::control::server::serve(&path, dispatch).expect("listens");

    let mut client = Client::connect(&path).expect("connects");
    let pong = client.send("ping", &[]).expect("answers");
    assert!(pong.ok, "{pong:?}");
    assert_eq!(pong.result, serde_json::json!("pong"));

    // One connection carries as many requests as the script has.
    let status = client.send("status", &[]).expect("answers");
    assert_eq!(status.result["rows"], 7);
    assert_eq!(seen.lock().expect("lock").len(), 2);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_command_the_build_does_not_have_is_refused_without_closing_the_connection() {
    let path = socket("refuses");
    let (dispatch, seen) = window();
    inboxctl::control::server::serve(&path, dispatch).expect("listens");

    let mut client = Client::connect(&path).expect("connects");
    let refused = client.send("fly", &[]).expect("answers");
    assert!(!refused.ok);
    assert!(refused.error.expect("a reason").contains("fly"));
    // Refusing one request leaves the connection usable for the next.
    assert!(client.send("ping", &[]).expect("answers").ok);
    assert_eq!(seen.lock().expect("lock").len(), 1);

    let _ = std::fs::remove_file(&path);
}

#[test]
fn waiting_for_a_start_returns_as_soon_as_the_window_answers() {
    let path = socket("waits");
    let (dispatch, _) = window();

    // The window comes up a moment after the wait begins, which is the
    // order a script that spawns it and calls straight away runs in.
    let started = path.clone();
    let opened = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(120));
        inboxctl::control::server::serve(&started, dispatch).expect("listens");
    });

    client::wait_for_start(&path, Duration::from_secs(10)).expect("the window answered");
    opened.join().expect("the listener started");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_socket_a_dead_run_left_behind_is_replaced_and_a_live_one_is_not() {
    let path = socket("stale");
    // A file where the socket goes, with nothing listening on it.
    std::fs::write(&path, b"").expect("leaves a stale file");

    let (dispatch, _) = window();
    inboxctl::control::server::serve(&path, dispatch).expect("replaces the stale socket");
    assert!(Client::connect(&path).is_ok());

    // A second window must not take the address out from under the first.
    let (second, _) = window();
    let taken = inboxctl::control::server::serve(&path, second);
    assert!(taken.is_err(), "a live socket was taken over");

    let _ = std::fs::remove_file(&path);
}

#[test]
fn a_script_pauses_without_holding_the_window() {
    let path = socket("pauses");
    let asked = Arc::new(AtomicUsize::new(0));
    let counted = Arc::clone(&asked);
    let dispatch: Dispatch = Box::new(move |envelope: Envelope| {
        counted.fetch_add(1, Ordering::Relaxed);
        envelope.reply.ok(serde_json::json!("pong"));
        true
    });
    inboxctl::control::server::serve(&path, dispatch).expect("listens");

    // One connection waits out a `wait`; another must be answered while it
    // does, which is what says the pause belongs to the connection and
    // never to the window.
    let waiting = path.clone();
    let held = std::thread::spawn(move || {
        Client::connect(&waiting)
            .expect("connects")
            .send("wait", &["400ms".to_string()])
            .expect("answers")
    });
    std::thread::sleep(Duration::from_millis(50));
    let answered = Client::connect(&path).expect("connects").send("ping", &[]).expect("answers");
    assert!(answered.ok);
    assert!(held.join().expect("the waiting request finished").ok);
    // The pause never reached the window.
    assert_eq!(asked.load(Ordering::Relaxed), 1);

    let _ = std::fs::remove_file(&path);
}

/// A typed line reaches the window as one run, and the window paces it.
///
/// Asking for one press at a time would put a round trip and a painted
/// frame between every two characters, and the frame is what a line then
/// plays at instead of the speed it was written at.
#[cfg(demo)]
#[test]
fn a_demo_build_types_a_line_as_one_run_of_presses() {
    let path = socket("types");
    let (dispatch, seen) = window();
    inboxctl::control::server::serve(&path, dispatch).expect("listens");

    let mut client = Client::connect(&path).expect("connects");
    let typed = client
        .send("type", &["hi there".to_string()])
        .expect("answers");
    assert!(typed.ok, "{typed:?}");
    let asked = seen.lock().expect("lock");
    assert_eq!(asked.len(), 1, "one line, one run: {asked:?}");
    // Every character of the line is in it.
    assert_eq!(
        asked[0].matches("KeySpec").count(),
        "hi there".chars().count(),
        "{:?}",
        asked[0]
    );

    drop(asked);
    let _ = std::fs::remove_file(&path);
}

#[cfg(not(demo))]
#[test]
fn a_release_build_refuses_to_work_the_window_and_names_the_build_that_would() {
    let path = socket("release");
    let (dispatch, seen) = window();
    inboxctl::control::server::serve(&path, dispatch).expect("listens");

    let mut client = Client::connect(&path).expect("connects");
    let refused = client.send("send_keys", &["m".to_string()]).expect("answers");
    assert!(!refused.ok);
    assert!(refused.error.expect("a reason").contains("demo"));
    assert!(seen.lock().expect("lock").is_empty());

    let _ = std::fs::remove_file(&path);
}
