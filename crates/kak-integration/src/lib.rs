//! Kakoune, run headless behind a program's own editing pane.
//!
//! Kakoune runs as one process with its JSON client attached, and
//! everything passes through that client's pipes. Keys, pastes and sizes go
//! in as JSON requests. A command goes in as keys: a key the setup maps opens
//! a prompt, and the command is typed into it. The buffer, the cursors, the
//! search and the mode come out as `ui_options` entries the setup's hooks set,
//! which Kakoune forwards as `set_ui_options`. Refresh boundaries, the status
//! line, the menu and the info box come out as the client's own messages.
//!
//! The program owns the drawing and the keyboard; Kakoune owns the text, the
//! cursors, undo, registers, search and its own configuration. Each refresh
//! hands the program a whole [`State`] to draw.
//!
//! ```no_run
//! let client = kak_integration::Options::new("kak", "/tmp/notes.txt")
//!     .name("notes")
//!     .start(|state| println!("{:?}", state.lines), || println!("gone"))
//!     .expect("kakoune starts");
//! client.keys(vec!["i".into(), "x".into(), "<esc>".into()]).expect("running");
//! client.write();
//! ```

use std::error::Error;
use std::ffi::OsString;
use std::io::{BufReader, Write};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

mod process;
mod protocol;

use protocol::{ACK_OPTION, Report};

/// One cursor and the text it has selected, in buffer coordinates:
/// 0-based line, 0-based character column. `anchor == head` is a bare
/// cursor. `head` is the cell the cursor is drawn on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Caret {
    pub anchor: (usize, usize),
    pub head: (usize, usize),
}

impl Caret {
    pub fn at(row: usize, col: usize) -> Self {
        Caret {
            anchor: (row, col),
            head: (row, col),
        }
    }

    /// The selected span as (start, end), in reading order. `None` when
    /// the caret has selected nothing.
    pub fn span(&self) -> Option<((usize, usize), (usize, usize))> {
        match self.anchor.cmp(&self.head) {
            std::cmp::Ordering::Less => Some((self.anchor, self.head)),
            std::cmp::Ordering::Equal => None,
            std::cmp::Ordering::Greater => Some((self.head, self.anchor)),
        }
    }
}

/// One run of the status line, the menu or the info box: text, and whether
/// Kakoune drew it bold. Kakoune writes the key of a hint bold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusRun {
    pub text: String,
    pub bold: bool,
}

impl StatusRun {
    pub fn plain(text: impl Into<String>) -> Self {
        StatusRun {
            text: text.into(),
            bold: false,
        }
    }
}

/// A replacement of a stretch of one line, made by Kakoune in its buffer
/// and written to the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// 0-based line, and the byte range on it the text replaces.
    pub row: usize,
    pub bytes: Range<usize>,
    pub text: String,
}

/// The editor's mode, as much of it as anything outside the editor needs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Keys are commands.
    #[default]
    Normal,
    /// Keys are text: insert mode, a prompt, a menu.
    Insert,
}

/// What the pane draws, as of one refresh. Every field is whole.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct State {
    pub lines: Vec<String>,
    /// Never empty: a window always has a selection in it. Sorted in
    /// reading order.
    pub carets: Vec<Caret>,
    /// The status line: the mode's name, or the prompt or message Kakoune
    /// puts there, in the weights it drew them.
    pub status: Vec<StatusRun>,
    /// The character column in `status` the prompt's cursor stands on,
    /// while a prompt is open. It can stand one past the last character.
    pub status_cursor: Option<usize>,
    /// The completion menu and the info box that belong to the buffer's
    /// cursor, `\n`-separated. They float over the text: a menu that took
    /// rows from the window would scroll the buffer under the cursor each
    /// time it opened.
    pub popup: Vec<StatusRun>,
    /// The completion menu of the prompt, `\n`-separated. It belongs at
    /// the prompt's cursor, over the status line.
    pub prompt_menu: Vec<StatusRun>,
    /// The info box Kakoune puts by the status line: a command's help
    /// while its prompt is open, and the hints for a key that waits for
    /// another. `\n`-separated.
    pub prompt_info: Vec<StatusRun>,
    pub mode: Mode,
    /// The search register, as Kakoune would write the pattern. Empty for
    /// none.
    pub search: String,
}

/// How long [`Client::write`] waits for Kakoune to answer.
pub const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// Adjusts the command before it is spawned.
type Configure = Box<dyn FnOnce(&mut Command)>;

/// How Kakoune is started.
pub struct Options {
    program: OsString,
    args: Vec<String>,
    path: PathBuf,
    place: Option<(usize, usize)>,
    name: String,
    configure: Option<Configure>,
}

impl Options {
    /// Kakoune as `program` (a bare name is looked up on `PATH`), on `path`.
    /// The file should exist: Kakoune opens a path that does not, and would
    /// then own where it is created.
    pub fn new(program: impl Into<OsString>, path: impl AsRef<Path>) -> Self {
        Options {
            program: program.into(),
            args: Vec::new(),
            path: path.as_ref().to_path_buf(),
            place: None,
            name: "kakintegration".to_string(),
            configure: None,
        }
    }

    /// The reader's own arguments. Their `-e` runs after the setup;
    /// Kakoune keeps only one `-e`, and the setup needs it.
    pub fn args<S: AsRef<str>>(mut self, args: impl IntoIterator<Item = S>) -> Self {
        self.args = args
            .into_iter()
            .map(|arg| arg.as_ref().to_string())
            .collect();
        self
    }

    /// The 0-based line and byte column the cursor opens on. A place the
    /// buffer cannot hold leaves the cursor at the start.
    pub fn place(mut self, place: Option<(usize, usize)>) -> Self {
        self.place = place;
        self
    }

    /// The prefix of the options, commands and hook group the setup
    /// declares in Kakoune. ASCII letters and digits only: Kakoune refuses
    /// `_` in a hook group and `-` in an option.
    pub fn name(mut self, name: impl Into<String>) -> Self {
        self.name = name.into();
        self
    }

    /// Adjusts the command before it is spawned, for its environment or
    /// working directory.
    pub fn configure(mut self, configure: impl FnOnce(&mut Command) + 'static) -> Self {
        self.configure = Some(Box::new(configure));
        self
    }

    /// Starts Kakoune. `on_state` runs on the reading thread after every
    /// refresh that changed what is drawn; `on_exit` runs once, when the
    /// process has ended.
    pub fn start(
        self,
        on_state: impl FnMut(State) + Send + 'static,
        on_exit: impl FnOnce() + Send + 'static,
    ) -> Result<Client, Box<dyn Error>> {
        start(self, on_state, on_exit)
    }
}

/// What goes down the one queue keys and clicks share, so a click lands
/// between the presses it was made between.
enum Input {
    Keys(Vec<String>),
    Select(Caret),
}

/// The editor is gone and takes nothing more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

impl std::fmt::Display for Gone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the editor has ended")
    }
}

impl Error for Gone {}

/// The report and the signal that it changed, for a caller waiting on an
/// acknowledgement.
type Shared = Arc<(Mutex<Report>, Condvar)>;

/// The client's input, shared by everything that writes to it.
type Stdin = Arc<Mutex<std::process::ChildStdin>>;

/// A running Kakoune. Clones share it. Dropping the last clone ends the
/// process without writing the buffer; call [`Client::write`] first to keep
/// the edits.
#[derive(Clone)]
pub struct Client(Arc<Inner>);

struct Inner {
    name: String,
    stdin: Stdin,
    report: Shared,
    input: Sender<Input>,
    sent: AtomicU64,
    alive: Arc<AtomicBool>,
    stop: Mutex<Option<Sender<()>>>,
}

impl Client {
    /// Sends keys in Kakoune's notation: `w`, `<esc>`, `<c-a>`, `<space>`.
    pub fn keys(&self, keys: Vec<String>) -> Result<(), Gone> {
        self.0.input.send(Input::Keys(keys)).map_err(|_| Gone)
    }

    /// Selects from `caret.anchor` to `caret.head`, given as 0-based lines
    /// and byte columns, as a click would.
    pub fn select(&self, caret: Caret) -> Result<(), Gone> {
        self.0.input.send(Input::Select(caret)).map_err(|_| Gone)
    }

    /// The window Kakoune lays the buffer out in, in cells.
    pub fn resize(&self, rows: usize, columns: usize) {
        self.request(
            serde_json::json!({"jsonrpc":"2.0","method":"resize","params":[rows,columns]}),
        );
    }

    /// Kakoune's own paste, one undo step: in normal mode before each
    /// selection, in insert mode and in a prompt where the cursor is.
    pub fn paste(&self, text: &str) {
        self.request(serde_json::json!({"jsonrpc":"2.0","method":"paste","params":[text]}));
    }

    /// Makes `edit` in the buffer and writes the file.
    pub fn edit(&self, edit: &Edit) {
        let _ = self.run(&protocol::edit_command(edit, &self.0.name));
    }

    /// Writes the buffer to its file, and returns once Kakoune has, or
    /// after [`COMMAND_TIMEOUT`].
    pub fn write(&self) {
        let inner = &self.0;
        let sent = inner.sent.fetch_add(1, Ordering::Relaxed) + 1;
        let command = format!(
            "try %{{ write -force }}; set-option -add window ui_options {}={sent}",
            option(&inner.name, ACK_OPTION)
        );
        if self.run(&command).is_err() {
            return;
        }
        let (report, changed) = &*inner.report;
        let deadline = Instant::now() + COMMAND_TIMEOUT;
        let mut report = report.lock().expect("the report");
        while report.acknowledged < sent {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return;
            }
            report = changed.wait_timeout(report, left).expect("the report").0;
        }
    }

    /// Ends the process. The buffer is not written.
    pub fn stop(&self) {
        if let Some(stop) = self.0.stop.lock().expect("the stop").take() {
            let _ = stop.send(());
        }
    }

    /// Whether the process still runs.
    pub fn alive(&self) -> bool {
        self.0.alive.load(Ordering::Relaxed)
    }

    fn request(&self, message: serde_json::Value) {
        let mut stdin = self.0.stdin.lock().expect("client stdin");
        let _ = writeln!(stdin, "{message}");
        let _ = stdin.flush();
    }

    fn run(&self, command: &str) -> std::io::Result<()> {
        protocol::run(&self.0.stdin, &self.0.report, command)
    }
}

/// `name_key`: an option the setup declares under the client's name.
fn option(name: &str, key: &str) -> String {
    format!("{name}_{key}")
}

fn start(
    options: Options,
    mut on_state: impl FnMut(State) + Send + 'static,
    on_exit: impl FnOnce() + Send + 'static,
) -> Result<Client, Box<dyn Error>> {
    let Options {
        program,
        args,
        path,
        place,
        name,
        configure,
    } = options;
    if name.is_empty() || !name.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(format!("{name:?} is not a name Kakoune can declare options under").into());
    }
    let (args, their_init) = protocol::split_client_init(&args);
    let mut command = Command::new(program);
    if let Some(configure) = configure {
        configure(&mut command);
    }
    let (child, mut stdin, stdout) = process::spawn_piped(
        command
            .args(["-ui", "json"])
            .args(&args)
            .args([
                "-e",
                &protocol::client_init(&name, place, their_init.as_deref()),
            ])
            .arg(&path),
    )?;
    // A window has to have a size before Kakoune will lay a buffer out in
    // it. The numbers only have to be big enough that a page motion means
    // something; the program's first resize replaces them.
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"resize","params":[80,200]}}"#
    )?;
    stdin.flush()?;

    let report: Shared = Arc::new((Mutex::new(Report::new(&name)), Condvar::new()));
    let stdin: Stdin = Arc::new(Mutex::new(stdin));
    let alive = Arc::new(AtomicBool::new(true));

    let reading = report.clone();
    thread::Builder::new()
        .name("kak-ui".to_string())
        .spawn(move || {
            let (report, changed) = &*reading;
            let mut reader = BufReader::new(stdout);
            let mut raw = Vec::new();
            let mut last = None;
            while let Some(line) = protocol::read_ui_line(&mut reader, &mut raw) {
                let mut report = report.lock().expect("the report");
                if let Some((prompt, cursor)) = protocol::prompt_of(&line) {
                    report.prompt = prompt;
                    report.prompt_cursor = cursor;
                }
                let Ok(message) = serde_json::from_str::<serde_json::Value>(&line) else {
                    continue;
                };
                report.apply_ui(&message);
                changed.notify_all();
                if message["method"] == "refresh"
                    && let Some(state) = report.state()
                    && last.as_ref() != Some(&state)
                {
                    last = Some(state.clone());
                    drop(report);
                    on_state(state);
                }
            }
        })?;

    let (input, queue) = mpsc::channel::<Input>();
    let keys_stdin = stdin.clone();
    let keys_report = report.clone();
    let keys_name = name.clone();
    thread::Builder::new()
        .name("kak-keys".to_string())
        .spawn(move || {
            for input in queue {
                let written = match input {
                    Input::Keys(keys) => {
                        protocol::write_keys(&mut *keys_stdin.lock().expect("client stdin"), &keys)
                    }
                    Input::Select(caret) => {
                        let command = format!(
                            "select {}.{},{}.{}; {keys_name}-report",
                            caret.anchor.0 + 1,
                            caret.anchor.1 + 1,
                            caret.head.0 + 1,
                            caret.head.1 + 1,
                        );
                        protocol::run(&keys_stdin, &keys_report, &command)
                    }
                };
                // Only a client that has gone refuses a write.
                if written.is_err() {
                    return;
                }
            }
        })?;

    let stop = process::watch_exit("kak-exit", child, alive.clone(), on_exit)?;

    Ok(Client(Arc::new(Inner {
        name,
        stdin,
        report,
        input,
        sent: AtomicU64::new(0),
        alive,
        stop: Mutex::new(Some(stop)),
    })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_kakoune_cannot_declare_an_option_under_is_refused() {
        for name in ["", "my-app", "my_app", "a b", "x%"] {
            let started = Options::new("kak", "/nonexistent")
                .name(name)
                .start(|_| {}, || {});
            assert!(started.is_err(), "{name:?}");
        }
    }

    #[test]
    fn a_program_that_cannot_be_found_is_an_error() {
        let started = Options::new("/nonexistent/kak", "/nonexistent").start(|_| {}, || {});
        assert!(started.is_err());
    }

    #[test]
    fn a_caret_spans_its_selection_in_reading_order() {
        assert_eq!(Caret::at(1, 2).span(), None);
        let backwards = Caret {
            anchor: (2, 0),
            head: (1, 4),
        };
        assert_eq!(backwards.span(), Some(((1, 4), (2, 0))));
    }
}
