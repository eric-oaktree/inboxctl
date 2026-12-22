//! Kakoune behind the pane. The `kak-integration` crate runs it and reads
//! what it reports; this module hands that over as the pane's channels and
//! carries the keys the pane sends on its own account.

use std::error::Error;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;

use kak_integration as kak;

use super::super::editor_command::EditorCommand;

use super::{BackendState, Caret, Channels, Gone, KeySender, Mode, PendingEdit, StatusRun, Wake};

/// Kakoune's keys for what the pane asks of either editor. It has no
/// notation for Command, so those chords stop at the window.
pub const DIALECT: super::Dialect = super::Dialect {
    notation: &super::keys::KAKOUNE,
    select_all: &["<esc>", "%"],
    undo: &["<esc>", "u"],
    redo: &["<esc>", "U"],
    save: &["<esc>", ":", "w", "<ret>"],
    command_chords: false,
};

pub fn start(
    command: &EditorCommand,
    path: &Path,
    place: Option<(usize, usize)>,
    wake: Wake,
) -> Result<Channels, Box<dyn Error>> {
    let (states_tx, states_rx) = mpsc::channel::<BackendState>();
    let alive = Arc::new(AtomicBool::new(true));
    let report_wake = wake.clone();
    let exit_alive = alive.clone();
    // The program as it was written: a bare name is looked up on PATH, and
    // a full path is what a window whose PATH does not carry the editor
    // needs in order to find it at all. The reader's own `kakrc` is
    // loaded: running their Kakoune, with their bindings and their
    // plugins, is the point of naming it.
    let client = kak::Options::new(&command.program, path)
        .args(command.args())
        .place(place)
        .name(super::super::APP_NAME)
        .configure(|command| {
            super::super::login_env::apply(command);
        })
        .start(
            move |state| {
                if states_tx.send(backend_state(state)).is_ok() {
                    report_wake();
                }
            },
            move || {
                exit_alive.store(false, Ordering::Relaxed);
                wake();
            },
        )?;

    let keys = client.clone();
    let select = client.clone();
    let resize = client.clone();
    let paste = client.clone();
    let edit = client.clone();
    let write = client.clone();
    Ok(Channels {
        resize: Some(Box::new(move |rows, columns| resize.resize(rows, columns))),
        select: Some(Box::new(move |caret: Caret| {
            let _ = select.select(kak::Caret { anchor: caret.anchor, head: caret.head });
        })),
        keys: KeySender::new(move |sent| keys.keys(sent).map_err(|_| Gone)),
        states: states_rx,
        alive,
        stop: Some(Box::new(move || client.stop())),
        // Pasting is Kakoune's own, one undo step, wherever the mode puts it.
        paste: Some(Box::new(move |text: &str, _mode: Mode| paste.paste(text))),
        edit: Some(Box::new(move |pending: &PendingEdit| {
            edit.edit(&kak::Edit {
                row: pending.row,
                bytes: pending.bytes.clone(),
                text: pending.text.clone(),
            })
        })),
        write: Some(Box::new(move || write.write())),
    })
}

/// A Kakoune report as what the pane draws.
fn backend_state(state: kak::State) -> BackendState {
    let runs = |runs: Vec<kak::StatusRun>| {
        runs.into_iter().map(|run| StatusRun { text: run.text, bold: run.bold }).collect()
    };
    BackendState {
        lines: state.lines,
        carets: state
            .carets
            .into_iter()
            .map(|caret| Caret { anchor: caret.anchor, head: caret.head })
            .collect(),
        selections: None,
        status: runs(state.status),
        status_cursor: state.status_cursor,
        popup: runs(state.popup),
        prompt_menu: runs(state.prompt_menu),
        prompt_info: runs(state.prompt_info),
        mode: match state.mode {
            kak::Mode::Normal => Mode::Normal,
            kak::Mode::Insert => Mode::Insert,
        },
        search: state.search,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::thread;
    use std::time::{Duration, Instant};

    #[test]
    fn a_report_keeps_its_cursors_weights_mode_and_prompt() {
        let state = backend_state(kak::State {
            lines: vec!["alpha".to_string()],
            carets: vec![kak::Caret { anchor: (0, 1), head: (0, 3) }],
            status: vec![kak::StatusRun { text: ":ed".to_string(), bold: true }],
            status_cursor: Some(2),
            popup: Vec::new(),
            prompt_menu: vec![kak::StatusRun::plain("> edit")],
            prompt_info: vec![kak::StatusRun::plain("edit <filename>")],
            mode: kak::Mode::Insert,
            search: "al".to_string(),
        });
        assert_eq!(state.carets[0].span(), Some(((0, 1), (0, 3))));
        assert!(state.status[0].bold);
        assert_eq!(state.mode, Mode::Insert);
        assert_eq!(state.selections, None, "Kakoune's selections are its carets");
        assert_eq!(state.status_cursor, Some(2));
        assert!(state.popup.is_empty(), "the prompt's boxes stay apart from the buffer's");
        assert_eq!(state.prompt_menu, vec![StatusRun { text: "> edit".to_string(), bold: false }]);
        assert_eq!(state.prompt_info, vec![StatusRun { text: "edit <filename>".to_string(), bold: false }]);
    }

    /// The last report once they stop coming for a moment.
    fn settle(channels: &Channels) -> BackendState {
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
        last.expect("a report from kakoune")
    }

    /// The pane closes by dropping the channels, which kills the client.
    /// What was typed and never written has to reach the file anyway.
    #[test]
    #[ignore]
    fn dropping_the_channels_writes_what_was_typed() {
        let dir = std::env::temp_dir().join(format!("inboxctl-close-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "ab\n").expect("write");
        let editor = EditorCommand::parse("kak").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start kakoune");
        settle(&channels);
        for key in ["i", "X", "<esc>"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        // Give the keys time to land before the close takes the client.
        thread::sleep(Duration::from_millis(400));
        drop(channels);
        let saved = std::fs::read_to_string(&file).expect("read the file");
        assert!(saved.starts_with("Xab"), "the file kept the edit: {saved:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Types a phrase through the same encoding a key press goes through,
    /// one press per message, the space among them.
    #[test]
    #[ignore]
    fn a_phrase_typed_one_press_at_a_time_keeps_its_spaces() {
        use super::super::keys::{Stroke, StrokeKey};
        let dir = std::env::temp_dir().join(format!("inboxctl-phrase-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("message.md");
        std::fs::write(&file, "").expect("write");
        let editor = EditorCommand::parse("kak").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start kakoune");
        settle(&channels);
        for c in "ihello world".chars() {
            let stroke = Stroke { key: StrokeKey::Char(c), ctrl: false, alt: false, shift: false };
            channels.keys.send(vec![stroke.kakoune()]).expect("send");
            thread::sleep(Duration::from_millis(12));
        }
        assert_eq!(settle(&channels).lines, vec!["hello world"], "every press reached the buffer");
        drop(channels);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore]
    fn quitting_the_editor_ends_it() {
        let dir = std::env::temp_dir().join(format!("inboxctl-quit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let file = dir.join("rules.txt");
        std::fs::write(&file, "alpha\n").expect("write");
        let editor = EditorCommand::parse("kak").expect("command");
        let channels = start(&editor, &file, None, Arc::new(|| {})).expect("start kakoune");
        settle(&channels);
        for key in [":", "q", "<ret>"] {
            channels.keys.send(vec![key.to_string()]).expect("send");
        }
        let deadline = Instant::now() + Duration::from_secs(8);
        while channels.alive.load(Ordering::Relaxed) {
            assert!(Instant::now() < deadline, "the editor was still running after `:q`");
            thread::sleep(Duration::from_millis(50));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
