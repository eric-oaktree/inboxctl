//! Persistence for folder-tree presentation state.
//!
//! Folder expansion and user ordering are application state rather than
//! account configuration, so they live in the state directory and not
//! beside the config file: this file is replaced atomically and in whole
//! whenever the reader changes a fold or an order, and would eat anything
//! written into it by hand.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::shared::config_file;
use crate::shared::dirs::app_state_dir;

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct FolderState {
    #[serde(default)]
    pub collapsed: Vec<String>,
    #[serde(default)]
    pub order: Vec<String>,
    /// What the reader hid or ignored from the folder pane, per account.
    /// A file written before the pane could do either holds no table
    /// here and loads as an empty one.
    #[serde(default)]
    pub accounts: BTreeMap<String, AccountFolders>,
    /// Whether the pane draws the hidden folders anyway, which is how a
    /// hidden folder is reached to be put back. Off is the state a file
    /// written before this key loads with.
    #[serde(default)]
    pub show_hidden: bool,
}

/// One account's folders that leave the pane, or leave synchronization
/// altogether. Both name folders the way the server spells them, so a
/// path here is compared to a discovered path and never to a glob.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
pub(super) struct AccountFolders {
    /// Synchronized like any other folder, and left out of the pane.
    #[serde(default)]
    pub hidden: Vec<String>,
    /// Never synchronized, so its mail never reaches the store.
    #[serde(default)]
    pub ignored: Vec<String>,
}

impl FolderState {
    pub fn hidden_folders(&self, account: &str) -> &[String] {
        self.accounts.get(account).map_or(&[], |folders| folders.hidden.as_slice())
    }

    pub fn ignored_folders(&self, account: &str) -> &[String] {
        self.accounts.get(account).map_or(&[], |folders| folders.ignored.as_slice())
    }

    /// Hides `folder`, or shows it again when it was already hidden.
    /// Returns what the folder became.
    pub fn toggle_hidden(&mut self, account: &str, folder: &str) -> bool {
        let folders = self.accounts.entry(account.to_string()).or_default();
        toggle(&mut folders.hidden, folder)
    }

    /// Ignores `folder`, or synchronizes it again when it was already
    /// ignored. A folder cannot be both: ignoring one drops it from the
    /// hidden list, since nothing that goes unsynchronized is drawn.
    pub fn toggle_ignored(&mut self, account: &str, folder: &str) -> bool {
        let folders = self.accounts.entry(account.to_string()).or_default();
        let ignored = toggle(&mut folders.ignored, folder);
        if ignored {
            folders.hidden.retain(|path| path != folder);
        }
        ignored
    }

    /// Forgets a folder that is gone from the server, so a later folder of
    /// the same name does not arrive hidden or unsynchronized.
    pub fn forget(&mut self, account: &str, folder: &str) {
        if let Some(folders) = self.accounts.get_mut(account) {
            folders.hidden.retain(|path| path != folder);
            folders.ignored.retain(|path| path != folder);
        }
    }

    /// Follows a renamed folder, keeping what the reader said about it.
    pub fn rename(&mut self, account: &str, folder: &str, target: &str) {
        if let Some(folders) = self.accounts.get_mut(account) {
            for list in [&mut folders.hidden, &mut folders.ignored] {
                for path in list.iter_mut().filter(|path| path.as_str() == folder) {
                    *path = target.to_string();
                }
            }
        }
    }
}

fn toggle(paths: &mut Vec<String>, folder: &str) -> bool {
    if let Some(at) = paths.iter().position(|path| path == folder) {
        paths.remove(at);
        false
    } else {
        paths.push(folder.to_string());
        paths.sort();
        true
    }
}

pub(super) fn load_default() -> Result<FolderState, Box<dyn Error>> {
    load(&state_path()?)
}

pub(super) fn save_default(state: &FolderState) -> Result<(), Box<dyn Error>> {
    save(&state_path()?, state)
}

fn state_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_state_dir()?.join("folders.toml"))
}

fn load(path: &Path) -> Result<FolderState, Box<dyn Error>> {
    Ok(config_file::load_toml(path)?.unwrap_or_default())
}

fn save(path: &Path, state: &FolderState) -> Result<(), Box<dyn Error>> {
    config_file::save_toml(path, state)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_round_trips_through_toml() {
        let expected = FolderState {
            collapsed: vec!["Work".into(), "Archive/2024".into()],
            order: vec!["Inbox".into(), "Work".into(), "Archive".into()],
            ..FolderState::default()
        };
        let encoded = toml::to_string(&expected).expect("state should encode");
        let decoded = toml::from_str::<FolderState>(&encoded).expect("state should decode");
        assert_eq!(decoded, expected);
    }

    #[test]
    fn old_empty_state_files_receive_defaults() {
        let state = toml::from_str::<FolderState>("").expect("empty state should decode");
        assert_eq!(state, FolderState::default());
    }

    #[test]
    fn hiding_a_folder_twice_puts_it_back_in_the_pane() {
        let mut state = FolderState::default();
        assert!(state.toggle_hidden("work", "Archive/2024"));
        assert_eq!(state.hidden_folders("work"), ["Archive/2024"]);
        assert!(!state.toggle_hidden("work", "Archive/2024"));
        assert!(state.hidden_folders("work").is_empty());
    }

    #[test]
    fn a_hidden_folder_that_becomes_ignored_is_only_ignored() {
        let mut state = FolderState::default();
        state.toggle_hidden("work", "Spam");
        assert!(state.toggle_ignored("work", "Spam"));
        assert_eq!(state.ignored_folders("work"), ["Spam"]);
        assert!(state.hidden_folders("work").is_empty());
    }

    #[test]
    fn one_account_says_nothing_about_another() {
        let mut state = FolderState::default();
        state.toggle_ignored("work", "Spam");
        assert!(state.ignored_folders("home").is_empty());
        assert!(state.hidden_folders("work").is_empty());
    }

    #[test]
    fn a_renamed_folder_keeps_what_was_said_about_it() {
        let mut state = FolderState::default();
        state.toggle_hidden("work", "Old");
        state.rename("work", "Old", "New");
        assert_eq!(state.hidden_folders("work"), ["New"]);
    }

    #[test]
    fn a_deleted_folder_is_forgotten() {
        let mut state = FolderState::default();
        state.toggle_ignored("work", "Spam");
        state.toggle_hidden("work", "Notes");
        state.forget("work", "Spam");
        assert!(state.ignored_folders("work").is_empty());
        assert_eq!(state.hidden_folders("work"), ["Notes"]);
    }

    #[test]
    fn showing_the_hidden_folders_is_off_in_a_file_that_never_said() {
        let state = toml::from_str::<FolderState>("collapsed = [\"Work\"]")
            .expect("an older state should decode");
        assert!(!state.show_hidden);
        assert_eq!(state.collapsed, ["Work"]);
    }

    #[test]
    fn per_account_folders_survive_the_round_trip() {
        let mut expected = FolderState {
            collapsed: vec!["Work".into()],
            order: vec!["Inbox".into(), "Work".into()],
            accounts: BTreeMap::new(),
            show_hidden: true,
        };
        expected.toggle_hidden("work", "[Gmail]/All Mail");
        expected.toggle_ignored("work", "Spam");
        let encoded = toml::to_string(&expected).expect("state should encode");
        let decoded = toml::from_str::<FolderState>(&encoded).expect("state should decode");
        assert_eq!(decoded, expected);
    }
}
