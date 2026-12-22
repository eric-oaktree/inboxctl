//! Timed copies of the files the reader writes by hand — the rules, the
//! display rules, the address lists and the settings — under
//! `$XDG_CONFIG_HOME/inboxctl/backups/<file>/`.
//!
//! Each file keeps eight copies, one per age: a minute back, five
//! minutes, a quarter of an hour, an hour, three, eight, a day and two
//! days. A snapshot walks the ladder from the far end: a slot older than
//! the age it stands for takes the copy from the slot below it, and the
//! newest slot takes the file as it now stands. So an edit made a moment
//! ago cannot reach past the minute slot, and the file as it was an hour
//! ago is still there to read.
//!
//! Nothing here restores a file. The copies are plain files under a
//! directory the reader can open, which is what a backup has to be when
//! the program that wrote it is the one that went wrong.

use std::error::Error;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// The ladder: the name a copy is kept under, and how old the copy in it
/// is allowed to get before it is replaced from the slot below.
pub const SLOTS: &[(&str, u64)] = &[
    ("1m", 60),
    ("5m", 5 * 60),
    ("15m", 15 * 60),
    ("1h", 60 * 60),
    ("3h", 3 * 60 * 60),
    ("8h", 8 * 60 * 60),
    ("24h", 24 * 60 * 60),
    ("48h", 48 * 60 * 60),
];

/// When each slot was last filled, one `<slot> <seconds>` line per slot.
/// The copies' own timestamps would say the same thing, were they not
/// the one part of a file a copy does not carry.
const STAMPS: &str = "stamps";

/// Where the copies live.
pub fn backups_dir() -> Result<PathBuf, Box<dyn Error>> {
    Ok(crate::shared::dirs::app_config_dir()?.join("backups"))
}

/// Puts `path` as it now stands into `key`'s ladder. A file that cannot
/// be read is not a file to keep a copy of, and says so by doing
/// nothing: the copies already made stand.
pub fn snapshot(key: &str, path: &Path) -> Result<(), Box<dyn Error>> {
    let dir = backups_dir()?;
    snapshot_at(&dir, key, path, SystemTime::now())
}

/// The same, told what the directory and the time are, which is what the
/// tests have to say.
pub fn snapshot_at(
    dir: &Path,
    key: &str,
    path: &Path,
    now: SystemTime,
) -> Result<(), Box<dyn Error>> {
    let text = std::fs::read(path)?;
    let dir = dir.join(key);
    std::fs::create_dir_all(&dir)?;
    let mut stamps = read_stamps(&dir);
    let now = seconds(now);
    // The file has not changed since the last copy: the ladder already
    // holds it, and moving it along would spend the older slots on one
    // version of the file.
    let newest = dir.join(SLOTS[0].0);
    if std::fs::read(&newest).is_ok_and(|kept| kept == text) {
        return Ok(());
    }
    // From the far end, so a copy moves one slot per snapshot and the
    // ladder keeps eight versions rather than eight copies of one.
    for index in (1..SLOTS.len()).rev() {
        let (name, age) = SLOTS[index];
        let (below, _) = SLOTS[index - 1];
        let source = dir.join(below);
        if !source.exists() || !due(&stamps, name, age, now) {
            continue;
        }
        // What comes up has to have served its own slot first, or a
        // version minutes old would be carried to the far end of the
        // ladder on the first snapshot and the days would hold minutes.
        let when = stamp(&stamps, below).unwrap_or(now);
        if now.saturating_sub(when) < SLOTS[index - 1].1 {
            continue;
        }
        std::fs::copy(&source, dir.join(name))?;
        // The copy is as old as what it was taken from, not as old as
        // the taking: an hour's slot filled from the quarter-hour holds
        // a quarter of an hour's worth of history, and says so.
        set_stamp(&mut stamps, name, when);
    }
    if due(&stamps, SLOTS[0].0, SLOTS[0].1, now) {
        std::fs::write(&newest, &text)?;
        set_stamp(&mut stamps, SLOTS[0].0, now);
    }
    write_stamps(&dir, &stamps)?;
    Ok(())
}

/// Whether the copy in `name` has stood there for as long as the slot is
/// for. A slot with nothing in it is due whatever the time says.
fn due(stamps: &[(String, u64)], name: &str, age: u64, now: u64) -> bool {
    match stamp(stamps, name) {
        Some(when) => now.saturating_sub(when) >= age,
        None => true,
    }
}

fn stamp(stamps: &[(String, u64)], name: &str) -> Option<u64> {
    stamps.iter().find(|(slot, _)| slot == name).map(|(_, when)| *when)
}

fn set_stamp(stamps: &mut Vec<(String, u64)>, name: &str, when: u64) {
    match stamps.iter_mut().find(|(slot, _)| slot == name) {
        Some((_, kept)) => *kept = when,
        None => stamps.push((name.to_string(), when)),
    }
}

fn read_stamps(dir: &Path) -> Vec<(String, u64)> {
    let text = std::fs::read_to_string(dir.join(STAMPS)).unwrap_or_default();
    text.lines()
        .filter_map(|line| {
            let (slot, when) = line.split_once(' ')?;
            Some((slot.to_string(), when.trim().parse().ok()?))
        })
        .collect()
}

fn write_stamps(dir: &Path, stamps: &[(String, u64)]) -> Result<(), Box<dyn Error>> {
    let text: String =
        stamps.iter().map(|(slot, when)| format!("{slot} {when}\n")).collect();
    std::fs::write(dir.join(STAMPS), text)?;
    Ok(())
}

/// Seconds since the epoch. A clock set before it reads as the epoch,
/// which costs one snapshot and nothing else.
fn seconds(at: SystemTime) -> u64 {
    at.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO).as_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(seconds: u64) -> SystemTime {
        UNIX_EPOCH + Duration::from_secs(1_700_000_000 + seconds)
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join(format!("inboxctl-backups-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch directory");
        dir
    }

    fn kept(dir: &Path, key: &str, slot: &str) -> Option<String> {
        std::fs::read_to_string(dir.join(key).join(slot)).ok()
    }

    /// The first snapshot of a file fills the newest slot and nothing else:
    /// there is no older version to put in the older slots.
    #[test]
    fn the_first_snapshot_fills_the_newest_slot() {
        let dir = scratch("first");
        let file = dir.join("rules");
        std::fs::write(&file, "one\n").expect("write");
        let backups = dir.join("backups");
        snapshot_at(&backups, "rules", &file, at(0)).expect("snapshot");
        assert_eq!(kept(&backups, "rules", SLOTS[0].0).as_deref(), Some("one\n"));
        assert_eq!(kept(&backups, "rules", SLOTS[1].0), None);
    }

    /// A file emptied moments after it was copied is undone from the
    /// newest slot: the slot is not due again, so it keeps what was there.
    #[test]
    fn an_edit_within_the_minute_cannot_reach_the_copy() {
        let dir = scratch("minute");
        let file = dir.join("rules");
        let backups = dir.join("backups");
        std::fs::write(&file, "rules as written\n").expect("write");
        snapshot_at(&backups, "rules", &file, at(0)).expect("snapshot");
        std::fs::write(&file, "").expect("write");
        snapshot_at(&backups, "rules", &file, at(5)).expect("snapshot");
        assert_eq!(
            kept(&backups, "rules", SLOTS[0].0).as_deref(),
            Some("rules as written\n"),
            "the copy stands until the slot's age is up",
        );
    }

    /// The ladder runs from the newest version to the oldest: every slot
    /// holds a version at least as old as the age of the slot below it,
    /// so asking for a longer way back never gives a later version.
    #[test]
    fn the_slots_run_from_the_newest_version_to_the_oldest() {
        let dir = scratch("ladder");
        let file = dir.join("rules");
        let backups = dir.join("backups");
        // One edit a minute for three hours, each one a different text.
        for minute in 0..=180u64 {
            std::fs::write(&file, format!("minute {minute}\n")).expect("write");
            snapshot_at(&backups, "rules", &file, at(minute * 60)).expect("snapshot");
        }
        let now = 180 * 60;
        let held = |slot: &str| -> Option<u64> {
            let text = kept(&backups, "rules", slot)?;
            text.trim().strip_prefix("minute ").and_then(|number| number.parse().ok())
        };
        let mut previous_age = 0;
        for (index, (name, _)) in SLOTS.iter().enumerate() {
            let Some(minute) = held(name) else { break };
            let age = now - minute * 60;
            assert!(
                age >= previous_age,
                "the {name} slot holds a version younger than the slot below it",
            );
            if index > 0 {
                let below = SLOTS[index - 1].1;
                assert!(
                    age >= below,
                    "the {name} slot holds a version {age} seconds old, \
                     younger than the {below}-second slot below it",
                );
            }
            previous_age = age;
        }
        assert!(held(SLOTS[3].0).is_some(), "three hours fills the hour slot");
    }

    /// A file that has not changed spends no slot: the older versions are
    /// worth more than eight copies of the same text.
    #[test]
    fn an_unchanged_file_moves_nothing_along() {
        let dir = scratch("unchanged");
        let file = dir.join("rules");
        let backups = dir.join("backups");
        std::fs::write(&file, "one\n").expect("write");
        snapshot_at(&backups, "rules", &file, at(0)).expect("snapshot");
        snapshot_at(&backups, "rules", &file, at(10_000)).expect("snapshot");
        assert_eq!(kept(&backups, "rules", SLOTS[1].0), None);
    }

    /// A file that is not there yet is nothing to copy, and saying so is
    /// the error the caller logs and carries on from.
    #[test]
    fn a_missing_file_is_not_copied() {
        let dir = scratch("missing");
        let backups = dir.join("backups");
        assert!(snapshot_at(&backups, "rules", &dir.join("nothing"), at(0)).is_err());
    }

    /// Two files keep their own ladders: an address list's copies are no
    /// business of the rules file's.
    #[test]
    fn each_file_keeps_its_own_ladder() {
        let dir = scratch("two");
        let backups = dir.join("backups");
        let rules = dir.join("rules");
        let list = dir.join("Newsletters");
        std::fs::write(&rules, "rule\n").expect("write");
        std::fs::write(&list, "list\n").expect("write");
        snapshot_at(&backups, "rules", &rules, at(0)).expect("snapshot");
        snapshot_at(&backups, "addresslist-Newsletters", &list, at(0)).expect("snapshot");
        assert_eq!(kept(&backups, "rules", SLOTS[0].0).as_deref(), Some("rule\n"));
        assert_eq!(
            kept(&backups, "addresslist-Newsletters", SLOTS[0].0).as_deref(),
            Some("list\n")
        );
    }
}
