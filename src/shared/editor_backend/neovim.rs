//! Neovim's embedded RPC adapter. Buffer changes and UI events arrive on stdout.
//! Input acknowledgements prevent truncation when its input queue is full.
//! One asynchronous query per redraw reads search and selection details.

use std::error::Error;
use std::path::Path;
use std::process::Command;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::sync::mpsc;
use std::thread;

use rmpv::Value;

use super::super::editor_command::EditorCommand;

use std::sync::Mutex;

use super::rpc::{self, Client, Incoming};
use super::{
    char_column, step_right, BackendState, Caret, Channels, Mode, PendingEdit, StatusRun, Wake,
    COMMAND_TIMEOUT,
};

/// Neovim's keys for what the pane asks of either editor. `<D-…>` is its
/// notation for Command, so a chord the window leaves alone reaches it.
pub const DIALECT: super::Dialect = super::Dialect {
    notation: &super::keys::NEOVIM,
    select_all: &["<Esc>", "g", "g", "V", "G"],
    undo: &["<Esc>", "u"],
    redo: &["<Esc>", "<C-r>"],
    save: &["<Esc>", ":", "w", "<CR>"],
    command_chords: true,
};

/// The grid Neovim lays out against. Nothing draws it, but a size decides
/// what a page motion moves by, so it is a screenful and not a cell.
const GRID: (i64, i64) = (200, 60);

pub fn start(
    command: &EditorCommand,
    path: &Path,
    place: Option<(usize, usize)>,
    wake: Wake,
) -> Result<Channels, Box<dyn Error>> {
    // The file is opened over RPC instead of on the command line:
    // requests are answered in the order they arrive, so the buffer the
    // next one attaches to is the file, and not the empty buffer nvim
    // starts on while it is still reading its arguments.
    //
    // The program is run as it was written: a full path is what a window
    // whose PATH does not carry the editor needs in order to find it.
    let (child, stdin, stdout) = super::spawn_piped(
        super::super::login_env::apply(&mut Command::new(&command.program))
            .arg("--embed")
            .args(command.args()),
    )?;

    let client = Client::new(stdin);
    let waiting = client.waiting();
    // The writer is shared: keys go down it from one thread, and the
    // thread reading the pipe asks for the visual selection on it.
    let client = Arc::new(Mutex::new(client));
    // One guard for every startup request: a guard made inside `vec![]`
    // lives to the end of the statement, and the next one would wait on it.
    let mut starting = client.lock().expect("the client");
    let mut startup = vec![
        // The grid is attached for the command line and the messages; every
        // cell event it brings with them is dropped by the reader.
        starting.request(
            "nvim_ui_attach",
            vec![
                Value::from(GRID.0),
                Value::from(GRID.1),
                Value::Map(vec![
                    (Value::from("ext_linegrid"), Value::from(true)),
                    (Value::from("ext_multigrid"), Value::from(true)),
                    (Value::from("ext_cmdline"), Value::from(true)),
                    (Value::from("ext_messages"), Value::from(true)),
                    (Value::from("ext_popupmenu"), Value::from(true)),
                ]),
            ],
        )?,
        starting.request(
            "nvim_cmd",
            vec![
                Value::Map(vec![
                    (Value::from("cmd"), Value::from("edit")),
                    (
                        Value::from("args"),
                        Value::Array(vec![Value::from(path.to_string_lossy().as_ref())]),
                    ),
                ]),
                Value::Map(vec![]),
            ],
        )?,
        // Buffer 0 is whichever buffer is current, which the `edit` above has
        // made the file.
        starting.request(
            "nvim_buf_attach",
            vec![Value::from(0), Value::from(true), Value::Map(vec![])],
        )?,
    ];
    // Lines count from one here, byte columns from zero. It comes after
    // the `edit`, so it stands over any place the reader's own
    // configuration restores.
    if let Some((row, byte)) = place {
        startup.push(starting.request(
            "nvim_win_set_cursor",
            vec![
                Value::from(0),
                Value::Array(vec![Value::from(row as i64 + 1), Value::from(byte as i64)]),
            ],
        )?);
    }
    drop(starting);

    let (input_tx, keys_rx) = mpsc::channel::<super::Input>();
    let keys_tx = super::KeySender::queue(input_tx.clone());
    let (states_tx, states_rx) = mpsc::channel::<BackendState>();
    let alive = Arc::new(AtomicBool::new(true));

    let keys_client = client.clone();
    thread::Builder::new()
        .name("nvim-keys".to_string())
        .spawn(move || input_loop(keys_rx, keys_client))?;

    let paste_client = client.clone();
    let edit_client = client.clone();
    let write_client = client.clone();
    let read_wake = wake.clone();
    let resize_client = client.clone();
    let resize = move |rows: usize, columns: usize| {
        let _ = resize_client.lock().expect("client").notify(
            "nvim_ui_try_resize",
            vec![Value::from(columns as i64), Value::from(rows as i64)],
        );
    };
    let select = move |caret| {
        let _ = input_tx.send(super::Input::Select(caret));
    };
    let read_client = client;
    thread::Builder::new()
        .name("nvim-state".to_string())
        .spawn(move || {
            let mut session = Session::default();
            rpc::read_loop(stdout, waiting, |message| {
                let redraw =
                    matches!(&message, Incoming::Notification { method, .. } if method == "redraw");
                let ready = match message {
                    Incoming::Notification { method, params } => session.apply(&method, &params),
                    Incoming::Response { id, error, result } => {
                        if !error.is_nil() {
                            if session.asking == Some(id) {
                                session.asking = None;
                            }
                            session.message = vec![StatusRun::plain(format!("Neovim: {error}"))];
                            true
                        } else {
                            session.apply_answer(id, &result)
                        }
                    }
                    Incoming::Request { id, method, .. } => {
                        let _ = read_client
                            .lock()
                            .expect("client")
                            .reject(id, &format!("Unsupported UI request: {method}"));
                        false
                    }
                };
                if !ready {
                    return;
                }
                // Fetch cursor, selection and search state after a redraw.
                if redraw && let Some(question) = session.visual_question() {
                    let asked = read_client
                        .lock()
                        .expect("the client")
                        .notify("nvim_eval", vec![Value::from(question)]);
                    if let Ok(id) = asked {
                        session.asked_for_visual(id);
                    }
                }
                if states_tx.send(session.state()).is_err() {
                    return;
                }
                read_wake();
            });
        })?;

    for answer in startup {
        match answer.recv_timeout(COMMAND_TIMEOUT) {
            Ok(Ok(value)) if value != Value::Boolean(false) => {}
            Ok(Ok(_)) => return Err("Neovim refused buffer attachment".into()),
            Ok(Err(error)) => return Err(format!("Neovim startup: {error}").into()),
            Err(error) => return Err(format!("Neovim did not finish startup: {error}").into()),
        }
    }
    let stop_tx = super::watch_exit("nvim-exit", child, alive.clone(), wake)?;

    // `nvim_paste` is Neovim's own bracketed paste: it goes to the right
    // place for whatever mode is up, as one undo step, without the text
    // being read as commands.
    let paste_client = paste_client;
    let paste = move |text: &str, _mode: Mode| {
        let _ = paste_client.lock().expect("the client").notify(
            "nvim_paste",
            vec![Value::from(text), Value::from(true), Value::from(-1)],
        );
    };

    // `nvim_buf_set_text` counts lines from zero and columns in bytes,
    // which is how the pane counts them too. The file is written after,
    // so the change the reader made is in effect and not only on screen.
    let edit = move |edit: &PendingEdit| {
        let mut client = edit_client.lock().expect("the client");
        let _ = client.notify(
            "nvim_buf_set_text",
            vec![
                Value::from(0),
                Value::from(edit.row as i64),
                Value::from(edit.bytes.start as i64),
                Value::from(edit.row as i64),
                Value::from(edit.bytes.end as i64),
                Value::Array(vec![Value::from(edit.text.as_str())]),
            ],
        );
        let _ = client.notify(
            "nvim_cmd",
            vec![
                Value::Map(vec![
                    (Value::from("cmd"), Value::from("write")),
                    (Value::from("bang"), Value::from(true)),
                ]),
                Value::Map(vec![]),
            ],
        );
    };

    // Asked for as a request rather than a notification: the caller kills
    // the child as soon as this returns, and only the answer says the
    // write happened.
    let write = move || {
        let answer = write_client
            .lock()
            .expect("the client")
            .request(
                "nvim_cmd",
                vec![
                    Value::Map(vec![
                        (Value::from("cmd"), Value::from("write")),
                        (Value::from("bang"), Value::from(true)),
                    ]),
                    Value::Map(vec![]),
                ],
            );
        if let Ok(answer) = answer {
            let _ = answer.recv_timeout(COMMAND_TIMEOUT);
        }
    };

    Ok(Channels {
        resize: Some(Box::new(resize)),
        select: Some(Box::new(select)),
        keys: keys_tx,
        states: states_rx,
        alive,
        stop: Some(Box::new(move || {
            let _ = stop_tx.send(());
        })),
        paste: Some(Box::new(paste)),
        edit: Some(Box::new(edit)),
        write: Some(Box::new(write)),
    })
}

fn input_loop<W: std::io::Write>(
    keys_rx: mpsc::Receiver<super::Input>,
    keys_client: Arc<Mutex<rpc::Client<W>>>,
) {
    let mut queued_bytes = 0usize;
    for input in keys_rx {
        let keys = match input {
            super::Input::Keys(keys) => keys,
            super::Input::Select(caret) => {
                let code = concat!(
                    "local ar,ac,hr,hc=...; ",
                    "vim.cmd.normal({args={string.char(27)},bang=true}); ",
                    "vim.api.nvim_win_set_cursor(0,{ar+1,ac}); ",
                    "if ar~=hr or ac~=hc then ",
                    "vim.cmd.normal({args={'v'},bang=true}); ",
                    "vim.api.nvim_win_set_cursor(0,{hr+1,hc}) end"
                );
                let args = vec![caret.anchor.0, caret.anchor.1, caret.head.0, caret.head.1]
                    .into_iter()
                    .map(|n| Value::from(n as i64))
                    .collect();
                let answer = keys_client
                    .lock()
                    .expect("client")
                    .request("nvim_exec_lua", vec![Value::from(code), Value::Array(args)]);
                if let Ok(answer) = answer {
                    let _ = answer.recv_timeout(COMMAND_TIMEOUT);
                }
                continue;
            }
        };
        let typed = keys.concat();
        let mut remaining = typed.as_bytes();
        while !remaining.is_empty() {
            // Keep writes below pipe capacity: the reader also sends state
            // queries, so a large write while holding its mutex can deadlock.
            let mut end = remaining.len().min(1024);
            while end < remaining.len() && remaining[end] & 0xc0 == 0x80 {
                end -= 1;
            }
            if let Some(start) = remaining[..end].iter().rposition(|&b| b == b'<')
                && !remaining[start..end].contains(&b'>') && start > 0 {
                    end = start;
                }
            let answer = keys_client
                .lock()
                .expect("the client")
                .request("nvim_input", vec![Value::Binary(remaining[..end].to_vec())]);
            let Ok(answer) = answer else { return };
            let Ok(Ok(count)) = answer.recv_timeout(COMMAND_TIMEOUT) else {
                return;
            };
            let accepted = count.as_u64().unwrap_or(0) as usize;
            if accepted > end {
                return;
            }
            remaining = &remaining[accepted..];
            queued_bytes += accepted;
            if queued_bytes >= 4096 || accepted == 0 {
                // Neovim 0.11 may leave its drained input buffer at the end.
                // Compact it before its next write could split a UTF-8 character.
                let reset = keys_client.lock().expect("client").request("nvim_exec_lua", vec![
                        Value::from(concat!(
                            "vim.api.nvim_feedkeys(",
                            "vim.api.nvim_replace_termcodes('<Ignore>', true, false, true), 'L', false)"
                        )),
                        Value::Array(vec![]),
                    ]);
                let Ok(reset) = reset else { return };
                let Ok(Ok(_)) = reset.recv_timeout(COMMAND_TIMEOUT) else {
                    return;
                };
                queued_bytes = 0;
            }
        }
    }
    // Nothing more will be typed; let the child finish what it has.
    drop(keys_client);
}

/// An open prompt as Neovim reports it.
#[derive(Debug, Default)]
struct CommandLine {
    /// What stands before the typing: the character that opened the line,
    /// or the text of the question, and the indent.
    opening: String,
    typed: String,
    /// The cursor's byte offset in `typed`.
    cursor: usize,
}

impl CommandLine {
    /// The line as drawn, and the character column its cursor stands on.
    fn drawn(&self) -> (String, usize) {
        let mut line = self.opening.clone();
        let mut column = line.chars().count();
        for (at, c) in self.typed.char_indices() {
            let start = line.len();
            // A control character is drawn as Vim draws it, `^M`: a line
            // break left in would split the row.
            if c.is_ascii_control() {
                line.push('^');
                line.push((c as u8 ^ 0x40) as char);
            } else {
                line.push(c);
            }
            if at < self.cursor {
                column += line[start..].chars().count();
            }
        }
        (line, column)
    }
}

/// What Neovim has reported so far. Events arrive as changes to it, and a
/// `flush` says the pane may draw what they add up to.
#[derive(Debug, Default)]
pub struct Session {
    lines: Vec<String>,
    /// 0-based line and byte column, as `win_viewport` reports them.
    cursor: (usize, usize),
    mode: String,
    /// The `:` line, or any other prompt, while it is up.
    cmdline: Option<CommandLine>,
    /// The last message Neovim showed, until something replaces it.
    message: Vec<StatusRun>,
    /// Whether `message` is the question the prompt after it answers.
    question: bool,
    /// The other end of a visual selection, as the `v` mark reports it:
    /// 0-based line and character column. `None` outside a visual mode.
    selection_end: Option<(usize, usize)>,
    /// The request the `v` mark was asked for under, while its answer is
    /// still on its way. One question is in flight at a time.
    asking: Option<u32>,
    search: String,
    visual_kind: String,
    menu: Vec<String>,
    selected: i64,
    grids: std::collections::HashMap<i64, Vec<Vec<String>>>,
    floats: std::collections::BTreeSet<i64>,
    normal_grids: std::collections::BTreeSet<i64>,
}

impl Session {
    /// Applies one notification. True when the pane has something new to
    /// draw, which is the `flush` that ends a batch of redraw events and
    /// every buffer change.
    pub fn apply(&mut self, method: &str, params: &[Value]) -> bool {
        match method {
            "nvim_buf_lines_event" => self.apply_lines(params),
            "redraw" => {
                let mut ready = false;
                for batch in params {
                    ready |= self.apply_redraw(batch);
                }
                ready
            }
            _ => false,
        }
    }

    /// `[buffer, changedtick, first, last, lines, more]`. A `last` of -1
    /// means the lines given are the whole buffer.
    fn apply_lines(&mut self, params: &[Value]) -> bool {
        let Some(first) = params.get(2).and_then(Value::as_i64) else {
            return false;
        };
        let Some(last) = params.get(3).and_then(Value::as_i64) else {
            return false;
        };
        let Some(Value::Array(given)) = params.get(4) else {
            return false;
        };
        let replacement: Vec<String> = given
            .iter()
            .map(|line| line.as_str().unwrap_or_default().to_string())
            .collect();
        if last < 0 {
            self.lines = replacement;
            return true;
        }
        let first = (first.max(0) as usize).min(self.lines.len());
        let last = (last.max(0) as usize).clamp(first, self.lines.len());
        self.lines.splice(first..last, replacement);
        true
    }

    /// One redraw batch: `[name, args, args]`, where a name may carry
    /// several sets of arguments.
    fn apply_redraw(&mut self, batch: &Value) -> bool {
        let Value::Array(parts) = batch else {
            return false;
        };
        let Some(name) = parts.first().and_then(Value::as_str) else {
            return false;
        };
        match name {
            // The last event of a batch: what came before it is complete.
            "flush" => true,
            "win_viewport" => {
                for args in &parts[1..] {
                    let Value::Array(args) = args else { continue };
                    let line = args.get(4).and_then(Value::as_i64).unwrap_or(0);
                    let column = args.get(5).and_then(Value::as_i64).unwrap_or(0);
                    self.cursor = (line.max(0) as usize, column.max(0) as usize);
                }
                false
            }
            "mode_change" => {
                for args in &parts[1..] {
                    let Value::Array(args) = args else { continue };
                    if let Some(mode) = args.first().and_then(Value::as_str) {
                        self.mode = mode.to_string();
                        // The mark stands only while the selection does.
                        if !self.visual() {
                            self.selection_end = None;
                            self.asking = None;
                        }
                    }
                }
                false
            }
            "cmdline_show" => {
                for args in &parts[1..] {
                    let Value::Array(args) = args else { continue };
                    let opening = args.get(2).and_then(Value::as_str).unwrap_or(":");
                    let prompt = args.get(3).and_then(Value::as_str).unwrap_or("");
                    let indent = args.get(4).and_then(Value::as_u64).unwrap_or(0).min(200) as usize;
                    self.cmdline = Some(CommandLine {
                        opening: format!("{opening}{prompt}{}", " ".repeat(indent)),
                        typed: chunks(args.first()).into_iter().map(|run| run.text).collect(),
                        cursor: args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize,
                    });
                }
                false
            }
            // A cursor move that leaves the typing as it was.
            "cmdline_pos" => {
                for args in &parts[1..] {
                    let position = args.as_array().and_then(|args| args.first()).and_then(Value::as_u64);
                    if let (Some(line), Some(position)) = (&mut self.cmdline, position) {
                        line.cursor = position as usize;
                    }
                }
                false
            }
            // Leaving a prompt opened inside another one shows the outer
            // one again, so there is no stack to keep.
            "cmdline_hide" => {
                self.cmdline = None;
                if std::mem::take(&mut self.question) {
                    self.message.clear();
                }
                false
            }
            "msg_show" => {
                for args in &parts[1..] {
                    let Value::Array(args) = args else { continue };
                    self.message = chunks(args.get(1));
                    self.question = args.first().and_then(Value::as_str) == Some("confirm");
                }
                false
            }
            "win_pos" => {
                for args in &parts[1..] {
                    if let Some(grid) = args
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_i64)
                    {
                        self.normal_grids.insert(grid);
                        self.grids.remove(&grid);
                    }
                }
                false
            }
            "grid_line" => {
                for args in &parts[1..] {
                    let Some(args) = args.as_array() else {
                        continue;
                    };
                    let grid = args.first().and_then(Value::as_i64).unwrap_or(0);
                    if grid == 1 || self.normal_grids.contains(&grid) {
                        continue;
                    }
                    let row = args.get(1).and_then(Value::as_u64).unwrap_or(0) as usize;
                    let mut column = args.get(2).and_then(Value::as_u64).unwrap_or(0) as usize;
                    if row > 1000 || column > 2000 {
                        continue;
                    }
                    let lines = self.grids.entry(grid).or_default();
                    lines.resize_with(lines.len().max(row + 1), Vec::new);
                    if let Some(cells) = args.get(3).and_then(Value::as_array) {
                        for cell in cells {
                            let Some(cell) = cell.as_array() else {
                                continue;
                            };
                            let text = cell.first().and_then(Value::as_str).unwrap_or("");
                            let repeat =
                                cell.get(2).and_then(Value::as_u64).unwrap_or(1).min(2000) as usize;
                            let end = (column + repeat).min(2000);
                            let width = lines[row].len().max(end);
                            lines[row].resize(width, String::new());
                            for cell in &mut lines[row][column..end] {
                                *cell = text.to_string();
                            }
                            column = end;
                        }
                    }
                }
                false
            }
            "win_float_pos" => {
                for args in &parts[1..] {
                    if let Some(grid) = args
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_i64)
                    {
                        self.floats.insert(grid);
                    }
                }
                false
            }
            "grid_destroy" | "grid_clear" | "win_hide" | "win_close" => {
                for args in &parts[1..] {
                    if let Some(grid) = args
                        .as_array()
                        .and_then(|a| a.first())
                        .and_then(Value::as_i64)
                    {
                        self.grids.remove(&grid);
                        if name != "grid_clear" {
                            self.floats.remove(&grid);
                        }
                    }
                }
                false
            }
            "popupmenu_show" => {
                if let Some(Value::Array(args)) = parts.get(1) {
                    self.selected = args.get(1).and_then(Value::as_i64).unwrap_or(-1);
                    self.menu = args
                        .first()
                        .and_then(Value::as_array)
                        .map(|items| {
                            items
                                .iter()
                                .filter_map(|item| {
                                    item.as_array()?.first()?.as_str().map(str::to_string)
                                })
                                .collect()
                        })
                        .unwrap_or_default();
                }
                false
            }
            "popupmenu_select" => {
                self.selected = parts
                    .get(1)
                    .and_then(Value::as_array)
                    .and_then(|args| args.first())
                    .and_then(Value::as_i64)
                    .unwrap_or(-1);
                false
            }
            "popupmenu_hide" => {
                self.menu.clear();
                false
            }
            "msg_clear" => {
                self.message.clear();
                false
            }
            _ => false,
        }
    }

    /// Whether a visual mode is up, which is the only time the pane needs
    /// an end for its selection that Neovim has not sent.
    fn visual(&self) -> bool {
        self.mode.starts_with("visual") || self.mode.starts_with("select")
    }

    /// Queries search and selection state, with at most one request pending.
    pub fn visual_question(&mut self) -> Option<&'static str> {
        if self.asking.is_some() {
            return None;
        }
        // `v` is the mark at the end of the selection the cursor did not
        // start from. The column is counted in bytes, as everything of
        // Neovim's is.
        Some("[line(\"v\"), col(\"v\"), mode(1), @/, v:hlsearch, line(\".\"), col(\".\")]")
    }

    pub fn asked_for_visual(&mut self, id: u32) {
        self.asking = Some(id);
    }

    /// One answer to [`Session::visual_question`]. True when the pane has
    /// something new to draw.
    pub fn apply_answer(&mut self, id: u32, result: &Value) -> bool {
        if self.asking != Some(id) {
            return false;
        }
        self.asking = None;
        let Value::Array(position) = result else {
            return false;
        };
        let line = position.first().and_then(Value::as_i64).unwrap_or(0);
        let column = position.get(1).and_then(Value::as_i64).unwrap_or(0);
        let row = (line.max(1) as usize) - 1;
        let byte = (column.max(1) as usize) - 1;
        let chars = self
            .lines
            .get(row)
            .map_or(0, |line| char_column(line, byte));
        let old_cursor = self.cursor;
        if position.len() >= 7 {
            self.cursor = (
                position[5].as_u64().unwrap_or(1).saturating_sub(1) as usize,
                position[6].as_u64().unwrap_or(1).saturating_sub(1) as usize,
            );
        }
        let old_search = self.search.clone();
        let old_kind = self.visual_kind.clone();
        if position.len() >= 5 {
            self.visual_kind = position[2].as_str().unwrap_or_default().into();
            self.search = if position[4].as_i64() == Some(1) {
                position[3].as_str().unwrap_or_default().into()
            } else {
                String::new()
            };
        }
        let end = self.visual().then_some((row, chars));
        if self.selection_end == end
            && old_search == self.search
            && old_kind == self.visual_kind
            && old_cursor == self.cursor
        {
            return false;
        }
        self.selection_end = end;
        true
    }

    /// What the pane draws. The status line shows the command line while
    /// one is up, then the last message, then the mode.
    pub fn state(&self) -> BackendState {
        let lines = if self.lines.is_empty() {
            vec![String::new()]
        } else {
            self.lines.clone()
        };
        let row = self.cursor.0.min(lines.len().saturating_sub(1));
        let column = char_column(&lines[row], self.cursor.1);
        let prompt = self.cmdline.as_ref().map(CommandLine::drawn);
        let status_cursor = prompt.as_ref().map(|(_, column)| *column);
        let status = match prompt {
            Some((line, _)) => vec![StatusRun::plain(line)],
            None if self.message.iter().any(|run| !run.text.is_empty()) => self.message.clone(),
            None => vec![StatusRun::plain(&self.mode)],
        };
        // Neovim names every mode it can be in; the ones that take text
        // are insert and replace, and `cmdline_insert` is the `:` line,
        // which the editor is equally owed every key of.
        let mode = if self.mode.starts_with("insert")
            || self.mode.starts_with("replace")
            || self.cmdline.is_some()
        {
            Mode::Insert
        } else {
            Mode::Normal
        };
        // A visual selection runs from the `v` mark to the cursor, and
        // Vim counts the character under each end as inside it, so the end
        // behind the cursor covers its own character.
        let caret = match self.selection_end.filter(|_| self.visual()) {
            Some(end) => {
                let end = (end.0.min(lines.len() - 1), end.1);
                let anchor = if end > (row, column) {
                    step_right(end, &lines)
                } else {
                    end
                };
                Caret {
                    anchor,
                    head: (row, column),
                }
            }
            None => Caret::at(row, column),
        };
        let caret = if matches!(self.visual_kind.as_str(), "V" | "S" | "\u{16}" | "\u{13}") {
            Caret::at(row, column)
        } else {
            caret
        };
        let selections = match (
            self.visual_kind.as_str(),
            self.selection_end.filter(|_| self.visual()),
        ) {
            ("V" | "S", Some(end)) => vec![(
                (row.min(end.0), 0),
                (row.max(end.0).min(lines.len() - 1) + 1, 0),
            )],
            ("\u{16}" | "\u{13}", Some(end)) => (row.min(end.0)
                ..=row.max(end.0).min(lines.len() - 1))
                .map(|r| {
                    let width = lines[r].chars().count();
                    (
                        (r, column.min(end.1).min(width)),
                        (r, (column.max(end.1) + 1).min(width)),
                    )
                })
                .collect(),
            (_, Some(end)) => {
                let cursor = (row, column);
                let from = end.min(cursor);
                let to = step_right(end.max(cursor), &lines);
                vec![(from, to)]
            }
            _ => Vec::new(),
        };
        // The completion menu and the floating windows around it are
        // drawn over the text, not under it: taking rows for them would
        // shrink the window Neovim lays the buffer out in, and the view
        // would jump every time the menu opened.
        let mut menu: Vec<StatusRun> = Vec::new();
        for (index, item) in self
            .menu
            .iter()
            .enumerate()
            .skip((self.selected.max(0) as usize).saturating_sub(3))
            .take(8)
        {
            menu.push(StatusRun::plain(format!(
                "{}{} {item}",
                if menu.is_empty() { "" } else { "\n" },
                if index as i64 == self.selected {
                    ">"
                } else {
                    " "
                }
            )));
        }
        // While a prompt is open the menu belongs at its cursor, and the
        // rest by the status line, under the question being asked.
        let prompting = status_cursor.is_some();
        let (mut popup, prompt_menu, mut prompt_info) = if prompting {
            let question = if self.question { self.message.clone() } else { Vec::new() };
            (Vec::new(), menu, question)
        } else {
            (menu, Vec::new(), Vec::new())
        };
        let beside = if prompting { &mut prompt_info } else { &mut popup };
        for grid in &self.floats {
            if let Some(lines) = self.grids.get(grid) {
                for line in lines.iter().take(8) {
                    beside.push(StatusRun::plain(format!(
                        "{}{}",
                        if beside.is_empty() { "" } else { "\n" },
                        line.concat().trim_end()
                    )));
                }
            }
        }
        BackendState {
            lines,
            carets: vec![caret],
            selections: Some(selections),
            status,
            status_cursor,
            popup,
            prompt_menu,
            prompt_info,
            mode,
            search: self.search.clone(),
        }
    }
}

/// Neovim writes styled text as a list of `[attributes, text]`; the pane draws
/// its own colors, so only the text is taken.
fn chunks(value: Option<&Value>) -> Vec<StatusRun> {
    let Some(Value::Array(pieces)) = value else {
        return Vec::new();
    };
    // Neovim names each chunk's highlight by id; nothing here holds the
    // table that would say which id is bold, so the text comes through at
    // one weight.
    pieces
        .iter()
        .filter_map(|piece| match piece {
            Value::Array(piece) => Some(StatusRun::plain(piece.get(1)?.as_str()?)),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn input_retries_the_exact_bytes_after_partial_acceptance() {
        struct Pipe(mpsc::Sender<Vec<u8>>);
        impl std::io::Write for Pipe {
            fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
                self.0.send(bytes.to_vec()).unwrap();
                Ok(bytes.len())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (written, requests) = mpsc::channel();
        let client = Arc::new(Mutex::new(rpc::Client::new(Pipe(written))));
        let waiting = client.lock().unwrap().waiting();
        let (keys, input) = mpsc::channel();
        keys.send(super::super::Input::Keys(vec!["ié<Esc>".into()]))
            .unwrap();
        drop(keys);
        let worker = thread::spawn(move || input_loop(input, client));
        let mut accepted_bytes = Vec::new();
        for accepted in [2, 6] {
            let bytes = requests
                .recv_timeout(std::time::Duration::from_secs(1))
                .unwrap();
            let message = rmpv::decode::read_value(&mut bytes.as_slice()).unwrap();
            let Incoming::Request { id, method, params } = rpc::decode(message).unwrap() else {
                panic!("request")
            };
            assert_eq!(method, "nvim_input");
            let Value::Binary(bytes) = &params[0] else {
                panic!("bytes")
            };
            accepted_bytes.extend_from_slice(&bytes[..accepted]);
            waiting
                .lock()
                .unwrap()
                .remove(&id)
                .unwrap()
                .send(Ok(Value::from(accepted as u64)))
                .unwrap();
        }
        worker.join().unwrap();
        assert_eq!(accepted_bytes, "ié<Esc>".as_bytes());
    }

    #[test]
    fn linewise_and_blockwise_selections_cover_each_selected_row() {
        let mut session = in_visual();
        session.cursor = (1, 3);
        session.selection_end = Some((0, 1));
        session.visual_kind = "V".into();
        let state = session.state();
        assert_eq!(state.carets, [Caret::at(1, 3)]);
        assert_eq!(state.selections, Some(vec![((0, 0), (2, 0))]));
        session.visual_kind = "\u{16}".into();
        let state = session.state();
        assert_eq!(state.carets, [Caret::at(1, 3)]);
        assert_eq!(
            state.selections,
            Some(vec![((0, 1), (0, 4)), ((1, 1), (1, 4))])
        );
    }

    #[test]
    fn cursor_byte_offsets_are_converted_after_unicode() {
        let session = Session {
            lines: vec!["é界 xyz".into()],
            cursor: (0, 5),
            ..Default::default()
        };
        assert_eq!(session.state().carets, [Caret::at(0, 2)]);
    }

    #[test]
    fn search_highlights_follow_the_editor_search_option() {
        let mut session = Session::default();
        session.asked_for_visual(7);
        assert!(session.apply_answer(
            7,
            &Value::Array(vec![
                1.into(),
                1.into(),
                "n".into(),
                "needle".into(),
                1.into()
            ])
        ));
        assert_eq!(session.state().search, "needle");
        session.asked_for_visual(8);
        assert!(session.apply_answer(
            8,
            &Value::Array(vec![
                1.into(),
                1.into(),
                "n".into(),
                "needle".into(),
                0.into()
            ])
        ));
        assert!(session.state().search.is_empty());
    }

    /// The floating menu and info box as one string.
    fn popup(session: &Session) -> String {
        session.state().popup.iter().map(|run| run.text.clone()).collect()
    }

    #[test]
    fn completion_and_float_text_are_removed_when_the_editor_hides_them() {
        let mut session = Session::default();
        session.apply_redraw(&batch(
            "popupmenu_show",
            vec![
                Value::Array(vec![Value::Array(vec!["candidate".into()])]),
                0.into(),
            ],
        ));
        // The menu floats over the text, so it is the popup that carries
        // it and the status line keeps the height the editor was given.
        assert!(popup(&session).contains("> candidate"));
        assert!(!session.state().status_text().contains("candidate"));
        session.apply_redraw(&batch("popupmenu_hide", vec![]));
        assert!(!popup(&session).contains("candidate"));
        session.apply_redraw(&batch(
            "grid_line",
            vec![
                3.into(),
                0.into(),
                0.into(),
                Value::Array(vec![Value::Array(vec!["help".into()])]),
            ],
        ));
        session.apply_redraw(&batch("win_float_pos", vec![3.into()]));
        assert!(popup(&session).contains("help"));
        session.apply_redraw(&batch("win_hide", vec![3.into()]));
        assert!(!popup(&session).contains("help"));
    }

    /// The pane closes by dropping the channels, which kills the child.
    /// What was typed and never written has to reach the file anyway.
    #[test]
    #[ignore]
    fn dropping_the_channels_writes_what_was_typed() {
        let dir = std::env::temp_dir().join(format!("inboxctl-nvclose-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "ab\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        let deadline = Instant::now() + Duration::from_secs(8);
        while Instant::now() < deadline {
            match channels.states.recv_timeout(Duration::from_millis(200)) {
                Ok(state) if !state.lines.is_empty() => break,
                _ => {}
            }
        }
        for key in ["i", "X", "<Esc>"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        // Give the keys time to land before the close takes the child.
        std::thread::sleep(Duration::from_millis(400));
        drop(channels);
        let saved = std::fs::read_to_string(&file).expect("read the file");
        assert!(saved.starts_with("Xab"), "the file kept the edit: {saved:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn a_panels_edit_reaches_the_buffer_and_the_file() {
        let dir = std::env::temp_dir().join(format!("inboxctl-nvedit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "color #aabbcc here\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let mut channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        let stop = channels.stop.take();
        let make = channels.edit.take().expect("a way to edit");
        let settle = |channels: &Channels| {
            let deadline = Instant::now() + Duration::from_secs(8);
            let settled = Instant::now() + Duration::from_millis(900);
            let mut last = None;
            while Instant::now() < deadline {
                match channels.states.recv_timeout(Duration::from_millis(100)) {
                    Ok(state) => last = Some(state),
                    Err(_) if last.is_some() && Instant::now() > settled => break,
                    Err(_) => {}
                }
            }
            last.expect("a report")
        };
        settle(&channels);
        make(&PendingEdit {
            row: 0,
            bytes: 6..13,
            text: "#112233".to_string(),
        });
        let edited = settle(&channels);
        assert_eq!(
            edited.lines,
            vec!["color #112233 here"],
            "the child made the edit"
        );
        let on_disk = std::fs::read_to_string(&file).expect("read");
        assert_eq!(on_disk, "color #112233 here\n", "and wrote it");
        if let Some(stop) = stop {
            stop();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// `nvim_paste` is what Neovim uses for a bracketed paste, so the text
    /// lands as text and not as commands.
    #[test]
    #[ignore]
    fn pasted_text_reaches_the_buffer() {
        let dir = std::env::temp_dir().join(format!("inboxctl-nvpaste-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("message.md");
        std::fs::write(&file, "alpha\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let mut channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        let stop = channels.stop.take();
        let paste = channels.paste.take().expect("a way to paste");
        let settle = |channels: &Channels| {
            let deadline = Instant::now() + Duration::from_secs(8);
            let settled = Instant::now() + Duration::from_millis(900);
            let mut last = None;
            while Instant::now() < deadline {
                match channels.states.recv_timeout(Duration::from_millis(100)) {
                    Ok(state) => last = Some(state),
                    Err(_) if last.is_some() && Instant::now() > settled => break,
                    Err(_) => {}
                }
            }
            last.expect("a report")
        };
        settle(&channels);
        // A `dd` typed as text would delete a line; pasted, it is text.
        paste("dd BETA", Mode::Normal);
        let pasted = settle(&channels);
        assert!(
            pasted.lines.iter().any(|line| line.contains("dd BETA")),
            "{:?}",
            pasted.lines
        );
        if let Some(stop) = stop {
            stop();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A visual selection, drawn from a mark Neovim reports only when it
    /// is asked.
    #[test]
    #[ignore]
    fn a_visual_selection_reaches_the_pane() {
        let dir = std::env::temp_dir().join(format!("inboxctl-visual-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "alpha beta\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let mut channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        let stop = channels.stop.take();
        let drain = |channels: &Channels| {
            let deadline = Instant::now() + Duration::from_secs(8);
            let settled = Instant::now() + Duration::from_millis(1200);
            let mut last = None;
            while Instant::now() < deadline {
                match channels.states.recv_timeout(Duration::from_millis(200)) {
                    Ok(state) => last = Some(state),
                    Err(_) if last.is_some() && Instant::now() > settled => break,
                    Err(_) => {}
                }
            }
            last.expect("a report from neovim")
        };
        drain(&channels);
        // `v` opens a selection at the first character, `e` takes it to
        // the end of the word.
        for key in ["v", "e"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        let after = drain(&channels);
        let caret = after.carets[0];
        assert_eq!(
            caret.anchor,
            (0, 0),
            "the selection starts where `v` opened it"
        );
        assert_eq!(caret.head, (0, 4), "and runs to the end of the word");
        if let Some(stop) = stop {
            stop();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The `:` line is externalized with `ext_cmdline`, so nothing draws
    /// it unless the pane does.
    #[test]
    #[ignore]
    fn neovim_command_line_reaches_the_status() {
        let dir = std::env::temp_dir().join(format!("inboxctl-cmd-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "alpha\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        let mut channels = channels;
        let stop = channels.stop.take();
        let drain = |channels: &Channels| {
            let deadline = Instant::now() + Duration::from_secs(6);
            let settled = Instant::now() + Duration::from_millis(1200);
            let mut last = None;
            while Instant::now() < deadline {
                match channels.states.recv_timeout(Duration::from_millis(200)) {
                    Ok(state) => last = Some(state),
                    Err(_) if last.is_some() && Instant::now() > settled => break,
                    Err(_) => {}
                }
            }
            last
        };
        let opened = drain(&channels).expect("opening report");
        assert_eq!(opened.lines, vec!["alpha"], "the file the child opened");
        for key in [":", "w"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        let prompting = drain(&channels).expect("a report while the prompt is up");
        assert_eq!(
            prompting.status_text(),
            ":w",
            "the prompt and what was typed into it"
        );
        assert_eq!(before_cursor_of(&prompting), ":w");
        channels.keys.send(vec!["<Left>".to_string()]).expect("send");
        let moved = drain(&channels).expect("a report after the cursor moved");
        assert_eq!(before_cursor_of(&moved), ":");
        if let Some(stop) = stop {
            stop();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Drives the real editor. Ignored by default: it needs the program
    /// installed, and it spends seconds starting one. Run the live tests
    /// one at a time; several sessions starting at once contend and time
    /// each other out.
    ///
    ///     cargo test --lib --  --ignored --test-threads=1
    ///     cargo test --lib neovim_live -- --ignored --nocapture
    #[test]
    #[ignore]
    fn neovim_drives_the_pane_end_to_end() {
        let dir = std::env::temp_dir().join(format!("inboxctl-live-nvim-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "alpha beta\ngamma delta\n").expect("write");
        let editor = EditorCommand::parse("nvim").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start neovim");
        // The session outlives this function otherwise: the pane ends its
        // child by dropping the backend, and the test holds the channels.
        let mut channels = channels;
        let stop = channels.stop.take();
        let state = |channels: &Channels| {
            let deadline = Instant::now() + Duration::from_secs(10);
            let mut last = None;
            // A first report can arrive before the file is loaded, so the
            // reports are followed for a moment, and the last of them
            // is the one taken.
            let settled = Instant::now() + Duration::from_millis(1500);
            while Instant::now() < deadline {
                match channels.states.recv_timeout(Duration::from_millis(200)) {
                    Ok(state) => last = Some(state),
                    Err(_) if last.is_some() && Instant::now() > settled => break,
                    Err(_) => {}
                }
            }
            last.expect("a report from neovim")
        };
        let first = state(&channels);
        assert_eq!(
            first.lines,
            vec!["alpha beta", "gamma delta"],
            "opening buffer"
        );
        for key in ["j", "l", "x"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        let after = state(&channels);
        assert_eq!(
            after.lines,
            vec!["alpha beta", "gmma delta"],
            "the deletion reached the pane"
        );
        assert_eq!(after.carets.len(), 1);
        assert_eq!(
            after.carets[0].head.0, 1,
            "the cursor followed onto the second line"
        );
        if let Some(stop) = stop {
            stop();
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn text(lines: &[&str]) -> Value {
        Value::Array(lines.iter().map(|line| Value::from(*line)).collect())
    }

    fn lines_event(first: i64, last: i64, lines: &[&str]) -> Vec<Value> {
        vec![
            Value::from(0),
            Value::from(1),
            Value::from(first),
            Value::from(last),
            text(lines),
        ]
    }

    fn redraw(batches: Vec<Value>) -> Vec<Value> {
        batches
    }

    fn batch(name: &str, args: Vec<Value>) -> Value {
        Value::Array(vec![Value::from(name), Value::Array(args)])
    }

    #[test]
    fn the_first_report_carries_the_whole_buffer() {
        let mut session = Session::default();
        assert!(session.apply("nvim_buf_lines_event", &lines_event(0, -1, &["one", "two"])));
        assert_eq!(session.state().lines, vec!["one", "two"]);
    }

    #[test]
    fn a_later_report_replaces_only_the_lines_it_names() {
        let mut session = Session::default();
        session.apply(
            "nvim_buf_lines_event",
            &lines_event(0, -1, &["one", "two", "three"]),
        );
        session.apply(
            "nvim_buf_lines_event",
            &lines_event(1, 2, &["TWO", "extra"]),
        );
        assert_eq!(session.state().lines, vec!["one", "TWO", "extra", "three"]);
    }

    #[test]
    fn a_deletion_arrives_as_a_replacement_by_nothing() {
        let mut session = Session::default();
        session.apply(
            "nvim_buf_lines_event",
            &lines_event(0, -1, &["one", "two", "three"]),
        );
        session.apply("nvim_buf_lines_event", &lines_event(1, 2, &[]));
        assert_eq!(session.state().lines, vec!["one", "three"]);
    }

    #[test]
    fn a_splice_past_the_end_of_the_buffer_does_not_panic() {
        let mut session = Session::default();
        session.apply("nvim_buf_lines_event", &lines_event(0, -1, &["one"]));
        session.apply("nvim_buf_lines_event", &lines_event(40, 90, &["late"]));
        assert_eq!(session.state().lines, vec!["one", "late"]);
    }

    #[test]
    fn the_cursor_follows_the_viewport_neovim_reports() {
        let mut session = Session::default();
        session.apply(
            "nvim_buf_lines_event",
            &lines_event(0, -1, &["alpha", "beta"]),
        );
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "win_viewport",
                vec![
                    Value::from(2),
                    Value::from(1000),
                    Value::from(0),
                    Value::from(2),
                    Value::from(1),
                    Value::from(3),
                ],
            )]),
        );
        assert_eq!(session.state().carets, vec![Caret::at(1, 3)]);
    }

    #[test]
    fn a_cursor_past_the_text_is_pulled_back_onto_it() {
        let mut session = Session::default();
        session.apply("nvim_buf_lines_event", &lines_event(0, -1, &["ab"]));
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "win_viewport",
                vec![
                    Value::from(2),
                    Value::from(1000),
                    Value::from(0),
                    Value::from(1),
                    Value::from(9),
                    Value::from(9),
                ],
            )]),
        );
        assert_eq!(session.state().carets, vec![Caret::at(0, 2)]);
    }

    #[test]
    fn only_a_finished_batch_asks_the_pane_to_draw() {
        let mut session = Session::default();
        let moved = session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("insert"), Value::from(0)],
            )]),
        );
        assert!(!moved);
        let flushed = session.apply(
            "redraw",
            &redraw(vec![Value::Array(vec![Value::from("flush")])]),
        );
        assert!(flushed);
    }

    #[test]
    fn the_command_line_is_shown_with_the_character_that_opened_it() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "cmdline_show",
                vec![
                    Value::Array(vec![Value::Array(vec![Value::from(0), Value::from("wq")])]),
                    Value::from(2),
                    Value::from(":"),
                    Value::from(""),
                    Value::from(0),
                    Value::from(1),
                ],
            )]),
        );
        assert_eq!(session.state().status_text(), ":wq");
    }

    #[test]
    fn the_status_goes_back_to_the_mode_once_the_command_line_closes() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("normal"), Value::from(0)],
            )]),
        );
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "cmdline_show",
                vec![
                    Value::Array(vec![]),
                    Value::from(0),
                    Value::from(":"),
                    Value::from(""),
                    Value::from(0),
                    Value::from(1),
                ],
            )]),
        );
        assert_eq!(session.state().status_text(), ":");
        session.apply(
            "redraw",
            &redraw(vec![Value::Array(vec![Value::from("cmdline_hide")])]),
        );
        assert_eq!(session.state().status_text(), "normal");
    }

    #[test]
    fn a_message_stands_in_the_status_until_it_is_cleared() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "msg_show",
                vec![
                    Value::from("emsg"),
                    Value::Array(vec![Value::Array(vec![
                        Value::from(0),
                        Value::from("E212"),
                    ])]),
                    Value::from(false),
                ],
            )]),
        );
        assert_eq!(session.state().status_text(), "E212");
        session.apply(
            "redraw",
            &redraw(vec![Value::Array(vec![Value::from("msg_clear")])]),
        );
        assert_eq!(session.state().status_text(), "");
    }

    fn in_mode(mode: &str) -> Mode {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from(mode), Value::from(0)],
            )]),
        );
        session.state().mode
    }

    #[test]
    fn the_modes_that_take_text_are_told_from_the_ones_that_take_commands() {
        assert_eq!(in_mode("normal"), Mode::Normal);
        assert_eq!(in_mode("visual"), Mode::Normal);
        assert_eq!(in_mode("operator"), Mode::Normal);
        assert_eq!(in_mode("insert"), Mode::Insert);
        // Neovim names the insert modes it can be in more finely than
        // "insert": completion and replace are all typing.
        assert_eq!(in_mode("insert_completion"), Mode::Insert);
        assert_eq!(in_mode("replace"), Mode::Insert);
    }

    #[test]
    fn the_command_line_takes_every_key_it_is_given() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("normal"), Value::from(0)],
            )]),
        );
        assert_eq!(session.state().mode, Mode::Normal);
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "cmdline_show",
                vec![
                    Value::Array(vec![]),
                    Value::from(0),
                    Value::from(":"),
                    Value::from(""),
                    Value::from(0),
                    Value::from(1),
                ],
            )]),
        );
        // A Tab at a `:` prompt completes the command; the form must not
        // take it away.
        assert_eq!(session.state().mode, Mode::Insert);
    }

    fn viewport(line: i64, column: i64) -> Value {
        batch(
            "win_viewport",
            vec![
                Value::from(2),
                Value::from(1000),
                Value::from(0),
                Value::from(9),
                Value::from(line),
                Value::from(column),
            ],
        )
    }

    fn in_visual() -> Session {
        let mut session = Session::default();
        session.apply(
            "nvim_buf_lines_event",
            &lines_event(0, -1, &["alpha beta", "gamma"]),
        );
        session.apply("redraw", &redraw(vec![viewport(0, 5)]));
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("visual"), Value::from(0)],
            )]),
        );
        session
    }

    #[test]
    fn a_visual_mode_asks_for_the_end_neovim_does_not_report() {
        let mut session = in_visual();
        assert!(session.visual_question().is_some());
        // One question stands at a time; the answer is what clears it.
        session.asked_for_visual(7);
        assert!(session.visual_question().is_none());
    }

    #[test]
    fn search_is_queried_outside_visual_mode() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("insert"), Value::from(0)],
            )]),
        );
        assert!(session.visual_question().is_some());
    }

    #[test]
    fn the_mark_that_comes_back_becomes_the_end_of_the_selection() {
        let mut session = in_visual();
        session.visual_question();
        session.asked_for_visual(3);
        // Line 1, column 1, as Vim counts them.
        let answered = session.apply_answer(3, &Value::Array(vec![Value::from(1), Value::from(1)]));
        assert!(answered);
        assert_eq!(
            session.state().carets,
            vec![Caret {
                anchor: (0, 0),
                head: (0, 5)
            }]
        );
    }

    #[test]
    fn an_answer_to_a_question_that_was_not_asked_is_dropped() {
        let mut session = in_visual();
        session.asked_for_visual(3);
        assert!(!session.apply_answer(4, &Value::Array(vec![Value::from(1), Value::from(1)])));
    }

    #[test]
    fn a_selection_running_backwards_covers_the_character_it_started_on() {
        let mut session = in_visual();
        session.asked_for_visual(1);
        // The mark is after the cursor: Vim has that character inside the
        // selection, and the pane fills up to the cursor.
        session.apply_answer(1, &Value::Array(vec![Value::from(1), Value::from(9)]));
        assert_eq!(
            session.state().carets,
            vec![Caret {
                anchor: (0, 9),
                head: (0, 5)
            }]
        );
    }

    #[test]
    fn leaving_a_visual_mode_takes_the_selection_with_it() {
        let mut session = in_visual();
        session.asked_for_visual(1);
        session.apply_answer(1, &Value::Array(vec![Value::from(1), Value::from(1)]));
        session.apply(
            "redraw",
            &redraw(vec![batch(
                "mode_change",
                vec![Value::from("normal"), Value::from(0)],
            )]),
        );
        assert_eq!(session.state().carets, vec![Caret::at(0, 5)]);
    }

    #[test]
    fn an_empty_buffer_still_gives_the_pane_a_line_to_draw() {
        let session = Session::default();
        assert_eq!(session.state().lines, vec![String::new()]);
        assert_eq!(session.state().carets, vec![Caret::at(0, 0)]);
    }

    /// A `cmdline_show` of `typed` with its cursor `byte` bytes in.
    fn command_line(typed: &str, byte: usize, opening: &str, prompt: &str) -> Value {
        batch(
            "cmdline_show",
            vec![
                Value::Array(vec![Value::Array(vec![Value::from(0), Value::from(typed)])]),
                Value::from(byte as u64),
                Value::from(opening),
                Value::from(prompt),
                Value::from(0),
                Value::from(1),
            ],
        )
    }

    fn message(kind: &str, text: &str) -> Value {
        batch(
            "msg_show",
            vec![
                Value::from(kind),
                Value::Array(vec![Value::Array(vec![Value::from(0), Value::from(text)])]),
                Value::from(false),
            ],
        )
    }

    fn said(runs: &[StatusRun]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    /// The status line up to the prompt's cursor.
    fn before_cursor(session: &Session) -> String {
        before_cursor_of(&session.state())
    }

    fn before_cursor_of(state: &BackendState) -> String {
        let column = state.status_cursor.expect("an open prompt");
        state.status_text().chars().take(column).collect()
    }

    #[test]
    fn the_prompts_cursor_follows_the_byte_neovim_reports() {
        let mut session = Session::default();
        assert_eq!(session.state().status_cursor, None);
        session.apply("redraw", &[command_line("é界x", "é界".len(), ":", "")]);
        assert_eq!(before_cursor(&session), ":é界");
        session.apply("redraw", &[batch("cmdline_pos", vec!["é".len().into(), 1.into()])]);
        assert_eq!(before_cursor(&session), ":é");
        session.apply("redraw", &[batch("cmdline_hide", vec![1.into(), false.into()])]);
        assert_eq!(session.state().status_cursor, None);
    }

    #[test]
    fn a_prompt_shows_its_text_and_stands_its_cursor_after_it() {
        let mut session = Session::default();
        session.apply("redraw", &[command_line("ab", 1, "", "Name: ")]);
        assert_eq!(session.state().status_text(), "Name: ab");
        assert_eq!(before_cursor(&session), "Name: a");
    }

    #[test]
    fn a_control_character_in_the_prompt_is_drawn_on_one_row() {
        let mut session = Session::default();
        session.apply("redraw", &[command_line("e \nx", 3, ":", "")]);
        assert_eq!(session.state().status_text(), ":e ^Jx");
        assert_eq!(before_cursor(&session), ":e ^J");
    }

    #[test]
    fn the_prompts_menu_stays_apart_from_the_buffers() {
        let mut session = Session::default();
        let menu = batch(
            "popupmenu_show",
            vec![Value::Array(vec![Value::Array(vec!["candidate".into()])]), 0.into()],
        );
        session.apply("redraw", &[command_line("c", 1, ":", ""), menu]);
        let state = session.state();
        assert!(said(&state.prompt_menu).contains("> candidate"));
        assert!(state.popup.is_empty());
    }

    #[test]
    fn a_float_stands_by_the_status_line_while_a_prompt_is_open() {
        let mut session = Session::default();
        let cells = Value::Array(vec![Value::Array(vec!["help".into()])]);
        session.apply(
            "redraw",
            &[
                batch("grid_line", vec![3.into(), 0.into(), 0.into(), cells]),
                batch("win_float_pos", vec![3.into()]),
                command_line("", 0, ":", ""),
            ],
        );
        let state = session.state();
        assert!(said(&state.prompt_info).contains("help"));
        assert!(state.popup.is_empty());
        session.apply("redraw", &[batch("cmdline_hide", vec![1.into(), true.into()])]);
        assert!(popup(&session).contains("help"));
        assert!(session.state().prompt_info.is_empty());
    }

    #[test]
    fn a_question_stands_by_its_prompt_until_it_is_answered() {
        let mut session = Session::default();
        session.apply(
            "redraw",
            &[message("confirm", "Save changes?"), command_line("", 0, "", "[Y]es, (N)o: ")],
        );
        assert_eq!(said(&session.state().prompt_info), "Save changes?");
        assert_eq!(session.state().status_text(), "[Y]es, (N)o: ");
        session.apply("redraw", &[batch("cmdline_hide", vec![1.into(), false.into()])]);
        assert!(session.state().prompt_info.is_empty());
        assert!(!session.state().status_text().contains("Save changes?"));
        // An old message is no question of the next prompt's.
        session.apply("redraw", &[message("emsg", "E212"), command_line("", 0, ":", "")]);
        assert!(session.state().prompt_info.is_empty());
    }
}
