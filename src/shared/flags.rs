//! The numbered flags: what each one is called, what color it is drawn in,
//! and the registry the query language and the message list read.
//!
//! Config names them; everything downstream asks here rather than carrying
//! a copy, so `flag:urgent`, the dot in the list and the hint sheet always
//! agree. Before config is read — and in tests — the defaults below stand.

use std::sync::{OnceLock, RwLock};

use super::color::{parse_color, Rgb};

/// How many numbered flags there are: a message's flag is 0 for a plain
/// one (or none at all), 1 through this for a colored one.
pub const FLAG_COLORS: u8 = 9;

/// One numbered flag as the reader configured it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FlagStyle {
    pub name: String,
    pub color: Rgb,
}

/// The digit stands as its own name until config gives it a better one.
/// Flags 1 through 6 are drawn near the color Apple Mail paints for the
/// same message, so a flag looks like itself in both; 7 through 9 have no
/// color anywhere else, so those three are ours to pick.
const DEFAULTS: [(&str, &str); FLAG_COLORS as usize] = [
    ("1", "#e8820c"),
    ("2", "#e5c100"),
    ("3", "#3a9e3a"),
    ("4", "#3b6fe0"),
    ("5", "#8b4fbd"),
    ("6", "#8a8f98"),
    ("7", "#1f9c96"),
    ("8", "#c0559f"),
    ("9", "#8a6240"),
];

fn active() -> &'static RwLock<Vec<FlagStyle>> {
    static ACTIVE: OnceLock<RwLock<Vec<FlagStyle>>> = OnceLock::new();
    ACTIVE.get_or_init(|| RwLock::new(defaults()))
}

fn defaults() -> Vec<FlagStyle> {
    DEFAULTS
        .iter()
        .map(|(name, color)| FlagStyle {
            name: (*name).to_string(),
            color: parse_color(color).expect("the built-in flag colors parse"),
        })
        .collect()
}

/// Just the colors, in one read, for a draw that asks per row. The plain
/// flag is not here: it has no color of its own and takes the row's ink.
pub fn colors() -> [Rgb; FLAG_COLORS as usize] {
    let mut out = [(0, 0, 0); FLAG_COLORS as usize];
    match active().read() {
        Ok(flags) => {
            for (slot, flag) in out.iter_mut().zip(flags.iter()) {
                *slot = flag.color;
            }
        }
        Err(_) => {
            for (slot, flag) in out.iter_mut().zip(defaults()) {
                *slot = flag.color;
            }
        }
    }
    out
}

/// Every numbered flag in order, for the pickers and the hint sheet.
pub fn all() -> Vec<FlagStyle> {
    active().read().map(|flags| flags.clone()).unwrap_or_else(|_| defaults())
}

/// Replaces the registry from config. Entries outside 1..=[`FLAG_COLORS`],
/// and colors that do not parse, leave that flag at its default.
pub fn set_flags(configured: impl IntoIterator<Item = (u8, Option<String>, Option<String>)>) {
    let mut styles = defaults();
    for (number, name, color) in configured {
        let Some(slot) = number
            .checked_sub(1)
            .filter(|slot| *slot < FLAG_COLORS)
            .and_then(|slot| styles.get_mut(slot as usize))
        else {
            continue;
        };
        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
            slot.name = name.trim().to_string();
        }
        if let Some(color) = color.as_deref().and_then(|value| parse_color(value).ok()) {
            slot.color = color;
        }
    }
    if let Ok(mut active) = active().write() {
        *active = styles;
    }
}

/// The flag a `flag:` term names: a digit, or a configured name matched
/// case-insensitively. `flag:0` is the plain flag, which is why 0 is a
/// legal answer here and not in [`style`].
pub fn by_name(value: &str) -> Option<u8> {
    let value = value.trim();
    if let Ok(number) = value.parse::<u8>() {
        return (number <= FLAG_COLORS).then_some(number);
    }
    all()
        .iter()
        .position(|flag| flag.name.eq_ignore_ascii_case(value))
        .map(|slot| slot as u8 + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn digits_name_themselves_by_default() {
        assert_eq!(by_name("4"), Some(4));
        assert_eq!(by_name("0"), Some(0));
        assert_eq!(by_name("10"), None);
        assert_eq!(by_name("nope"), None);
    }

    #[test]
    fn every_numbered_flag_has_a_color() {
        let colors = colors();
        assert_eq!(colors.len(), FLAG_COLORS as usize);
        assert!(colors.iter().all(|color| *color != (0, 0, 0)));
    }
}
