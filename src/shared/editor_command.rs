//! The `editor` setting: which program a file opens in, and how its
//! command line is read.

use std::ffi::OsString;
use std::path::Path;

/// Which editor a configuration file opens in.
///
/// Kakoune and Neovim have no window of their own and are run inside the
/// message pane; every other program brings its own window and is spawned
/// on the file. Which one a command line names is read off the program's
/// file name, so a full path to either editor is recognized as readily as
/// the bare name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorChoice {
    /// The built-in editor with Standard bindings.
    Builtin,
    /// Built-in editor with Emacs bindings.
    Emacs,
    /// A headless Kakoune session drawn in the pane.
    Kakoune(EditorCommand),
    /// A headless Neovim instance drawn in the pane.
    Neovim(EditorCommand),
    /// A program spawned on the file, with its own window.
    External(EditorCommand),
}

impl EditorChoice {
    /// Reads the editor choice and accepts earlier built-in names.
    pub fn parse(line: Option<&str>) -> Self {
        let Some(line) = line else { return Self::Builtin };
        let line = line.trim();
        if line.is_empty() || matches!(line, "internal-standard" | "standard-internal") {
            return Self::Builtin;
        }
        if matches!(line, "emacs-internal" | "internal-emacs") {
            return Self::Emacs;
        }
        let Some(command) = EditorCommand::parse(line) else { return Self::Builtin };
        match in_pane_editor(&command.program) {
            Some(InPane::Kakoune) => Self::Kakoune(command),
            Some(InPane::Neovim) => Self::Neovim(command),
            None => Self::External(command),
        }
    }
}

/// The two editors that run inside the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InPane {
    Kakoune,
    Neovim,
}

/// Which of them a program is, read off the file name at the end of the
/// path. `kak`, `/opt/homebrew/bin/nvim` and `nvim.appimage` all name one;
/// `kitty`, which is what runs one of them in a window, does not.
fn in_pane_editor(program: &str) -> Option<InPane> {
    let name = Path::new(program).file_name()?.to_str()?;
    // An extension is what tells `nvim.appimage` from `nvim`, and neither
    // editor's own name has one.
    let stem = name.split_once('.').map_or(name, |(stem, _)| stem);
    match stem {
        name if name.ends_with("kak") => Some(InPane::Kakoune),
        name if name.ends_with("nvim") => Some(InPane::Neovim),
        // The names each editor is written out by, which no binary is
        // called but a configuration file may well say.
        "kakoune" => Some(InPane::Kakoune),
        "neovim" => Some(InPane::Neovim),
        _ => None,
    }
}

/// A configured editor: the program to run plus its fixed arguments. The
/// file being edited goes where `{}` appears among them, or last when it
/// does not appear at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditorCommand {
    pub program: String,
    args: Vec<String>,
}

impl EditorCommand {
    /// The fixed arguments, without the file. An editor run inside the
    /// pane opens the file itself, so it takes these as they were written.
    pub fn args(&self) -> &[String] {
        &self.args
    }

    /// Splits a command line into program and arguments. Double-quoted
    /// runs stay together, so an argument may contain spaces. `None` when
    /// the line holds no program.
    pub fn parse(line: &str) -> Option<Self> {
        let mut words = split_words(line).into_iter();
        let program = words.next()?;
        Some(Self { program, args: words.collect() })
    }

    /// The arguments to run for `path`.
    pub fn args_for(&self, path: &Path) -> Vec<OsString> {
        let mut out: Vec<OsString> = Vec::with_capacity(self.args.len() + 1);
        let mut substituted = false;
        for arg in &self.args {
            match arg.split_once("{}") {
                Some((before, after)) => {
                    substituted = true;
                    let mut arg = OsString::from(before);
                    arg.push(path);
                    arg.push(after);
                    out.push(arg);
                }
                None => out.push(OsString::from(arg)),
            }
        }
        if !substituted {
            out.push(path.into());
        }
        out
    }
}

/// Whitespace-separated words, with double quotes grouping a run into one
/// word. A quote is a grouping character only, never part of the word.
fn split_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut open = false;
    let mut started = false;
    for c in line.chars() {
        match c {
            '"' => {
                open = !open;
                started = true;
            }
            c if c.is_whitespace() && !open => {
                if started {
                    words.push(std::mem::take(&mut word));
                    started = false;
                }
            }
            c => {
                word.push(c);
                started = true;
            }
        }
    }
    if started {
        words.push(word);
    }
    words
}

