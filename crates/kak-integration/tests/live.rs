//! Drives the real editor. Ignored by default: they need `kak` installed,
//! and each spends a moment starting one. Run them one at a time; several
//! sessions starting at once contend and time each other out.
//!
//!     cargo test -p kak-integration --test live -- --ignored --test-threads=1

use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

use kak_integration::{Caret, Client, Edit, Mode, Options, State};

/// A file in a scratch directory of its own, removed when dropped.
struct Scratch(PathBuf);

impl Scratch {
    fn new(test: &str, name: &str, text: &str) -> (Self, PathBuf) {
        let dir =
            std::env::temp_dir().join(format!("kak-integration-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join(name);
        std::fs::write(&file, text).expect("write");
        (Scratch(dir), file)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A started Kakoune, the states it reports, and word of its exit.
struct Session {
    client: Client,
    states: Receiver<State>,
    exited: Receiver<()>,
}

fn start(options: Options) -> Session {
    let (states_tx, states) = mpsc::channel();
    let (exited_tx, exited) = mpsc::channel();
    let client = options
        .start(
            move |state| {
                let _ = states_tx.send(state);
            },
            move || {
                let _ = exited_tx.send(());
            },
        )
        .expect("start kakoune");
    Session {
        client,
        states,
        exited,
    }
}

fn kak(path: &Path) -> Session {
    start(Options::new("kak", path).args(["-n"]))
}

impl Session {
    /// The last report once they stop coming for `quiet`.
    fn settle(&self, quiet: Duration) -> State {
        let deadline = Instant::now() + Duration::from_secs(8);
        let settled = Instant::now() + quiet;
        let mut last = None;
        while Instant::now() < deadline {
            match self.states.recv_timeout(Duration::from_millis(100)) {
                Ok(state) => last = Some(state),
                Err(_) if last.is_some() && Instant::now() > settled => break,
                Err(_) => {}
            }
        }
        last.expect("a report from kakoune")
    }

    fn keys(&self, keys: &[&str]) {
        for key in keys {
            self.client.keys(vec![key.to_string()]).expect("send");
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.client.stop();
    }
}

const SETTLE: Duration = Duration::from_millis(900);

#[test]
#[ignore]
fn a_write_before_stopping_keeps_what_was_typed() {
    let (_dir, file) = Scratch::new("close", "rules.txt", "ab\n");
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&["i", "X", "<esc>"]);
    thread::sleep(Duration::from_millis(400));
    session.client.write();
    drop(session);
    assert!(
        std::fs::read_to_string(&file)
            .expect("read")
            .starts_with("Xab")
    );
}

/// The closing write stands over the file, so it has to put back what was
/// already there and not an empty buffer.
#[test]
#[ignore]
fn writing_an_untouched_buffer_leaves_the_file_as_it_was() {
    let rules = "from:one -> tag one\nfrom:two -> tag two\nfrom:three -> tag three\n";
    let (_dir, file) = Scratch::new("intact", "rules", rules);
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&["<esc>"]);
    thread::sleep(Duration::from_millis(400));
    session.client.write();
    drop(session);
    assert_eq!(std::fs::read_to_string(&file).expect("read"), rules);
}

/// A write hook that presses keys has them typed into the buffer in insert
/// mode, so the write must be made from normal mode.
#[test]
#[ignore]
fn writing_from_insert_mode_writes_the_text_and_no_keys() {
    let (_dir, file) = Scratch::new("insert", "rules", "from:one -> tag one\n");
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&["i", "X"]);
    thread::sleep(Duration::from_millis(400));
    session.client.write();
    drop(session);
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        "Xfrom:one -> tag one\n"
    );
}

/// The `:` prompt comes off the client's status line: it is in no value
/// the session can be asked for.
#[test]
#[ignore]
fn the_prompt_reaches_the_status_line() {
    let (_dir, file) = Scratch::new("prompt", "rules.txt", "alpha\n");
    let session = kak(&file);
    let text = |state: &State| {
        state
            .status
            .iter()
            .map(|run| run.text.as_str())
            .collect::<String>()
    };
    assert_eq!(
        text(&session.settle(SETTLE)),
        "normal",
        "the mode stands when no prompt is up"
    );
    session.keys(&[":", "w"]);
    let prompting = session.settle(SETTLE);
    assert!(text(&prompting).starts_with(":w"), "{:?}", prompting.status);
    // A prompt titled after its command is a prompt all the same.
    session.keys(&["<esc>", "|", "s"]);
    let piping = session.settle(SETTLE);
    assert!(text(&piping).starts_with("pipe:s"), "{:?}", piping.status);
}

#[test]
#[ignore]
fn a_space_typed_into_the_prompt_is_reported_at_once() {
    let (_dir, file) = Scratch::new("space", "rules.txt", "alpha\n");
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&[":", "e", "c", "h", "o", " "]);
    let state = session.settle(SETTLE);
    let text: String = state.status.iter().map(|run| run.text.as_str()).collect();
    assert_eq!(text, ":echo ");
    assert_eq!(state.status_cursor, Some(6));
}

#[test]
#[ignore]
fn a_prompts_cursor_and_completions_stand_by_the_status_line() {
    let (_dir, file) = Scratch::new("completion", "rules.txt", "alpha\n");
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&[":", "e", "d", "i", "<left>"]);
    let state = session.settle(SETTLE);
    assert_eq!(state.status_cursor, Some(3), "{:?}", state.status);
    let menu: String = state
        .prompt_menu
        .iter()
        .map(|run| run.text.as_str())
        .collect();
    assert!(menu.contains("edit"), "{menu:?}");
    assert!(state.popup.is_empty(), "{:?}", state.popup);
}

#[test]
#[ignore]
fn quitting_the_editor_ends_it() {
    let (_dir, file) = Scratch::new("quit", "rules.txt", "alpha\n");
    let session = kak(&file);
    session.settle(SETTLE);
    session.keys(&[":", "q", "<ret>"]);
    session
        .exited
        .recv_timeout(Duration::from_secs(8))
        .expect("the editor ended");
    assert!(!session.client.alive());
}

/// Every report is a whole one: the buffer only grows while typing, so a
/// shorter report would be one caught mid-write.
#[test]
#[ignore]
fn no_report_is_ever_half_written() {
    let (_dir, file) = Scratch::new("whole", "message.md", "");
    let session = kak(&file);
    let typed = "the quick brown fox jumps over the lazy dog and runs away home";
    let keys: Vec<String> = std::iter::once("i".to_string())
        .chain(typed.chars().map(|c| {
            if c == ' ' {
                "<space>".to_string()
            } else {
                c.to_string()
            }
        }))
        .collect();
    // Faster than any hand.
    for key in keys {
        session.client.keys(vec![key]).expect("send");
        thread::sleep(Duration::from_millis(8));
    }
    let deadline = Instant::now() + Duration::from_secs(10);
    let settled = Instant::now() + Duration::from_millis(1500);
    let mut reports = Vec::new();
    while Instant::now() < deadline {
        match session.states.recv_timeout(Duration::from_millis(200)) {
            Ok(state) => reports.push(state),
            Err(_) if !reports.is_empty() && Instant::now() > settled => break,
            Err(_) => {}
        }
    }
    assert!(
        reports.len() > 5,
        "the typing produced reports: {}",
        reports.len()
    );
    let mut longest = 0;
    for report in &reports {
        assert!(!report.carets.is_empty(), "a report with no cursor in it");
        let width = report.lines.join("\n").chars().count();
        assert!(
            width >= longest,
            "the buffer went backwards, from {longest} to {width}: {:?}",
            report.lines
        );
        longest = width;
    }
    assert_eq!(reports.last().expect("a report").lines, vec![typed]);
}

#[test]
#[ignore]
fn pasted_text_reaches_the_buffer() {
    let (_dir, file) = Scratch::new("paste", "message.md", "alpha\n");
    let session = kak(&file);
    session.settle(SETTLE);
    // In normal mode the text goes in before the selection.
    session.client.paste("BETA");
    assert_eq!(session.settle(SETTLE).lines, vec!["BETAalpha"]);
    session.client.paste("it's");
    let again = session.settle(SETTLE);
    assert!(again.lines[0].contains("it's"), "{:?}", again.lines);
}

#[test]
#[ignore]
fn an_edit_reaches_the_buffer_and_the_file() {
    let (_dir, file) = Scratch::new("edit", "rules.txt", "color #aabbcc here\n");
    let session = kak(&file);
    session.settle(SETTLE);
    // "#aabbcc" is the seven bytes after "color ".
    session.client.edit(&Edit {
        row: 0,
        bytes: 6..13,
        text: "#112233".to_string(),
    });
    assert_eq!(session.settle(SETTLE).lines, vec!["color #112233 here"]);
    assert_eq!(
        std::fs::read_to_string(&file).expect("read"),
        "color #112233 here\n"
    );
}

#[test]
#[ignore]
fn what_is_being_searched_for_is_reported() {
    let (_dir, file) = Scratch::new("search", "rules.txt", "alpha beta\ngamma alpha\n");
    let session = kak(&file);
    assert_eq!(session.settle(SETTLE).search, "");
    for key in ["/", "a", "l", "p", "h", "a", "<ret>"] {
        session.keys(&[key]);
        thread::sleep(Duration::from_millis(12));
    }
    assert_eq!(session.settle(SETTLE).search, "alpha");
}

#[test]
#[ignore]
fn every_cursor_kakoune_has_is_reported() {
    let (_dir, file) = Scratch::new("cursors", "rules.txt", "alpha beta\ngamma delta\n");
    let session = kak(&file);
    assert_eq!(
        session.settle(SETTLE).lines,
        vec!["alpha beta", "gamma delta"]
    );
    // `w` takes the first word, `C` adds a cursor on the line below, and
    // `c` replaces what both of them hold.
    session.keys(&["w", "C", "c", "Z", "<esc>"]);
    let after = session.settle(SETTLE);
    assert_eq!(after.carets.len(), 2);
    assert!(
        after.lines.iter().all(|line| line.contains('Z')),
        "{:?}",
        after.lines
    );
}

/// A buffer is text, whatever it starts with. One that opened with `-`
/// once read as an option to the command reporting it.
#[test]
#[ignore]
fn a_buffer_that_reads_like_options_is_still_reported() {
    let (_dir, file) = Scratch::new("dash", "message.md", "- a=b c\\d e\\=f\nsecond\n");
    let session = kak(&file);
    assert_eq!(
        session.settle(SETTLE).lines,
        vec!["- a=b c\\d e\\=f", "second"]
    );
    // A click in insert mode, then typing: the typing lands where the
    // click put the cursor, and the editor is still inserting.
    session.keys(&["i"]);
    session.client.select(Caret::at(1, 3)).expect("select");
    session.keys(&["X"]);
    let typed = session.settle(SETTLE);
    assert_eq!(typed.lines[1], "secXond");
    assert_eq!(typed.mode, Mode::Insert);
}

#[test]
#[ignore]
fn the_mode_follows_the_editor() {
    let (_dir, file) = Scratch::new("mode", "rules.txt", "alpha\n");
    let session = kak(&file);
    assert_eq!(session.settle(SETTLE).mode, Mode::Normal);
    session.keys(&["i"]);
    assert_eq!(session.settle(SETTLE).mode, Mode::Insert);
    session.keys(&["<esc>"]);
    assert_eq!(session.settle(SETTLE).mode, Mode::Normal);
}

#[test]
#[ignore]
fn the_cursor_opens_on_the_place_given() {
    let (_dir, file) = Scratch::new("place", "message.md", "first\nzé second\nthird\n");
    // `é` is two bytes, so the fourth character starts at byte four.
    let session = start(Options::new("kak", &file).args(["-n"]).place(Some((1, 4))));
    assert_eq!(session.settle(SETTLE).carets[0].head, (1, 3));
}

#[test]
#[ignore]
fn the_first_report_arrives_quickly() {
    let (_dir, file) = Scratch::new("startup", "rules.txt", "alpha\n");
    let started = Instant::now();
    let session = kak(&file);
    let first = session
        .states
        .recv_timeout(Duration::from_secs(5))
        .expect("a report");
    let elapsed = started.elapsed();
    assert_eq!(first.lines, vec!["alpha"]);
    assert!(elapsed < Duration::from_secs(1), "{elapsed:?}");
}
