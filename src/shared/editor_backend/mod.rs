//! Editors that run as a child process and draw in the program's pane.
//!
//! The `editor` key's `kakoune` and `nvim` values put a headless instance
//! of that editor behind the editing pane. The program forwards every key to
//! it and draws what it reports back; the child owns the text, the cursors,
//! undo, registers, search and its own configuration. Nothing of the
//! built-in editor's editing runs in this mode.
//!
//! Saving and closing are the child's too, and are seen as effects rather
//! than keys: `:w` writes the file, which the pane parses and applies, and
//! `:q` ends the process, which closes the pane.
//!
//! Removing this directory and the `external-editors` feature leaves the
//! built-in editor and nothing else to clean up.

use std::error::Error;
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

use super::editor_command::{EditorChoice, EditorCommand};
use super::keys::KeyPress;

pub mod kakoune;
pub mod keys;
pub mod neovim;
pub mod rpc;
pub mod view;

pub use super::text_edit::{Caret, PendingEdit, Selection, StatusRun};

/// Applies an edit the pane made to the child's buffer, then writes the file.
pub type EditHook = Box<dyn Fn(&PendingEdit) + Send + Sync>;
/// Puts clipboard text into the child's buffer.
pub type PasteHook = Box<dyn Fn(&str, Mode) + Send + Sync>;

/// What the pane draws: the child's buffer, its cursors, and the line it
/// puts under them. Every field is replaced wholesale on each report.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BackendState {
    pub lines: Vec<String>,
    pub carets: Vec<Caret>,
    pub selections: Option<Vec<Selection>>,
    /// The editor's status line: Kakoune's mode and Neovim's command line
    /// or message, drawn under the text so a `:` prompt is visible. It
    /// comes in runs so the weights the editor drew survive; Kakoune
    /// writes the key of a hint bold.
    pub status: Vec<StatusRun>,
    /// The character column in `status` the prompt's cursor stands on,
    /// while the editor has a prompt open. It can stand one past the end.
    pub status_cursor: Option<usize>,
    /// The completion menu and the info box that goes with it. They float
    /// over the text instead of joining `status`: a menu that took rows
    /// from the text area would shrink the window the child lays the
    /// buffer out in, and the buffer would scroll under the cursor every
    /// time the menu opened or closed.
    pub popup: Vec<StatusRun>,
    /// The completion menu of the prompt, drawn at the prompt's cursor
    /// over the status line rather than at the buffer's cursor.
    pub prompt_menu: Vec<StatusRun>,
    /// The info box the editor puts by its status line: a command's help,
    /// or the hints for a key that waits for another.
    pub prompt_info: Vec<StatusRun>,
    /// What the editor is doing with the keys, which decides whether a
    /// press belongs to the editor or to the form around it.
    pub mode: Mode,
    /// What the editor is searching for, as it would write the pattern.
    /// The editor highlights its own matches on a screen it draws; the
    /// pane draws this one, so it marks them itself. Empty for none.
    pub search: String,
}

/// Which way Ctrl-N or Ctrl-P walks the form around the editor: `Some(1)`
/// is the next field, `Some(-1)` the one before. In normal mode nothing
/// is being typed, so the two keys that walk lines walk fields instead,
/// the way Tab does. In insert mode they are the editor's, and `None`
/// leaves them to it.
pub fn field_step(press: &KeyPress, mode: Mode) -> Option<i64> {
    let ctrl = press.ctrl && !press.cmd && !press.alt && !press.shift;
    if mode != Mode::Normal || !ctrl {
        return None;
    }
    if press.key_is('n') {
        Some(1)
    } else if press.key_is('p') {
        Some(-1)
    } else {
        None
    }
}

/// The editor's mode, as much of it as anything outside the editor needs.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Mode {
    /// Keys are commands. Tab, Ctrl-N and Ctrl-P belong to the form around
    /// the editor here: nothing is being typed, so nothing is owed the key.
    #[default]
    Normal,
    /// Keys are text. Every one of them is the editor's.
    Insert,
}

/// Which editor is behind the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Kakoune,
    Neovim,
}

impl BackendState {
    /// The status line as one string, with the weights dropped.
    #[cfg(test)]
    pub fn status_text(&self) -> String {
        self.status.iter().map(|run| run.text.as_str()).collect()
    }
}

impl Kind {
    /// The editor the `editor` key names, with the command line that
    /// named it, or `None` for a value that asks for no child process.
    pub fn of(choice: &EditorChoice) -> Option<(Self, EditorCommand)> {
        match choice {
            EditorChoice::Kakoune(command) => Some((Kind::Kakoune, command.clone())),
            EditorChoice::Neovim(command) => Some((Kind::Neovim, command.clone())),
            EditorChoice::Builtin | EditorChoice::Emacs | EditorChoice::External(_) => None,
        }
    }

    /// What the pane's header shows in place of the built-in save key.
    pub fn save_hint(self) -> &'static str {
        ":w"
    }

    /// What this editor's keys are, for the things the pane asks of both.
    fn dialect(self) -> &'static Dialect {
        match self {
            Kind::Kakoune => &kakoune::DIALECT,
            Kind::Neovim => &neovim::DIALECT,
        }
    }

    #[cfg(test)]
    pub fn name(self) -> &'static str {
        match self {
            Kind::Kakoune => "kakoune",
            Kind::Neovim => "neovim",
        }
    }
}

/// What differs between the editors in what the pane sends on its own
/// account: how keys are spelled, and the keys that do what the window's
/// Command chords ask for. Each editor's is beside its backend.
pub struct Dialect {
    pub notation: &'static keys::Notation,
    /// Selects the whole buffer, from whatever mode the editor is in.
    pub select_all: &'static [&'static str],
    pub undo: &'static [&'static str],
    pub redo: &'static [&'static str],
    /// Writes the file.
    pub save: &'static [&'static str],
    /// Whether the editor has a notation for a chord held with Command,
    /// so one the window does not take itself can be mapped in its
    /// configuration.
    pub command_chords: bool,
}

#[derive(Debug)]
pub enum Input {
    Keys(Vec<String>),
    Select(Caret),
}

/// Takes keys, already written in the editor's notation, to the child.
#[derive(Clone)]
pub struct KeySender(Arc<dyn Fn(Vec<String>) -> Result<(), Gone> + Send + Sync>);
impl KeySender {
    pub fn new(send: impl Fn(Vec<String>) -> Result<(), Gone> + Send + Sync + 'static) -> Self {
        KeySender(Arc::new(send))
    }

    /// Keys as [`Input::Keys`] on a backend's own queue.
    pub fn queue(input: Sender<Input>) -> Self {
        KeySender::new(move |keys| input.send(Input::Keys(keys)).map_err(|_| Gone))
    }

    pub fn send(&self, keys: Vec<String>) -> Result<(), Gone> {
        (self.0)(keys)
    }
}

/// The child is gone and takes no more keys.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Gone;

/// The pieces a backend's threads hand back: keys go down `keys`, reports
/// come up `states`, and `alive` goes false when the child is gone.
pub struct Channels {
    pub resize: Option<Box<dyn Fn(usize, usize) + Send + Sync>>,
    pub select: Option<Box<dyn Fn(Caret) + Send + Sync>>,
    pub keys: KeySender,
    pub states: Receiver<BackendState>,
    #[allow(dead_code)] // Read by the tests that watch a child end.
    pub alive: Arc<AtomicBool>,
    /// Ends the child when the pane closes without the editor being asked
    /// to quit. `None` where dropping the pipes is enough, which is the
    /// case for a child that owns no session of its own.
    pub stop: Option<Box<dyn FnOnce() + Send>>,
    /// Replaces a stretch of one line, and writes the file. The pane's
    /// own panels edit through this: the buffer is the child's, and a
    /// change the child does not know about lasts until its next report.
    pub edit: Option<EditHook>,
    /// Puts text from the system clipboard into the buffer. The editors
    /// have their own paste, over their own registers, and neither has a
    /// notation for the Command chord that asks for this one.
    pub paste: Option<PasteHook>,
    /// Writes the buffer to its file and returns once the child has done
    /// it. The pane closes by killing the child, so a write asked for
    /// with keys would be a race the keys lose; this one is a command,
    /// and waiting for it is what keeps the edits.
    pub write: Option<Box<dyn Fn() + Send + Sync>>,
}

impl Drop for Channels {
    /// The pane can close over a buffer the reader never wrote: closing
    /// it ends the child. The file is brought up to date first,
    /// so closing costs no edits.
    fn drop(&mut self) {
        if let Some(write) = self.write.take() {
            write();
        }
        if let Some(stop) = self.stop.take() {
            stop();
        }
    }
}

/// Called from a backend thread when a new report is ready, so the event
/// loop wakes and draws it. It carries no data: the report is on the
/// channel, and the wake only says to look.
pub type Wake = Arc<dyn Fn() + Send + Sync>;

/// A running child editor.
pub struct Backend {
    kind: Kind,
    channels: Channels,
    state: BackendState,
    /// Set once the child has exited, so the pane closes on the frame that
    /// notices, and no further key is sent to it.
    finished: bool,
    dimensions: std::cell::Cell<(usize, usize)>,
}

impl Backend {
    /// Starts the editor on `path`. The file must already exist: both
    /// editors open a path that does not, and would then own where it is
    /// created. `place` is a line and character column the cursor opens
    /// on, where an earlier visit left it.
    pub fn start(
        kind: Kind,
        command: &EditorCommand,
        path: &std::path::Path,
        place: Option<(usize, usize)>,
        wake: Wake,
    ) -> Result<Self, Box<dyn Error>> {
        let place = place.map(|place| {
            byte_place(&std::fs::read_to_string(path).unwrap_or_default(), place)
        });
        let channels = match kind {
            Kind::Kakoune => kakoune::start(command, path, place, wake)?,
            Kind::Neovim => neovim::start(command, path, place, wake)?,
        };
        Ok(Backend {
            kind,
            channels,
            state: BackendState::default(),
            finished: false,
            dimensions: std::cell::Cell::new((0, 0)),
        })
    }

    /// What the editor is doing with the keys it is given.
    pub fn mode(&self) -> Mode {
        self.state.mode
    }

    /// Forwards one press. A press the editor has no notation for is
    /// dropped; a dead channel means the child is gone, which the next
    /// [`Backend::poll`] reports.
    pub fn send(&self, press: &KeyPress) {
        let dialect = self.kind.dialect();
        if press.cmd && press.key_is('a') {
            self.send_keys(dialect.select_all);
            return;
        }
        if press.cmd && press.key_is('z') {
            self.send_keys(if press.shift { dialect.redo } else { dialect.undo });
            return;
        }
        if press.cmd && press.key_is('s') {
            self.save();
            return;
        }
        if !press.cmd
            && !press.ctrl
            && !press.alt
            && press.text.is_some_and(|text| text.chars().count() > 1)
        {
            self.type_text(press.text.unwrap());
            return;
        }
        if press.cmd && dialect.command_chords {
            let text = match press.key {
                winit::keyboard::Key::Character(text) => Some(text.as_str()),
                _ => press.text,
            };
            let chord = KeyPress {
                key: press.key,
                key_unmodified: press.key_unmodified.clone(),
                text,
                cmd: false,
                shift: press.shift,
                ctrl: press.ctrl,
                alt: press.alt,
            };
            if let Some(stroke) = keys::Stroke::from_press(&chord) {
                let key = stroke.written(dialect.notation);
                let key = key
                    .strip_prefix('<')
                    .and_then(|s| s.strip_suffix('>'))
                    .unwrap_or(&key);
                let _ = self.channels.keys.send(vec![format!("<D-{key}>")]);
            }
            return;
        }
        let Some(stroke) = keys::Stroke::from_press(press) else {
            return;
        };
        let _ = self.channels.keys.send(vec![stroke.written(dialect.notation)]);
    }

    pub fn selected_text(&self) -> String {
        if let Some(spans) = &self.state.selections {
            let text = self.state.lines.join("\n");
            let offset = |(row, col): (usize, usize)| {
                let prefix: usize = self
                    .state
                    .lines
                    .iter()
                    .take(row)
                    .map(|line| line.len() + 1)
                    .sum();
                let byte = self.state.lines.get(row).map_or(0, |line| byte_column(line, col));
                (prefix + byte).min(text.len())
            };
            return spans
                .iter()
                .map(|&(from, to)| text[offset(from)..offset(to)].to_string())
                .collect::<Vec<_>>()
                .join("\n");
        }

        self.state
            .carets
            .iter()
            .map(|caret| {
                let (from, to) = if caret.anchor <= caret.head {
                    (caret.anchor, caret.head)
                } else {
                    (caret.head, caret.anchor)
                };
                let mut selected = Vec::new();
                for row in from.0..=to.0.min(self.state.lines.len().saturating_sub(1)) {
                    let Some(line) = self.state.lines.get(row) else {
                        continue;
                    };
                    let start = if row == from.0 { from.1 } else { 0 };
                    let end = if row == to.0 {
                        to.1 + usize::from(caret.head >= caret.anchor)
                    } else {
                        line.chars().count()
                    };
                    selected.push(
                        line.chars()
                            .skip(start)
                            .take(end.saturating_sub(start))
                            .collect::<String>(),
                    );
                }
                selected.join("\n")
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub fn save(&self) {
        self.send_keys(self.kind.dialect().save);
    }
    
    /// Sends keys already written in the editor's notation.
    fn send_keys(&self, keys: &[&str]) {
        let _ = self.channels.keys.send(keys.iter().map(|key| key.to_string()).collect());
    }

    pub fn type_text(&self, text: &str) {
        let notation = self.kind.dialect().notation;
        let keys = text
            .chars()
            .map(|c| {
                keys::Stroke { key: keys::StrokeKey::Char(c), ctrl: false, alt: false, shift: false }
                    .written(notation)
            })
            .collect();
        let _ = self.channels.keys.send(keys);
    }

    pub fn resize(&self, rows: usize, columns: usize) {
        let size = (rows.max(2), columns.max(10));
        if self.dimensions.replace(size) != size
            && let Some(resize) = &self.channels.resize {
                resize(size.0, size.1);
            }
    }

    pub fn select(&self, caret: Caret) {
        let bytes = |(row, col): (usize, usize)| {
            let row = row.min(self.state.lines.len().saturating_sub(1));
            let byte = self.state.lines.get(row).map_or(0, |line| byte_column(line, col));
            (row, byte)
        };
        if let Some(select) = &self.channels.select {
            select(Caret {
                anchor: bytes(caret.anchor),
                head: bytes(caret.head),
            });
        }
    }

    /// Puts the clipboard's text where the cursor is, as the editor's own
    /// paste would. Does nothing where the editor could not be told how.
    pub fn paste(&self, text: &str) {
        if let Some(paste) = &self.channels.paste {
            paste(text, self.state.mode);
        }
    }

    /// Makes an edit a panel over the pane asked for, and saves the file
    /// so what it changed is in effect. Does nothing where the editor
    /// could not be told how.
    pub fn edit(&self, edit: &PendingEdit) {
        if let Some(make) = &self.channels.edit {
            make(edit);
        }
    }

    /// Takes every report waiting and keeps the last. True when the pane
    /// has something new to draw.
    pub fn poll(&mut self) -> bool {
        let mut changed = false;
        loop {
            match self.channels.states.try_recv() {
                Ok(state) => {
                    // A report identical to the one on screen is a hook
                    // firing on an idle that changed nothing; drawing it
                    // again would cost a frame for no difference.
                    if state != self.state {
                        self.state = state;
                        changed = true;
                    }
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.finished = true;
                    break;
                }
            }
        }

        changed
    }

    /// The child has exited: `:q`, or a crash. Either way the pane closes.
    pub fn finished(&self) -> bool {
        self.finished
    }

    pub fn state(&self) -> &BackendState {
        &self.state
    }
}

/// A line and character column as a line and byte column inside `text`,
/// which is what both editors place a cursor by. Text that has shrunk
/// since the place was taken pulls it back onto what is there.
fn byte_place(text: &str, (row, col): (usize, usize)) -> (usize, usize) {
    let lines: Vec<&str> = text.lines().collect();
    let row = row.min(lines.len().saturating_sub(1));
    let line = lines.get(row).copied().unwrap_or("");
    (row, byte_column(line, col))
}

/// The byte a character column starts at. A column past the line gives
/// the line's end.
fn byte_column(line: &str, col: usize) -> usize {
    line.char_indices().nth(col).map_or(line.len(), |(at, _)| at)
}

/// The character column a byte offset falls in. An offset inside a
/// character, or past the line, gives the nearest boundary.
fn char_column(line: &str, byte: usize) -> usize {
    if byte >= line.len() {
        return line.chars().count();
    }
    line.char_indices().take_while(|(at, _)| *at < byte).count()
}

/// The position one character to the right, wrapping to the next line's
/// start at the end of a line.
fn step_right(position: (usize, usize), lines: &[String]) -> (usize, usize) {
    let (row, col) = position;
    let width = lines.get(row).map_or(0, |line| line.chars().count());
    if col < width {
        (row, col + 1)
    } else if row + 1 < lines.len() {
        (row + 1, 0)
    } else {
        position
    }
}

/// How long to wait for a command sent to the child to answer.
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);

/// How often the thread watching the child looks whether it has ended.
const EXIT_POLL: Duration = Duration::from_millis(100);

/// Starts the child with its input and output piped and its errors
/// dropped, and hands back the two pipes.
fn spawn_piped(
    command: &mut Command,
) -> Result<(Child, std::process::ChildStdin, std::process::ChildStdout), Box<dyn Error>> {
    let mut child = Child(
        command.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?,
    );
    let stdin = child.stdin.take().ok_or("the editor has no stdin")?;
    let stdout = child.stdout.take().ok_or("the editor has no stdout")?;
    Ok((child, stdin, stdout))
}

/// Watches the child on a thread of its own, named `name`. When the child
/// ends — by itself, or killed because the sender handed back was used or
/// dropped — `alive` goes false and the event loop is woken to see it.
fn watch_exit(
    name: &str,
    mut child: Child,
    alive: Arc<AtomicBool>,
    wake: Wake,
) -> std::io::Result<Sender<()>> {
    let (stop_tx, stop_rx) = std::sync::mpsc::channel();
    std::thread::Builder::new().name(name.to_string()).spawn(move || {
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if !matches!(stop_rx.recv_timeout(EXIT_POLL), Err(RecvTimeoutError::Timeout)) {
                let _ = child.kill();
                break;
            }
        }
        let _ = child.wait();
        alive.store(false, Ordering::Relaxed);
        wake();
    })?;
    Ok(stop_tx)
}

struct Child(std::process::Child);
impl std::ops::Deref for Child {
    type Target = std::process::Child;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl std::ops::DerefMut for Child {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}
impl Drop for Child {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}


#[cfg(test)]
mod tests {
    use super::super::widgets::fixtures::press_key as press;
    use super::*;

    /// Closing kills the child, so the write has to be done and answered
    /// for before the kill goes out.
    #[test]
    fn closing_writes_the_buffer_before_the_child_is_ended() {
        use std::sync::Mutex;
        let done: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));
        let wrote = done.clone();
        let stopped = done.clone();
        let (keys, _keys_out) = std::sync::mpsc::channel();
        let (_states_in, states) = std::sync::mpsc::channel();
        drop(Channels {
            resize: None,
            select: None,
            keys: KeySender::queue(keys),
            states,
            alive: Arc::new(AtomicBool::new(true)),
            stop: Some(Box::new(move || stopped.lock().expect("the log").push("stop"))),
            edit: None,
            paste: None,
            write: Some(Box::new(move || wrote.lock().expect("the log").push("write"))),
        });
        assert_eq!(*done.lock().expect("the log"), vec!["write", "stop"]);
    }

#[test]
fn ctrl_n_and_ctrl_p_walk_the_form_only_in_normal_mode() {
    let n = winit::keyboard::Key::Character("n".into());
    let p = winit::keyboard::Key::Character("p".into());
    let mut next = press(&n);
    next.ctrl = true;
    let mut back = press(&p);
    back.ctrl = true;
    assert_eq!(field_step(&next, Mode::Normal), Some(1));
    assert_eq!(field_step(&back, Mode::Normal), Some(-1));
    // Typing owns the keys: the editor completes on them.
    assert_eq!(field_step(&next, Mode::Insert), None);
    assert_eq!(field_step(&back, Mode::Insert), None);
}

#[test]
fn a_bare_or_differently_held_n_is_not_a_field_step() {
    let n = winit::keyboard::Key::Character("n".into());
    assert_eq!(field_step(&press(&n), Mode::Normal), None);
    let mut cmd = press(&n);
    cmd.ctrl = true;
    cmd.cmd = true;
    assert_eq!(field_step(&cmd, Mode::Normal), None);
    let mut shifted = press(&n);
    shifted.ctrl = true;
    shifted.shift = true;
    assert_eq!(field_step(&shifted, Mode::Normal), None);
}

    fn kind_of(line: &str) -> Option<Kind> {
        Kind::of(&EditorChoice::parse(Some(line))).map(|(kind, _)| kind)
    }

    fn until(backend: &mut Backend, predicate: impl Fn(&BackendState) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            backend.poll();
            if predicate(backend.state()) {
                return;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "last state: lengths {:?}, mode {:?}, status {:?}",
                backend
                    .state()
                    .lines
                    .iter()
                    .map(String::len)
                    .collect::<Vec<_>>(),
                backend.state().mode,
                backend.state().status
            );
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    }

    #[test]
    #[ignore]
    fn neovim_retries_input_larger_than_its_queue() {
        let path = std::env::temp_dir().join(format!("inboxctl-long-input-{}", std::process::id()));
        std::fs::write(&path, "\n").unwrap();
        let mut backend = Backend::start(
            Kind::Neovim,
            &EditorCommand::parse("nvim -u NONE -i NONE").unwrap(),
            &path,
            None,
            Arc::new(|| {}),
        )
        .unwrap();
        until(&mut backend, |s| s.lines == [""]);
        let text = "éx".repeat(10_000);
        backend
            .channels
            .keys
            .send(vec![format!("i{text}<Esc>")])
            .unwrap();
        until(&mut backend, |s| {
            s.lines == [text.as_str()] && s.mode == Mode::Normal
        });
        drop(backend);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore]
    fn invalid_neovim_arguments_report_a_startup_failure() {
        let path =
            std::env::temp_dir().join(format!("inboxctl-invalid-start-{}", std::process::id()));
        std::fs::write(&path, "\n").unwrap();
        let result = Backend::start(
            Kind::Neovim,
            &EditorCommand::parse("nvim --inboxctl-invalid-option").unwrap(),
            &path,
            None,
            Arc::new(|| {}),
        );
        assert!(result.is_err());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    #[ignore]
    fn live_typing_latency() {
        for (kind, program) in [
            (Kind::Kakoune, "kak -n"),
            (Kind::Neovim, "nvim -u NONE -i NONE"),
        ] {
            let path = std::env::temp_dir().join(format!(
                "inboxctl-latency-{}-{}",
                std::process::id(),
                kind.name()
            ));
            std::fs::write(&path, "\n").unwrap();
            let mut channels = match kind {
                Kind::Kakoune => kakoune::start(
                    &EditorCommand::parse(program).unwrap(),
                    &path,
                    None,
                    Arc::new(|| {}),
                ),
                Kind::Neovim => neovim::start(
                    &EditorCommand::parse(program).unwrap(),
                    &path,
                    None,
                    Arc::new(|| {}),
                ),
            }
            .unwrap();
            let await_text = |text: &str| {
                loop {
                    let state = channels
                        .states
                        .recv_timeout(std::time::Duration::from_secs(5))
                        .unwrap();
                    if state.lines == [text] {
                        break;
                    }
                }
            };
            await_text("");
            channels.keys.send(vec!["i".into()]).unwrap();
            std::thread::sleep(std::time::Duration::from_millis(100));
            let mut times = Vec::new();
            let mut text = String::new();
            for _ in 0..144 {
                while channels.states.try_recv().is_ok() {}
                text.push('x');
                let began = std::time::Instant::now();
                channels.keys.send(vec!["x".into()]).unwrap();
                await_text(&text);
                times.push(began.elapsed().as_secs_f64() * 1000.0);
                std::thread::sleep(std::time::Duration::from_millis(7));
            }
            times.sort_by(f64::total_cmp);
            eprintln!(
                "{kind:?}: input-to-report median={:.3}ms p99={:.3}ms max={:.3}ms",
                times[72], times[142], times[143]
            );
            channels.stop.take().unwrap()();
            std::fs::remove_file(path).unwrap();
            assert!(
                times[142] < 1000.0 / 144.0,
                "{kind:?} missed the 144 Hz input budget"
            );
        }
    }

    #[test]
    #[ignore]
    fn live_save_selection_modes_and_shutdown() {
        for (kind, program) in [
            (Kind::Kakoune, "kak -n"),
            (Kind::Neovim, "nvim -u NONE -i NONE"),
        ] {
            let dir = std::env::temp_dir().join(format!(
                "inboxctl-regression-{}-{}",
                std::process::id(),
                kind.name()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            let path = dir.join("message.md");
            std::fs::write(&path, "before\nsecond\n").unwrap();
            let command = EditorCommand::parse(program).unwrap();
            let mut backend = Backend::start(kind, &command, &path, None, Arc::new(|| {})).unwrap();
            until(&mut backend, |s| s.lines == ["before", "second"]);
            backend.resize(12, 40);
            backend.select(Caret::at(1, 0));
            until(&mut backend, |s| {
                s.carets.first().is_some_and(|c| c.head == (1, 0))
            });
            backend.type_text("i");
            until(&mut backend, |s| s.mode == Mode::Insert);
            backend.type_text("hello é 世界 ");
            until(&mut backend, |s| s.lines[1] == "hello é 世界 second");
            let key = winit::keyboard::Key::Character("s".into());
            backend.send(&KeyPress {
                key: &key,
                key_unmodified: None,
                text: Some("s"),
                cmd: true,
                ctrl: false,
                alt: false,
                shift: false,
            });
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while std::fs::read_to_string(&path).ok().as_deref()
                != Some("before\nhello é 世界 second\n")
            {
                backend.poll();
                assert!(
                    std::time::Instant::now() < deadline,
                    "save did not write: {:?}",
                    backend.state()
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            until(&mut backend, |s| s.mode == Mode::Normal);
            backend.type_text(":");
            until(&mut backend, |s| {
                s.mode == Mode::Insert && s.status_text().contains(':')
            });
            let alive = backend.channels.alive.clone();
            drop(backend);
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while alive.load(Ordering::Relaxed) {
                assert!(
                    std::time::Instant::now() < deadline,
                    "child survived dropping {kind:?}"
                );
                std::thread::sleep(std::time::Duration::from_millis(2));
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    #[ignore]
    fn live_editors_open_at_the_place_they_are_given() {
        for (kind, program) in [
            (Kind::Kakoune, "kak -n"),
            (Kind::Neovim, "nvim -u NONE -i NONE"),
        ] {
            let path = std::env::temp_dir().join(format!(
                "inboxctl-place-{}-{}",
                std::process::id(),
                kind.name()
            ));
            std::fs::write(&path, "first\nzé second\nthird\n").unwrap();
            let command = EditorCommand::parse(program).unwrap();
            let mut backend =
                Backend::start(kind, &command, &path, Some((1, 3)), Arc::new(|| {})).unwrap();
            until(&mut backend, |s| {
                s.lines.len() == 3 && s.carets.first().is_some_and(|c| c.head == (1, 3))
            });
            drop(backend);
            std::fs::remove_file(path).unwrap();
        }
    }

    #[test]
    fn a_column_and_its_byte_name_the_same_character() {
        // `é` is two bytes and `世` three, so columns and bytes part ways.
        let line = "zé 世界";
        for (col, byte) in [(0, 0), (1, 1), (2, 3), (3, 4), (4, 7)] {
            assert_eq!(byte_column(line, col), byte);
            assert_eq!(char_column(line, byte), col);
        }
    }

    #[test]
    fn a_column_or_byte_past_the_line_is_the_lines_end() {
        assert_eq!(byte_column("zé", 9), 3);
        assert_eq!(char_column("zé", 9), 2);
    }

    #[test]
    fn a_byte_inside_a_character_counts_the_character_as_passed() {
        assert_eq!(char_column("zé!", 2), 2);
    }

    #[test]
    fn a_step_right_wraps_at_a_lines_end_and_stops_at_the_last() {
        let lines = vec!["ab".to_string(), "c".to_string()];
        assert_eq!(step_right((0, 1), &lines), (0, 2));
        assert_eq!(step_right((0, 2), &lines), (1, 0));
        assert_eq!(step_right((1, 1), &lines), (1, 1));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_is_started_with_both_pipes_in_hand() {
        use std::io::{BufRead, BufReader, Write};
        let (_child, mut stdin, stdout) = spawn_piped(&mut Command::new("cat")).expect("cat runs");
        writeln!(stdin, "one line").expect("write");
        let mut line = String::new();
        BufReader::new(stdout).read_line(&mut line).expect("read");
        assert_eq!(line, "one line\n");
    }

    /// What a watch reports through: whether the child lives, and a
    /// channel that hears the wake.
    #[cfg(unix)]
    fn watched(program: &str) -> (Sender<()>, Arc<AtomicBool>, Receiver<()>) {
        let (child, stdin, _stdout) = spawn_piped(&mut Command::new(program)).expect("it runs");
        // `cat` ends when its input does, so the pipe is kept open for as
        // long as the test runs.
        std::mem::forget(stdin);
        let alive = Arc::new(AtomicBool::new(true));
        let (woke_tx, woke_rx) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(move || {
            let _ = woke_tx.send(());
        });
        let stop = watch_exit("test-exit", child, alive.clone(), wake).expect("thread");
        (stop, alive, woke_rx)
    }

    #[cfg(unix)]
    #[test]
    fn a_stopped_child_is_ended_and_the_loop_is_woken() {
        let (stop, alive, woke) = watched("cat");
        assert!(alive.load(Ordering::Relaxed));
        stop.send(()).expect("the watch is listening");
        woke.recv_timeout(COMMAND_TIMEOUT).expect("a wake");
        assert!(!alive.load(Ordering::Relaxed));
    }

    #[cfg(unix)]
    #[test]
    fn a_child_that_ends_by_itself_is_noticed() {
        let (_stop, alive, woke) = watched("true");
        woke.recv_timeout(COMMAND_TIMEOUT).expect("a wake");
        assert!(!alive.load(Ordering::Relaxed));
    }

    /// The sequences are written by hand, and a key spelled the other
    /// editor's way is typed into the buffer as text instead of pressed.
    #[test]
    fn each_editors_own_keys_are_spelled_in_its_own_notation() {
        let named = |special| keys::Stroke {
            key: keys::StrokeKey::Named(special),
            ctrl: false,
            alt: false,
            shift: false,
        };
        for kind in [Kind::Kakoune, Kind::Neovim] {
            let dialect = kind.dialect();
            let escape = named(keys::Special::Escape).written(dialect.notation);
            let enter = named(keys::Special::Enter).written(dialect.notation);
            for keys in [dialect.select_all, dialect.undo, dialect.redo, dialect.save] {
                assert_eq!(keys.first(), Some(&escape.as_str()), "{}", kind.name());
            }
            assert_eq!(dialect.save.last(), Some(&enter.as_str()), "{}", kind.name());
        }
    }

    #[test]
    fn a_place_is_counted_in_bytes_for_the_editor() {
        // `é` is two bytes, so the fourth character starts at byte five.
        assert_eq!(byte_place("one\nzé second\n", (1, 3)), (1, 4));
    }

    #[test]
    fn a_place_the_text_no_longer_holds_is_pulled_back_onto_it() {
        assert_eq!(byte_place("one\ntwo\n", (9, 0)), (1, 0));
        assert_eq!(byte_place("one\ntwo\n", (0, 40)), (0, 3));
        assert_eq!(byte_place("", (4, 4)), (0, 0));
    }

    #[test]
    fn an_editor_starts_out_taking_keys_as_commands() {
        // Both editors open in their normal mode, and the pane has to
        // assume that before the first report arrives: Tab belongs to the
        // form until the editor says it is taking text.
        assert_eq!(BackendState::default().mode, Mode::Normal);
    }

    #[test]
    fn only_the_two_in_pane_editors_ask_for_a_child_process() {
        assert_eq!(kind_of("kak"), Some(Kind::Kakoune));
        assert_eq!(kind_of("/opt/homebrew/bin/nvim"), Some(Kind::Neovim));
        assert_eq!(kind_of("emacs-internal"), None);
        assert_eq!(kind_of("mate -w"), None);
    }

    #[test]
    fn the_command_line_that_named_the_editor_comes_with_it() {
        let choice = EditorChoice::parse(Some("/usr/local/bin/kak -n"));
        let (kind, command) = Kind::of(&choice).expect("an editor in the pane");
        assert_eq!(kind, Kind::Kakoune);
        // The path is what gets run, so a window with a short PATH still
        // finds the editor.
        assert_eq!(command.program, "/usr/local/bin/kak");
        assert_eq!(command.args(), ["-n"]);
    }
}
