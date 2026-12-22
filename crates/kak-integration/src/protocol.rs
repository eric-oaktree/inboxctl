//! What goes over the JSON client's pipes: the setup the client runs, the
//! commands typed into its prompt, and the messages read back into a
//! [`State`].

use std::io::{BufRead, Write};

use crate::{Caret, Edit, Mode, Shared, State, StatusRun, Stdin, option};

/// A line past the end of any configuration file or message, so
/// selecting up to it selects to the end of the buffer. Kakoune clamps a
/// selection to what the buffer holds.
const LAST_LINE: u32 = 1_000_000;

/// The key the setup maps, in normal and in insert mode, to a command
/// prompt. A mapping's own keys are not mapped again, so the reader's
/// bindings cannot get between it and the prompt. The leading space keeps
/// the command out of the prompt's history.
const OPENER: &str = "<c-a-F12>";

/// The `ui_options` keys the hooks report under, after the client's name.
const MODE_OPTION: &str = "mode";
const BUFFER_OPTION: &str = "buffer";
const SELECTIONS_OPTION: &str = "selections";
const SEARCH_OPTION: &str = "search";
/// Set by a command the client waits for, to the number it was sent with.
pub(crate) const ACK_OPTION: &str = "ack";

/// The commands, options and hooks the client runs at startup. `@APP@`
/// becomes the client's name and `@LAST@` the last line.
///
/// A `ui_options` value is split on `=`, and `\` escapes, so each value
/// is escaped first. Kakoune has no text substitution outside a buffer:
/// `-escape` copies the text into a scratch buffer, puts a `\` before every
/// `=` and `\` there, and reads it back. The scratch buffer is made anew
/// each time, so it keeps no undo history.
const SETUP: &str = r#"
declare-option -hidden str @APP@_text
declare-option -hidden str @APP@_buffer
define-command -hidden @APP@-escape %{
    evaluate-commands -save-regs '"' -draft -no-hooks %{
        try %{ delete-buffer! *@APP@-report* }
        edit -scratch *@APP@-report*
        set-register dquote %opt{@APP@_text}
        execute-keys '%R'
        try %{ execute-keys 's[=\\]<ret>i\<esc>' }
        select 1.1,@LAST@.1
        set-option global @APP@_text %val{selection}
        delete-buffer! *@APP@-report*
    }
}
define-command -hidden @APP@-report %{
    try %{
        evaluate-commands -draft -no-hooks %{
            select 1.1,@LAST@.1
            set-option global @APP@_text %val{selection}
        }
        @APP@-escape
        set-option global @APP@_buffer %opt{@APP@_text}
        set-option global @APP@_text %reg{slash}
        @APP@-escape
        set-option -add window ui_options "@APP@_buffer=%opt{@APP@_buffer}" "@APP@_search=%opt{@APP@_text}" "@APP@_selections=%val{selections_desc}"
    }
}
map global normal <c-a-F12> ': '
map global insert <c-a-F12> '<a-;>: '
hook -group @APP@ global ModeChange .* %{ set-option -add window ui_options "@APP@_mode=%val{hook_param}" }
set-option -add window ui_options @APP@_mode=normal
"#;

/// The hooks that report: every key, a pause in either mode, and the
/// buffer changing under the editor.
const REPORTING_HOOKS: [&str; 5] = [
    "RawKey",
    "NormalIdle",
    "InsertIdle",
    "BufReload",
    "BufWritePost",
];

/// The `ui_options` keys one client's hooks report under.
#[derive(Default)]
struct Keys {
    mode: String,
    buffer: String,
    selections: String,
    search: String,
    ack: String,
}

/// What the reading thread gathers between two refreshes: the hooks'
/// reports, the status line, the menu and the info box.
#[derive(Default)]
pub(crate) struct Report {
    keys: Keys,
    /// The buffer as the last report had it, `None` before the first.
    buffer: Option<String>,
    /// Kakoune's `selections_desc` from the last report.
    selections: String,
    /// The mode from the latest report.
    mode: Mode,
    /// The mode's own name: `normal`, `insert`, `prompt`, `menu` and the
    /// others a key can open.
    mode_name: String,
    /// Kakoune's status line while it says anything: the prompt, a
    /// message, or the hints it offers, in the weights it drew them.
    pub(crate) prompt: Vec<StatusRun>,
    /// The character column in `prompt` its cursor stands on, while a
    /// prompt is open.
    pub(crate) prompt_cursor: Option<usize>,
    /// The pattern in the search register.
    search: String,
    menu: Vec<Vec<StatusRun>>,
    selected: usize,
    /// The style Kakoune shows the menu in: `prompt` and `search` belong
    /// to the status line, `inline` to the buffer's cursor.
    menu_style: String,
    info: Vec<StatusRun>,
    /// The style Kakoune shows the info box in: `prompt` by the status
    /// line, the others at the buffer's cursor.
    info_style: String,
    /// The highest number a command the client waits for has reported.
    pub(crate) acknowledged: u64,
}

impl Report {
    pub(crate) fn new(name: &str) -> Self {
        Report {
            keys: Keys {
                mode: option(name, MODE_OPTION),
                buffer: option(name, BUFFER_OPTION),
                selections: option(name, SELECTIONS_OPTION),
                search: option(name, SEARCH_OPTION),
                ack: option(name, ACK_OPTION),
            },
            ..Report::default()
        }
    }

    pub(crate) fn apply_ui(&mut self, message: &serde_json::Value) {
        let params = &message["params"];
        match message["method"].as_str().unwrap_or_default() {
            "set_ui_options" => {
                let options = &params[0];
                if let Some(mode) = options[&self.keys.mode].as_str() {
                    self.mode = mode_of(mode);
                    self.mode_name = mode.rsplit(':').next().unwrap_or_default().to_string();
                }
                if let Some(buffer) = options[&self.keys.buffer].as_str() {
                    self.buffer = Some(buffer.to_string());
                }
                if let Some(selections) = options[&self.keys.selections].as_str() {
                    self.selections = selections.to_string();
                }
                // The pattern goes through a buffer to be escaped, and a
                // buffer ends with a newline.
                if let Some(search) = options[&self.keys.search].as_str() {
                    self.search = search.trim_end_matches('\n').to_string();
                }
                if let Some(ack) = options[&self.keys.ack]
                    .as_str()
                    .and_then(|n| n.parse().ok())
                {
                    self.acknowledged = self.acknowledged.max(ack);
                }
            }
            "menu_show" => {
                self.menu = params[0]
                    .as_array()
                    .map(|items| items.iter().map(atoms).collect())
                    .unwrap_or_default();
                self.menu_style = style_of(params);
            }
            "menu_select" => self.selected = params[0].as_u64().unwrap_or(0) as usize,
            "menu_hide" => self.menu.clear(),
            "info_hide" => self.info.clear(),
            "info_show" => {
                self.info_style = style_of(params);
                self.info = atoms(&params[0]);
                if let Some(lines) = params[1].as_array() {
                    for line in lines {
                        self.info.push(StatusRun::plain("\n"));
                        self.info.extend(atoms(line));
                    }
                }
            }
            _ => {}
        }
    }

    /// Whether a key reaching the editor now would land somewhere the
    /// opener is not mapped: a prompt, a menu, or a key a command waits for.
    fn outside_the_mapped_modes(&self) -> bool {
        !matches!(self.mode_name.as_str(), "" | "normal" | "insert")
    }

    /// What the pane draws, once a report has come in.
    pub(crate) fn state(&self) -> Option<State> {
        let lines = split_lines(self.buffer.as_deref()?);
        let carets = parse_selections(self.selections.trim(), &lines);
        // A window always has a selection in it.
        if carets.is_empty() {
            return None;
        }
        let (status, status_cursor) = if self.prompt.iter().all(|run| run.text.is_empty()) {
            let mode = match self.mode {
                Mode::Normal => "normal",
                Mode::Insert => "insert",
            };
            (vec![StatusRun::plain(mode)], None)
        } else {
            (self.prompt.clone(), self.prompt_cursor)
        };
        // The menu and the info box float over the text; the status line
        // keeps the one row under it. Those of the prompt stand by the
        // status line, and the others at the buffer's cursor.
        let mut popup = Vec::new();
        let mut prompt_menu = Vec::new();
        let mut prompt_info = Vec::new();
        let menu = self.menu_rows();
        if matches!(self.menu_style.as_str(), "prompt" | "search") {
            prompt_menu = menu;
        } else {
            popup = menu;
        }
        if !self.info.is_empty() {
            let info = if self.info_style == "prompt" {
                &mut prompt_info
            } else {
                &mut popup
            };
            if !info.is_empty() {
                info.push(StatusRun::plain("\n"));
            }
            info.extend(self.info.iter().cloned());
        }
        Some(State {
            lines,
            carets,
            status,
            status_cursor,
            popup,
            prompt_menu,
            prompt_info,
            mode: self.mode,
            search: self.search.clone(),
        })
    }

    /// The menu's items around the selected one, one row each, the
    /// selected one marked.
    fn menu_rows(&self) -> Vec<StatusRun> {
        let mut rows = Vec::new();
        for (index, item) in self
            .menu
            .iter()
            .enumerate()
            .skip(self.selected.saturating_sub(3))
            .take(8)
        {
            if !rows.is_empty() {
                rows.push(StatusRun::plain("\n"));
            }
            rows.push(StatusRun::plain(if index == self.selected {
                "> "
            } else {
                "  "
            }));
            rows.extend(item.iter().cloned());
        }
        rows
    }
}

/// The style a `menu_show` or an `info_show` names in its last field.
fn style_of(params: &serde_json::Value) -> String {
    params
        .as_array()
        .and_then(|params| params.last())
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The reader's own `-e`, taken out of their arguments so it can run after
/// the setup. Kakoune keeps one `-e`, and a second would replace theirs.
pub(crate) fn split_client_init(args: &[String]) -> (Vec<String>, Option<String>) {
    let mut rest = Vec::with_capacity(args.len());
    let mut init = None;
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == "-e" {
            init = args.next().cloned();
        } else {
            rest.push(arg.clone());
        }
    }
    (rest, init)
}

/// What the client runs once its window is up: the reporting commands and
/// hooks, the opener's mappings, the cursor's place and a first report.
/// The reader's own `-e` runs last.
pub(crate) fn client_init(
    app: &str,
    place: Option<(usize, usize)>,
    theirs: Option<&str>,
) -> String {
    let mut init = SETUP
        .replace("@APP@", app)
        .replace("@LAST@", &LAST_LINE.to_string());
    for hook in REPORTING_HOOKS {
        init.push_str(&format!(
            "hook -group {app} global {hook} .* {app}-report\n"
        ));
    }
    // Kakoune counts lines and byte columns from one. `try` keeps a place
    // the buffer cannot hold from failing the rest of the setup.
    if let Some((row, byte)) = place {
        init.push_str(&format!(
            "try %{{ select {0}.{1},{0}.{1} }}\n",
            row + 1,
            byte + 1
        ));
    }
    init.push_str(&format!("{app}-report\n"));
    if let Some(theirs) = theirs {
        init.push_str(&format!("evaluate-commands {}\n", quote(theirs)));
    }
    init
}

/// The command that makes an edit and writes the file. Kakoune counts
/// lines and byte columns from one, and the end of a selection is inside it.
pub(crate) fn edit_command(edit: &Edit, app: &str) -> String {
    let line = edit.row + 1;
    let from = edit.bytes.start + 1;
    let to = edit.bytes.end.max(edit.bytes.start + 1);
    format!(
        "evaluate-commands -save-regs '\"' %{{ \
            set-register dquote {}; \
            select {line}.{from},{line}.{to}; \
            execute-keys R; \
            write -force; \
            {app}-report }}",
        quote(&edit.text),
    )
}

/// The mode a `ModeChange` parameter names: `push:normal:insert` is
/// insert, the last of the three.
fn mode_of(param: &str) -> Mode {
    if param.rsplit(':').next() == Some("normal") {
        Mode::Normal
    } else {
        Mode::Insert
    }
}

/// Runs `command` in the client, through the prompt the opener opens.
/// Where the editor is in a mode the opener is not mapped in, an Escape
/// leaves it first.
pub(crate) fn run(stdin: &Stdin, report: &Shared, command: &str) -> std::io::Result<()> {
    let leave = report
        .0
        .lock()
        .expect("the report")
        .outside_the_mapped_modes();
    write_keys(
        &mut *stdin.lock().expect("client stdin"),
        &[command_keys(command, leave)],
    )
}

/// `command` as the keys that type it into the opener's prompt and run it.
/// A `<` would open Kakoune's key notation, so it is spelled out.
fn command_keys(command: &str, leave: bool) -> String {
    let escape = if leave { "<esc>" } else { "" };
    format!("{escape}{OPENER}{}<ret>", command.replace('<', "<lt>"))
}

/// One line the JSON client wrote, without its line ending. Bytes that are
/// not UTF-8 — a buffer holding them is drawn as they are — are replaced
/// rather than ending the stream: one bad line would otherwise stop every
/// report after it while the editor kept running. `None` once the client
/// has closed its output.
pub(crate) fn read_ui_line(reader: &mut impl BufRead, raw: &mut Vec<u8>) -> Option<String> {
    raw.clear();
    match reader.read_until(b'\n', raw) {
        Ok(0) | Err(_) => None,
        Ok(_) => {
            let line = raw.strip_suffix(b"\n").unwrap_or(raw);
            let line = line.strip_suffix(b"\r").unwrap_or(line);
            Some(String::from_utf8_lossy(line).into_owned())
        }
    }
}

/// One JSON-RPC `keys` message. Kakoune reads the params as a flat array
/// of key names; an array of batches is refused.
pub(crate) fn write_keys(stdin: &mut impl Write, keys: &[String]) -> std::io::Result<()> {
    let params: Vec<String> = keys.iter().map(|key| json_string(key)).collect();
    writeln!(
        stdin,
        r#"{{"jsonrpc":"2.0","method":"keys","params":[{}]}}"#,
        params.join(",")
    )?;
    stdin.flush()
}

/// Kakoune's prompt, read off one `draw_status` message: the opening
/// character is in the first field and what has been typed after it in the
/// second. `None` for any other message, and an empty string for a status
/// line that holds no prompt. With an open prompt comes the character
/// column its cursor stands on: the third field counts it from the start
/// of the typing.
///
/// A message Kakoune puts on the status line stands there too, since that
/// is the same field an error is written to.
pub(crate) fn prompt_of(line: &str) -> Option<(Vec<StatusRun>, Option<usize>)> {
    let message: serde_json::Value = serde_json::from_str(line).ok()?;
    if message.get("method")?.as_str()? != "draw_status" {
        return None;
    }
    let params = message.get("params")?.as_array()?;
    let mut status = atoms(params.first()?);
    // Kakoune names the style of the line in the last field: `status` for
    // a message, and `command`, `prompt` and the like while one is open.
    // Most prompts are titled after their command (`pipe:`, `search:`),
    // so the style is what tells one apart. A build that sends no style
    // opens its prompts with one of the prompt characters.
    let opens_a_prompt = match params.get(5).and_then(serde_json::Value::as_str) {
        Some(style) => style != "status",
        None => status
            .first()
            .and_then(|run| run.text.chars().next())
            .is_some_and(|c| matches!(c, ':' | '/' | '?' | '|' | '!')),
    };
    if opens_a_prompt && let Some(typed) = params.get(2).and_then(serde_json::Value::as_u64) {
        let opening: usize = status.iter().map(|run| run.text.chars().count()).sum();
        let mut typing = atoms(params.get(1)?);
        drop_end_cell(&mut typing, typed as usize);
        status.extend(typing);
        // The typing keeps its blanks: a space just typed is the
        // prompt's, and dropping it would leave the line unchanged.
        return Some((status, Some(opening + typed as usize)));
    }
    trim_end(&mut status);
    Some((status, None))
}

/// Drops the blank cell Kakoune draws the cursor on once it stands past
/// the end of the typing. `cursor` counts characters into `typing`.
fn drop_end_cell(typing: &mut Vec<StatusRun>, cursor: usize) {
    let length: usize = typing.iter().map(|run| run.text.chars().count()).sum();
    if length != cursor + 1 {
        return;
    }
    if let Some(last) = typing.iter_mut().rev().find(|run| !run.text.is_empty())
        && last.text.ends_with(' ')
    {
        last.text.pop();
    }
    typing.retain(|run| !run.text.is_empty());
}

/// The runs of one drawn line, each with the weight its face named. Runs
/// of the same weight are merged, so a line of one weight is one run.
fn atoms(field: &serde_json::Value) -> Vec<StatusRun> {
    if let Some(text) = field.as_str() {
        return vec![StatusRun::plain(text)];
    }
    let Some(atoms) = field.as_array() else {
        return Vec::new();
    };
    let mut runs: Vec<StatusRun> = Vec::new();
    for atom in atoms {
        let Some(text) = atom.get("contents").and_then(serde_json::Value::as_str) else {
            continue;
        };
        let bold = atom
            .get("face")
            .and_then(|face| face.get("attributes"))
            .and_then(serde_json::Value::as_array)
            .is_some_and(|attributes| {
                attributes
                    .iter()
                    .any(|attribute| attribute.as_str() == Some("bold"))
            });
        match runs.last_mut() {
            Some(last) if last.bold == bold => last.text.push_str(text),
            _ => runs.push(StatusRun {
                text: text.to_string(),
                bold,
            }),
        }
    }
    runs
}

/// Drops the blanks Kakoune pads its status line out to the window's
/// width with; the pane is not that window and has no padding to keep.
fn trim_end(runs: &mut Vec<StatusRun>) {
    while let Some(last) = runs.last_mut() {
        let trimmed = last.text.trim_end();
        if trimmed.is_empty() {
            runs.pop();
            continue;
        }
        last.text.truncate(trimmed.len());
        break;
    }
}

/// The buffer's lines. A file ends with a newline, and the empty piece
/// after it is not a line of the buffer.
fn split_lines(text: &str) -> Vec<String> {
    let mut lines: Vec<String> = text.split('\n').map(str::to_string).collect();
    if lines.len() > 1 && lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines
}

/// Kakoune's `selections_desc`: space-separated `line.column,line.column`
/// pairs of anchor and cursor, both 1-based, the column counted in bytes,
/// and the cursor's own character inside the selection.
fn parse_selections(desc: &str, lines: &[String]) -> Vec<Caret> {
    let mut carets: Vec<Caret> = desc
        .split_whitespace()
        .filter_map(|one| {
            let (anchor, head) = one.split_once(',')?;
            let anchor = parse_position(anchor, lines)?;
            let head = parse_position(head, lines)?;
            // The end Kakoune reports is inside the selection and a pane
            // draws up to the cursor cell, so a selection that runs
            // backwards has to give its anchor the cell it covers.
            let anchor = if anchor > head {
                step_right(anchor, lines)
            } else {
                anchor
            };
            Some(Caret { anchor, head })
        })
        .collect();
    // Kakoune lists selections in the order they were made; drawing walks
    // the buffer, and an ordered list lets it stop looking.
    carets.sort_by_key(|caret| caret.span().unwrap_or((caret.head, caret.head)));
    carets
}

/// One `line.column` in Kakoune's coordinates, as a 0-based line and
/// character column.
fn parse_position(text: &str, lines: &[String]) -> Option<(usize, usize)> {
    let (line, column) = text.split_once('.')?;
    let line = line.parse::<usize>().ok()?.saturating_sub(1);
    let byte = column.parse::<usize>().ok()?.saturating_sub(1);
    let chars = lines.get(line).map_or(0, |text| char_column(text, byte));
    Some((line, chars))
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

/// A Kakoune string literal. Single quotes are the one thing that ends
/// one, and Kakoune reads a doubled quote as the character.
fn quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', "''"))
}

/// A JSON string literal, for the small messages written by hand here.
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A report for a client named `app`, and an option key of its.
    fn app() -> Report {
        Report::new("app")
    }

    fn set_ui_options(options: serde_json::Value) -> serde_json::Value {
        serde_json::json!({"method": "set_ui_options", "params": [options]})
    }

    #[test]
    fn a_line_that_is_not_utf8_does_not_end_the_stream() {
        let mut input: Vec<u8> = b"{\"method\":\"draw\",\"x\":\"a".to_vec();
        input.push(0xff);
        input.extend_from_slice(b"b\"}\r\n{\"method\":\"refresh\"}\n");
        let mut reader = std::io::Cursor::new(input);
        let mut raw = Vec::new();
        let first = read_ui_line(&mut reader, &mut raw).expect("the first line");
        assert!(first.contains("a\u{fffd}b"), "{first:?}");
        assert!(!first.ends_with('\r'));
        assert_eq!(
            read_ui_line(&mut reader, &mut raw).as_deref(),
            Some(r#"{"method":"refresh"}"#)
        );
        assert_eq!(read_ui_line(&mut reader, &mut raw), None);
    }

    #[test]
    fn the_readers_own_init_is_kept_apart_from_their_other_arguments() {
        let args: Vec<String> = ["-n", "-e", "set global tabstop 4", "-ro"]
            .map(String::from)
            .to_vec();
        let (rest, init) = split_client_init(&args);
        assert_eq!(rest, vec!["-n", "-ro"]);
        assert_eq!(init.as_deref(), Some("set global tabstop 4"));
        assert_eq!(
            split_client_init(&["-n".to_string()]),
            (vec!["-n".to_string()], None)
        );
    }

    #[test]
    fn the_readers_init_runs_after_the_setup() {
        let init = client_init("app", None, Some("echo it's mine"));
        let hooks = init.find("ModeChange").expect("the mode hook");
        let theirs = init
            .find("evaluate-commands 'echo it''s mine'")
            .expect("their init, quoted");
        assert!(hooks < theirs, "{init}");
    }

    #[test]
    fn the_setup_is_declared_under_the_clients_name() {
        let init = client_init("mine", None, None);
        assert!(!init.contains("@APP@"), "{init}");
        assert!(
            init.contains("hook -group mine global RawKey .* mine-report"),
            "{init}"
        );
        assert!(
            edit_command(
                &Edit {
                    row: 0,
                    bytes: 0..1,
                    text: "x".into()
                },
                "mine"
            )
            .contains("mine-report")
        );
    }

    #[test]
    fn the_cursor_opens_on_the_place_given_counted_from_one() {
        let init = client_init("app", Some((2, 4)), None);
        assert!(init.contains("select 3.5,3.5"), "{init}");
    }

    #[test]
    fn a_mode_change_names_the_mode_it_ends_in() {
        assert_eq!(mode_of("push:normal:insert"), Mode::Insert);
        assert_eq!(mode_of("pop:insert:normal"), Mode::Normal);
        assert_eq!(mode_of("normal"), Mode::Normal);
    }

    #[test]
    fn the_mode_is_read_from_the_ui_options_kakoune_sends() {
        let mut report = app();
        report.apply_ui(&set_ui_options(
            serde_json::json!({ "app_mode": "push:normal:insert", "other": "kept" }),
        ));
        assert_eq!(report.mode, Mode::Insert);
        // Options that do not name the mode leave it where it was.
        report.apply_ui(&set_ui_options(serde_json::json!({})));
        assert_eq!(report.mode, Mode::Insert);
    }

    #[test]
    fn options_reported_under_another_name_are_not_this_clients() {
        let mut report = app();
        report.apply_ui(&set_ui_options(
            serde_json::json!({ "other_mode": "push:normal:insert" }),
        ));
        assert_eq!(report.mode, Mode::Normal);
    }

    #[test]
    fn a_report_in_the_ui_options_becomes_the_state_the_pane_draws() {
        let mut report = app();
        assert!(
            report.state().is_none(),
            "nothing to draw before the first report"
        );
        report.apply_ui(&set_ui_options(
            serde_json::json!({ "app_buffer": "- one\ntwo\n", "app_selections": "2.2,2.2", "app_search": "o\n" }),
        ));
        let state = report.state().expect("a state");
        assert_eq!(state.lines, vec!["- one", "two"]);
        assert_eq!(state.carets, vec![Caret::at(1, 1)]);
        assert_eq!(
            state.search, "o",
            "the newline the escaping buffer adds is not part of the pattern"
        );
    }

    #[test]
    fn a_write_is_acknowledged_by_the_highest_number_reported() {
        let mut report = app();
        for ack in ["2", "1"] {
            report.apply_ui(&set_ui_options(serde_json::json!({ "app_ack": ack })));
        }
        assert_eq!(report.acknowledged, 2);
    }

    #[test]
    fn a_command_is_typed_into_the_prompt_the_opener_opens() {
        assert_eq!(
            command_keys("select 1.1,1.1", false),
            format!("{OPENER}select 1.1,1.1<ret>")
        );
        // A `<` typed as it is would start a key name.
        assert!(command_keys("echo <a>", false).contains("echo <lt>a>"));
    }

    #[test]
    fn a_command_sent_from_a_prompt_or_a_menu_leaves_it_first() {
        let mut report = app();
        for (mode, leaves) in [
            ("push:normal:prompt", true),
            ("pop:prompt:insert", false),
            ("pop:insert:normal", false),
            ("push:normal:menu", true),
        ] {
            report.apply_ui(&set_ui_options(serde_json::json!({ "app_mode": mode })));
            assert_eq!(report.outside_the_mapped_modes(), leaves, "{mode}");
        }
    }

    #[test]
    fn a_buffers_trailing_newline_does_not_add_an_empty_line() {
        assert_eq!(split_lines("one\ntwo\n"), vec!["one", "two"]);
        // A file with no final newline keeps every line it has.
        assert_eq!(split_lines("one\ntwo"), vec!["one", "two"]);
        // An empty buffer is one empty line, which is what it shows.
        assert_eq!(split_lines(""), vec![""]);
    }

    #[test]
    fn a_bare_cursor_reads_as_one_caret_with_no_selection() {
        let buffer = split_lines("alpha beta\n");
        assert_eq!(parse_selections("1.1,1.1", &buffer), vec![Caret::at(0, 0)]);
    }

    #[test]
    fn kakoune_counts_from_one_and_the_pane_counts_from_zero() {
        let buffer = split_lines("alpha beta\ngamma delta\n");
        assert_eq!(
            parse_selections("2.3,2.7", &buffer),
            vec![Caret {
                anchor: (1, 2),
                head: (1, 6)
            }]
        );
    }

    #[test]
    fn every_cursor_kakoune_reports_becomes_one_the_pane_draws() {
        let buffer = split_lines("alpha\nbeta\ngamma\n");
        let carets = parse_selections("1.1,1.3 3.2,3.4", &buffer);
        assert_eq!(
            carets,
            vec![
                Caret {
                    anchor: (0, 0),
                    head: (0, 2)
                },
                Caret {
                    anchor: (2, 1),
                    head: (2, 3)
                }
            ]
        );
    }

    #[test]
    fn selections_come_back_in_the_order_the_buffer_reads_them() {
        let buffer = split_lines("alpha\nbeta\ngamma\n");
        let carets = parse_selections("3.1,3.2 1.1,1.2", &buffer);
        assert_eq!(carets[0].head.0, 0);
        assert_eq!(carets[1].head.0, 2);
    }

    #[test]
    fn a_selection_made_backwards_keeps_the_character_its_anchor_covers() {
        let buffer = split_lines("alpha beta\n");
        // Anchor on column 6, cursor back on column 1: Kakoune has the
        // anchor's own character inside the selection.
        assert_eq!(
            parse_selections("1.6,1.1", &buffer),
            vec![Caret {
                anchor: (0, 6),
                head: (0, 0)
            }]
        );
    }

    #[test]
    fn a_column_past_the_end_of_a_line_lands_on_its_last_boundary() {
        let buffer = split_lines("ab\n");
        assert_eq!(parse_selections("1.9,1.9", &buffer), vec![Caret::at(0, 2)]);
    }

    #[test]
    fn a_byte_column_becomes_the_character_column_the_pane_draws_in() {
        // Kakoune counts bytes, so a column after a multi-byte character
        // is a larger number than the character it names.
        let buffer = split_lines("äö x\n");
        assert_eq!(parse_selections("1.5,1.5", &buffer), vec![Caret::at(0, 2)]);
    }

    #[test]
    fn a_byte_inside_a_character_counts_the_character_as_passed() {
        assert_eq!(char_column("zé!", 2), 2);
        assert_eq!(char_column("zé", 9), 2);
    }

    #[test]
    fn a_step_right_wraps_at_a_lines_end_and_stops_at_the_last() {
        let lines = vec!["ab".to_string(), "c".to_string()];
        assert_eq!(step_right((0, 1), &lines), (0, 2));
        assert_eq!(step_right((0, 2), &lines), (1, 0));
        assert_eq!(step_right((1, 1), &lines), (1, 1));
    }

    #[test]
    fn text_kakoune_would_read_as_notation_is_quoted_before_it_is_sent() {
        assert_eq!(quote("/tmp/plain"), "'/tmp/plain'");
        assert_eq!(quote("it's here"), "'it''s here'");
    }

    #[test]
    fn a_key_is_sent_as_one_flat_array_of_names() {
        let mut written = Vec::new();
        write_keys(&mut written, &["w".to_string(), "<esc>".to_string()]).expect("write");
        let text = String::from_utf8(written).expect("utf8");
        assert!(text.contains(r#""method":"keys""#), "{text}");
        assert!(text.contains(r#""params":["w","<esc>"]"#), "{text}");
    }

    fn status(line: &str) -> Vec<StatusRun> {
        prompt_of(line).expect("a status line").0
    }

    fn draw_status(status: &str, mode: &str) -> String {
        draw_status_styled(status, mode, "status")
    }

    fn draw_status_styled(status: &str, mode: &str, style: &str) -> String {
        draw_status_at(status, mode, 0, style)
    }

    fn draw_status_at(status: &str, mode: &str, cursor: usize, style: &str) -> String {
        format!(
            r#"{{"jsonrpc":"2.0","method":"draw_status","params":[{status},{mode},{cursor},[],{{}},"{style}"]}}"#
        )
    }

    /// A `menu_show` as Kakoune sends it: items, anchor, two faces, style.
    fn menu_show(items: &[&str], style: &str) -> serde_json::Value {
        let items: Vec<String> = items
            .iter()
            .map(|item| format!("[{}]", atom(item, false)))
            .collect();
        let line = format!(
            r#"{{"method":"menu_show","params":[[{}],{{"line":0,"column":0}},{{}},{{}},"{style}"]}}"#,
            items.join(",")
        );
        serde_json::from_str(&line).expect("json")
    }

    /// An `info_show` as Kakoune sends it: title, content, anchor, face, style.
    fn info_show(text: &str, style: &str) -> serde_json::Value {
        let line = format!(
            r#"{{"method":"info_show","params":[[{}],[],{{"line":0,"column":0}},{{}},"{style}"]}}"#,
            atom(text, false)
        );
        serde_json::from_str(&line).expect("json")
    }

    fn text(runs: &[StatusRun]) -> String {
        runs.iter().map(|run| run.text.as_str()).collect()
    }

    fn atom(text: &str, bold: bool) -> String {
        let attributes = if bold { r#"["bold"]"# } else { "[]" };
        format!(r#"{{"face":{{"attributes":{attributes}}},"contents":"{text}"}}"#)
    }

    #[test]
    fn a_hints_keys_keep_the_weight_kakoune_drew_them_at() {
        // Kakoune writes the key of a hint bold and its name plain.
        let line = draw_status(
            &format!("[{},{}]", atom("d", true), atom(":delete", false)),
            "[]",
        );
        assert_eq!(
            status(&line),
            vec![
                StatusRun {
                    text: "d".to_string(),
                    bold: true
                },
                StatusRun::plain(":delete")
            ]
        );
    }

    /// A report with a buffer in it, so it has a state to draw.
    fn reported() -> Report {
        Report {
            buffer: Some("alpha\n".to_string()),
            selections: "1.1,1.1".to_string(),
            ..app()
        }
    }

    #[test]
    fn a_completion_menu_floats_instead_of_lengthening_the_status_line() {
        let mut report = reported();
        report.apply_ui(&menu_show(&["alpha", "beta"], "inline"));
        let state = report.state().expect("a state");
        assert_eq!(state.status.len(), 1);
        assert!(!state.status[0].text.contains('\n'), "{:?}", state.status);
        let popup: String = state.popup.iter().map(|run| run.text.as_str()).collect();
        assert!(
            popup.contains("alpha") && popup.contains("beta"),
            "{popup:?}"
        );
        assert_eq!(popup.matches('\n').count(), 1, "{popup:?}");
    }

    #[test]
    fn a_menu_taken_down_leaves_no_popup_behind() {
        let mut report = reported();
        for style in ["inline", "prompt"] {
            report.apply_ui(&menu_show(&["alpha"], style));
            report.apply_ui(
                &serde_json::from_str(r#"{"method":"menu_hide","params":[]}"#).expect("json"),
            );
            let state = report.state().expect("a state");
            assert!(
                state.popup.is_empty() && state.prompt_menu.is_empty(),
                "{style}"
            );
        }
    }

    #[test]
    fn a_prompts_menu_stands_apart_from_the_buffers_popup() {
        let mut report = reported();
        report.apply_ui(&menu_show(&["edit", "echo"], "prompt"));
        let state = report.state().expect("a state");
        assert!(state.popup.is_empty(), "{:?}", state.popup);
        let menu = text(&state.prompt_menu);
        assert!(menu.contains("edit") && menu.contains("echo"), "{menu:?}");
    }

    #[test]
    fn a_search_menu_belongs_to_the_prompt_too() {
        let mut report = reported();
        report.apply_ui(&menu_show(&["alpha"], "search"));
        assert!(text(&report.state().expect("a state").prompt_menu).contains("alpha"));
    }

    #[test]
    fn an_info_box_goes_where_its_style_puts_it() {
        let mut report = reported();
        report.apply_ui(&info_show("edit <filename>", "prompt"));
        let state = report.state().expect("a state");
        assert!(state.popup.is_empty(), "{:?}", state.popup);
        assert!(text(&state.prompt_info).contains("edit <filename>"));
        report.apply_ui(&info_show("a word", "inline"));
        let state = report.state().expect("a state");
        assert!(state.prompt_info.is_empty(), "{:?}", state.prompt_info);
        assert!(text(&state.popup).contains("a word"));
    }

    #[test]
    fn a_prompt_reports_the_column_its_cursor_stands_on() {
        // Kakoune counts the cursor from the start of the typing; the
        // opening character stands before it.
        let line = draw_status_at(
            &format!("[{}]", atom(":", false)),
            &format!("[{}]", atom("edit", false)),
            2,
            "command",
        );
        assert_eq!(prompt_of(&line).expect("a status line").1, Some(3));
    }

    #[test]
    fn a_space_typed_at_the_end_of_a_prompt_is_kept() {
        // Kakoune draws the cursor past the end on a blank cell of its own.
        let typing = format!("[{},{}]", atom("echo ", false), atom(" ", false));
        let line = draw_status_at(&format!("[{}]", atom(":", false)), &typing, 5, "command");
        let (runs, cursor) = prompt_of(&line).expect("a status line");
        assert_eq!(text(&runs), ":echo ");
        assert_eq!(cursor, Some(6));
    }

    #[test]
    fn a_blank_inside_the_typing_is_kept_where_the_cursor_left_it() {
        let typing = format!(
            "[{},{},{}]",
            atom("a", false),
            atom(" ", false),
            atom("  ", false)
        );
        let line = draw_status_at(&format!("[{}]", atom(":", false)), &typing, 1, "command");
        assert_eq!(text(&prompt_of(&line).expect("a status line").0), ":a   ");
    }

    #[test]
    fn a_message_on_the_status_line_has_no_cursor() {
        let line = draw_status(&format!("[{}]", atom("2 lines changed", false)), "[]");
        assert_eq!(prompt_of(&line).expect("a status line").1, None);
    }

    #[test]
    fn the_cursor_of_an_open_prompt_reaches_the_state() {
        let mut report = reported();
        report.prompt = vec![StatusRun::plain(":ed")];
        report.prompt_cursor = Some(3);
        assert_eq!(report.state().expect("a state").status_cursor, Some(3));
        report.prompt = Vec::new();
        report.prompt_cursor = None;
        assert_eq!(report.state().expect("a state").status_cursor, None);
    }

    #[test]
    fn a_run_of_one_weight_comes_through_as_one_run() {
        let line = draw_status(
            &format!("[{},{}]", atom("no", false), atom("thing", false)),
            "[]",
        );
        assert_eq!(status(&line), vec![StatusRun::plain("nothing")]);
    }

    #[test]
    fn the_blanks_kakoune_pads_its_line_out_with_are_dropped() {
        let line = draw_status(&format!("[{}]", atom("done    ", false)), "[]");
        assert_eq!(status(&line), vec![StatusRun::plain("done")]);
    }

    #[test]
    fn a_prompt_carries_what_has_been_typed_into_it() {
        // The opening character is in the first field and the typing in
        // the second.
        let line = draw_status_styled(
            &format!("[{}]", atom(":", true)),
            &format!("[{}]", atom("wq", false)),
            "command",
        );
        assert_eq!(
            status(&line),
            vec![
                StatusRun {
                    text: ":".to_string(),
                    bold: true
                },
                StatusRun::plain("wq")
            ]
        );
    }

    #[test]
    fn a_prompt_titled_after_its_command_carries_its_typing() {
        let line = draw_status_styled(
            &format!("[{}]", atom("pipe:", false)),
            &format!("[{}]", atom("sort", false)),
            "prompt",
        );
        let text: String = status(&line).iter().map(|run| run.text.as_str()).collect();
        assert_eq!(text, "pipe:sort");
    }

    #[test]
    fn a_status_that_opens_no_prompt_leaves_the_mode_line_alone() {
        // The second field is the mode line; it is taken only as the tail
        // of a prompt.
        let line = draw_status(
            &format!("[{}]", atom("2 lines changed", false)),
            &format!("[{}]", atom("file.txt 1:1", false)),
        );
        assert_eq!(status(&line), vec![StatusRun::plain("2 lines changed")]);
    }

    #[test]
    fn a_message_that_is_not_a_status_line_is_not_one() {
        assert!(prompt_of(r#"{"jsonrpc":"2.0","method":"draw","params":[]}"#).is_none());
        assert!(prompt_of("not json at all").is_none());
    }

    #[test]
    fn a_quotation_mark_in_a_key_name_does_not_end_the_json_string() {
        assert_eq!(json_string(r#"a"b"#), r#""a\"b""#);
    }
}
