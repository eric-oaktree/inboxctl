//! Persistence for the main window's pane layout: where the reader
//! dragged each boundary, and how wide they dragged the message list's
//! columns — and, in its own file, the composer's preview split.
//!
//! Which panes there are and how they are stacked is configuration and
//! lives in `config.toml`. What is kept here is what the reader did to
//! the window with the pointer. Like the window geometry and the folder
//! tree's state it has a file of its own and is replaced atomically.

use std::collections::BTreeMap;
use std::error::Error;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::layout::Layouts;
use crate::shared::config_file;
use crate::shared::dirs::app_config_dir;
use crate::content::mime::Format;

/// The arrangement an older version's `o 3` chose, written out as the
/// expression `[ui] layout` now takes. A file that recorded `o 2` needs no
/// entry: it is the arrangement a window with nothing configured opens in.
const LEGACY_THREE_COLUMN: &str = "( folders / tags ) | message_list | message";

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct LayoutState {
    /// The arrangement a version that chose between two of them was left
    /// in, migrated into the expression that says the same thing. It
    /// stands in for a `[ui] layout` that was never written, and nothing
    /// but the migration ever puts it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub layout: Option<String>,
    /// Dragged message-list columns, as fractions of the pane's width. Unset
    /// means the column was never dragged and keeps its measured width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub date_column: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from_column: Option<f64>,
    /// The splitter fractions inside each split, keyed by where that split
    /// is in the arrangement.
    #[serde(default)]
    pub splits: BTreeMap<String, Vec<f64>>,
    /// Whether the message list was grouping conversations when the
    /// window closed. Unset in a file from before it was kept: flat.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub threaded: Option<bool>,
    /// What a version with two fixed arrangements wrote. Read once, turned
    /// into the keys above, and not written again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    kind: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    column: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    left: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    right: Option<f64>,
}

impl LayoutState {
    /// What to write for the layout as it now stands. `chosen` is the
    /// migrated arrangement the file already carried, which is passed back
    /// so a reader who never wrote `[ui] layout` keeps what `o 3` gave
    /// them.
    pub fn of(
        layout: &Layouts,
        chosen: Option<String>,
        date_column: Option<f64>,
        from_column: Option<f64>,
        threaded: bool,
    ) -> Self {
        LayoutState {
            layout: chosen,
            date_column: sane(date_column),
            from_column: sane(from_column),
            splits: layout.dragged(),
            threaded: Some(threaded),
            kind: None,
            column: None,
            left: None,
            right: None,
        }
    }

    /// Rewrites what a version with two fixed arrangements left behind. Its
    /// three fractions describe the same splits the expression does, so
    /// they move over to the keys those splits are named by; `o 3` also
    /// leaves the arrangement it chose. A file already in the current shape
    /// is left alone, so this runs on every load and is felt once.
    fn migrate(&mut self) {
        let legacy = self.kind.take();
        let (column, left, right) = (self.column.take(), self.left.take(), self.right.take());
        if !self.splits.is_empty() {
            return;
        }
        let three = legacy.as_deref() == Some("three-column");
        if three {
            self.layout.get_or_insert_with(|| LEGACY_THREE_COLUMN.to_string());
        }
        let mut put = |path: &str, fractions: Vec<f64>| {
            if fractions.iter().all(|fraction| sane(Some(*fraction)).is_some()) {
                self.splits.insert(path.to_string(), fractions);
            }
        };
        match (three, column, right) {
            (true, Some(column), Some(right)) => put("/", vec![column, right]),
            (false, Some(column), _) => {
                put("/", vec![column]);
                if let Some(right) = right {
                    put("/1", vec![right]);
                }
            }
            _ => {}
        }
        if let Some(left) = left {
            put("/0", vec![left]);
        }
    }

    /// The arrangement the file speaks for, when it carries one at all.
    pub fn chosen_layout(&self) -> Option<&str> {
        self.layout.as_deref()
    }

    /// The dragged column widths, as `(date, from)` fractions.
    pub fn columns(&self) -> (Option<f64>, Option<f64>) {
        (sane(self.date_column), sane(self.from_column))
    }

    /// Whether the list grouped conversations when it was last drawn.
    pub fn threaded(&self) -> bool {
        self.threaded.unwrap_or(false)
    }
}

/// Drops fractions a file could hold but a drag could never produce: NaN,
/// negatives, or a boundary at the very edge of what it divides.
fn sane(fraction: Option<f64>) -> Option<f64> {
    fraction.filter(|value| value.is_finite() && *value > 0.0 && *value <= 1.0)
}

/// Where the composer's preview splitter was left, as a fraction of the
/// window's width, and what its last Markdown body was sent as. Composers
/// share both the way they share their geometry: the last choice wins.
/// Beside them, the identity each account last sent a message as, which
/// is what `use_identity = "last"` opens on.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub(super) struct ComposeLayoutState {
    #[serde(default)]
    pub split: Option<f64>,
    #[serde(default)]
    pub format: Option<Format>,
    /// Account name to identity name.
    #[serde(default)]
    pub identities: BTreeMap<String, String>,
}

pub(super) fn load_default() -> Result<LayoutState, Box<dyn Error>> {
    let mut state: LayoutState = load(&state_path()?)?;
    state.migrate();
    Ok(state)
}

pub(super) fn save_default(state: &LayoutState) -> Result<(), Box<dyn Error>> {
    save(&state_path()?, state)
}

pub(super) fn load_compose() -> Result<ComposeLayoutState, Box<dyn Error>> {
    load(&compose_path()?)
}

pub(super) fn save_compose(state: &ComposeLayoutState) -> Result<(), Box<dyn Error>> {
    save(&compose_path()?, state)
}

fn state_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_config_dir()?.join("layout.toml"))
}

fn compose_path() -> Result<PathBuf, Box<dyn Error>> {
    Ok(app_config_dir()?.join("compose-layout.toml"))
}

fn load<T: Default + serde::de::DeserializeOwned>(path: &Path) -> Result<T, Box<dyn Error>> {
    Ok(config_file::load_toml(path)?.unwrap_or_default())
}

fn save<T: Serialize>(path: &Path, state: &T) -> Result<(), Box<dyn Error>> {
    config_file::save_toml(path, state)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::layout_spec::{Layout, Pane};

    fn read(text: &str) -> LayoutState {
        let mut state = toml::from_str::<LayoutState>(text).expect("state should decode");
        state.migrate();
        state
    }

    fn dragged(source: &str, path: &str, fractions: Vec<f64>) -> Layouts {
        let mut layouts = Layouts::new(Layout::parse(source).expect("the layout parses"));
        let mut splits = BTreeMap::new();
        splits.insert(path.to_string(), fractions);
        layouts.apply_dragged(&splits);
        layouts
    }

    #[test]
    fn state_round_trips_through_toml() {
        let layouts = dragged(crate::settings::layout_spec::DEFAULT, "/1", vec![0.55]);
        let expected = LayoutState::of(&layouts, None, Some(0.15), None, true);
        let encoded = toml::to_string(&expected).expect("state should encode");
        let decoded = read(&encoded);
        assert_eq!(decoded, expected);
        assert_eq!(decoded.columns(), (Some(0.15), None));
        assert!(decoded.threaded());

        let mut restored = Layouts::default();
        restored.apply_dragged(&decoded.splits);
        assert_eq!(restored, layouts);
    }

    #[test]
    fn the_compose_split_round_trips_and_an_empty_file_leaves_it_unset() {
        let expected = ComposeLayoutState {
            split: Some(0.62),
            format: Some(Format::Text),
            identities: BTreeMap::from([("Work".to_string(), "sales".to_string())]),
        };
        let encoded = toml::to_string(&expected).expect("split should encode");
        let decoded =
            toml::from_str::<ComposeLayoutState>(&encoded).expect("split should decode");
        assert_eq!(decoded, expected);
        let empty = toml::from_str::<ComposeLayoutState>("").expect("empty state should decode");
        assert_eq!(empty.split, None);
        assert_eq!(empty.format, None);
        // A file from before the format was kept still reads.
        let old = toml::from_str::<ComposeLayoutState>("split = 0.4\n").expect("old file");
        assert_eq!(old, ComposeLayoutState { split: Some(0.4), ..ComposeLayoutState::default() });
    }

    #[test]
    fn an_empty_state_file_leaves_every_boundary_where_the_panes_put_it() {
        let state = read("");
        assert_eq!(state, LayoutState::default());
        assert_eq!(state.chosen_layout(), None);
        assert_eq!(state.columns(), (None, None));
        assert!(!state.threaded());
        let mut layouts = Layouts::default();
        layouts.apply_dragged(&state.splits);
        assert_eq!(layouts, Layouts::default());
    }

    /// A file a version with two fixed arrangements wrote keeps working:
    /// its three fractions name the splits they always divided, and the
    /// arrangement `o 3` chose is written out as the expression that says
    /// the same thing, so nothing has to be typed into `config.toml` to
    /// get the window back.
    #[test]
    fn a_file_written_before_the_layout_was_configurable_keeps_its_window() {
        let state = read("kind = \"three-column\"\ncolumn = 0.2\nleft = 0.7\nright = 0.55\n");
        let source = state.chosen_layout().expect("o 3 left an arrangement");
        let mut layouts = Layouts::new(Layout::parse(source).expect("it parses"));
        layouts.apply_dragged(&state.splits);
        let resolved = layouts.resolve(&[]);
        let frame = layouts.frame(&resolved, 1000.0, 800.0, 1.0);
        let list = frame.rect_of_pane(Pane::MessageList).expect("the list");
        let message = frame.rect_of_pane(Pane::Message).expect("the message");
        // Three columns, and the two vertical boundaries where they were
        // dragged to: a fifth of the window, then past halfway.
        assert!(list.x < 0.25 * 1000.0 && list.right() <= 550.0);
        assert_eq!(message.right(), 1000.0);
        assert_eq!(message.h, 800.0);
        // The sidebar's own boundary comes over with the rest.
        let folders = frame.rect_of_pane(Pane::Folders).expect("folders");
        assert_eq!(folders.h, 0.7 * 800.0);
    }

    /// The two-column file needs no arrangement written down, being the
    /// one a window with nothing configured opens in, but its boundaries
    /// still come over.
    #[test]
    fn the_two_column_file_keeps_its_boundaries_and_names_no_arrangement() {
        let state = read("kind = \"two-column\"\ncolumn = 0.3\nleft = 0.7\nright = 0.45\n");
        assert_eq!(state.chosen_layout(), None);
        let mut layouts = Layouts::default();
        layouts.apply_dragged(&state.splits);
        let resolved = layouts.resolve(&[]);
        let frame = layouts.frame(&resolved, 1000.0, 800.0, 1.0);
        assert_eq!(frame.rect_of_pane(Pane::Folders).expect("folders").h, 0.7 * 800.0);
        assert_eq!(frame.rect_of_pane(Pane::MessageList).expect("the list").x, 300.0 + 1.0);
        assert_eq!(frame.rect_of_pane(Pane::MessageList).expect("the list").h, 0.45 * 800.0 - 1.0);
    }

    /// Once migrated, nothing of the old shape is written back out.
    #[test]
    fn the_old_keys_are_not_written_again() {
        let state = read("kind = \"three-column\"\ncolumn = 0.2\nleft = 0.7\nright = 0.55\n");
        let encoded = toml::to_string(&state).expect("state should encode");
        for key in ["kind", "column ", "left", "right"] {
            assert!(!encoded.contains(key), "{key} is still written:\n{encoded}");
        }
        assert_eq!(read(&encoded), state);
    }

    #[test]
    fn nonsense_fractions_are_dropped_rather_than_sinking_the_file() {
        let state = read("kind = \"two-column\"\ncolumn = 0.0\nleft = 2.0\nfrom_column = -1.0\n");
        assert!(state.splits.is_empty(), "{:?}", state.splits);
        assert_eq!(state.columns(), (None, None));

        let mut layouts = Layouts::default();
        layouts.apply_dragged(&state.splits);
        assert_eq!(layouts, Layouts::default());
    }
}
