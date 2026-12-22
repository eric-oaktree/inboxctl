//! Persistence for where each view was left: the cursor and scroll of the
//! editors, the Help window's topic and scroll, and how far into each
//! recently opened message the reader got.
//!
//! Like the window geometry and the folder tree's state, a reading position
//! is what the reader did rather than something they configured, so it lives
//! in its own file and is replaced atomically.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::shared::config_file;
use crate::shared::dirs::app_config_dir;

/// Messages whose reading position is kept, least recently opened first.
/// Beyond this the oldest are dropped: the file stays small, and a position
/// nobody has returned to in a thousand messages is not one worth keeping.
const MESSAGE_LIMIT: usize = 1000;

/// The key of the view whose text is written this session and gone the
/// next, so its position is remembered while the app runs and not written
/// to the file — a row in yesterday's log names nothing in today's.
const DEBUG_KEY: &str = "debug";

/// A place in a text view: where the cursor sat, and the scroll offset in
/// points that had it on screen.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct Spot {
    #[serde(default)]
    pub row: usize,
    #[serde(default)]
    pub col: usize,
    #[serde(default)]
    pub scroll: f64,
}

/// Where a message was left: how far its body was read, and where the
/// cursor sat in its source.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct MessageSpot {
    pub id: i64,
    #[serde(default)]
    pub body: f64,
    #[serde(default)]
    pub source: Option<Spot>,
}

/// The Help window's place: the topic by name, so a reordered or renamed
/// table of contents costs the scroll rather than opening the wrong page.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct HelpSpot {
    #[serde(default)]
    pub topic: String,
    #[serde(default)]
    pub scroll: f64,
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct ViewState {
    /// Keyed by the view: `rules`, `display-rules`, `settings`,
    /// `shortcuts`, `debug`.
    #[serde(default)]
    editors: BTreeMap<String, Spot>,
    #[serde(default)]
    help: Option<HelpSpot>,
    /// Recently opened messages, least recently opened first.
    #[serde(default)]
    messages: Vec<MessageSpot>,
}

impl ViewState {
    pub fn editor(&self, key: &str) -> Option<Spot> {
        self.editors.get(key).copied()
    }

    pub fn set_editor(&mut self, key: &str, spot: Spot) {
        self.editors.insert(key.to_string(), spot);
    }

    pub fn help(&self) -> Option<&HelpSpot> {
        self.help.as_ref()
    }

    pub fn set_help(&mut self, topic: String, scroll: f64) {
        self.help = Some(HelpSpot { topic, scroll });
    }

    pub fn message(&self, id: i64) -> Option<MessageSpot> {
        self.messages.iter().find(|spot| spot.id == id).copied()
    }

    /// How far the message's body was read. Recording touches the message,
    /// so the ones being read are the ones the file keeps.
    pub fn set_message_body(&mut self, id: i64, scroll: f64) {
        self.entry(id).body = scroll;
    }

    /// Where the cursor sat in the message's source.
    pub fn set_message_source(&mut self, id: i64, spot: Spot) {
        self.entry(id).source = Some(spot);
    }

    /// The message's entry, moved to the newest end — and made, dropping
    /// the oldest entries, when the message has none yet.
    fn entry(&mut self, id: i64) -> &mut MessageSpot {
        let existing = self.messages.iter().position(|spot| spot.id == id);
        let spot = match existing {
            Some(index) => self.messages.remove(index),
            None => MessageSpot { id, ..MessageSpot::default() },
        };
        if self.messages.len() >= MESSAGE_LIMIT {
            let excess = self.messages.len() + 1 - MESSAGE_LIMIT;
            self.messages.drain(..excess);
        }
        self.messages.push(spot);
        self.messages.last_mut().expect("just pushed")
    }

    /// The state as it is written: everything but the views whose text does
    /// not outlive the session.
    fn persisted(&self) -> ViewState {
        let mut state = self.clone();
        state.editors.remove(DEBUG_KEY);
        state
    }
}

pub(super) fn load_default() -> Result<ViewState, Box<dyn Error>> {
    load(&state_path()?)
}

pub(super) fn save_default(state: &ViewState) -> Result<(), Box<dyn Error>> {
    save(&state_path()?, state)
}

fn state_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_config_dir()?.join("views.toml"))
}

fn load(path: &Path) -> Result<ViewState, Box<dyn Error>> {
    Ok(config_file::load_toml(path)?.unwrap_or_default())
}

fn save(path: &Path, state: &ViewState) -> Result<(), Box<dyn Error>> {
    config_file::save_toml(path, &state.persisted())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_through_toml() {
        let mut expected = ViewState::default();
        expected.set_editor("rules", Spot { row: 12, col: 3, scroll: 240.0 });
        expected.set_help("Rules".to_string(), 96.5);
        expected.set_message_body(41, 180.0);
        expected.set_message_source(41, Spot { row: 4, col: 0, scroll: 0.0 });
        let encoded = toml::to_string(&expected).expect("state should encode");
        let decoded = toml::from_str::<ViewState>(&encoded).expect("state should decode");
        assert_eq!(decoded, expected);
    }

    #[test]
    fn the_session_only_view_is_not_written() {
        let mut state = ViewState::default();
        state.set_editor(DEBUG_KEY, Spot { row: 900, col: 0, scroll: 8000.0 });
        state.set_editor("settings", Spot::default());
        let written = state.persisted();
        assert_eq!(written.editor(DEBUG_KEY), None);
        assert_eq!(written.editor("settings"), Some(Spot::default()));
        // The running session still has it.
        assert!(state.editor(DEBUG_KEY).is_some());
    }

    #[test]
    fn reading_a_message_again_moves_it_to_the_newest_end() {
        let mut state = ViewState::default();
        state.set_message_body(1, 10.0);
        state.set_message_body(2, 20.0);
        state.set_message_body(1, 30.0);
        let ids: Vec<i64> = state.messages.iter().map(|spot| spot.id).collect();
        assert_eq!(ids, vec![2, 1]);
        assert_eq!(state.message(1).map(|spot| spot.body), Some(30.0));
    }

    #[test]
    fn the_oldest_messages_fall_off_the_end() {
        let mut state = ViewState::default();
        for id in 0..(MESSAGE_LIMIT as i64 + 5) {
            state.set_message_body(id, id as f64);
        }
        assert_eq!(state.messages.len(), MESSAGE_LIMIT);
        assert_eq!(state.message(0), None);
        assert_eq!(state.message(4), None);
        assert!(state.message(5).is_some());
        assert!(state.message(MESSAGE_LIMIT as i64 + 4).is_some());
    }
}
