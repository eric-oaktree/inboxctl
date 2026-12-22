//! What a demo build lets the socket do: press keys, click, and record
//! what happens.
//!
//! None of this is compiled without `--cfg demo`, so a release binary
//! listens on the same socket and answers `status`, but has no way to be
//! typed into. `task demo:build` produces the build that does.
//!
//! Nothing here reaches the window. A [`DemoAction`] is a description that
//! travels to the event loop, which is the only thread allowed to work the
//! interface; `gui::remote` is the other half.

use std::path::PathBuf;
use std::time::Duration;

/// Whether an action draws itself on screen.
///
/// A demo is watched, so a press that moves the selection and a press that
/// opens a composer look the same unless the key is shown.
/// `Default` follows whatever `overlay on` last said, so a script can turn
/// the marks on once instead of naming them per line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Overlay {
    Default,
    On,
    Off,
}

impl Overlay {
    /// Whether to draw, given what `overlay on`/`overlay off` last set.
    pub fn shown(self, default: bool) -> bool {
        match self {
            Overlay::Default => default,
            Overlay::On => true,
            Overlay::Off => false,
        }
    }
}

/// A key that carries no character. It has a name; it types nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NamedKey {
    Enter,
    Escape,
    Tab,
    Backspace,
    Delete,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Function(u8),
}

impl NamedKey {
    /// The name this key is written with in an overlay.
    pub fn label(self) -> String {
        match self {
            NamedKey::Enter => "⏎".to_string(),
            NamedKey::Escape => "Esc".to_string(),
            NamedKey::Tab => "⇥".to_string(),
            NamedKey::Backspace => "⌫".to_string(),
            NamedKey::Delete => "⌦".to_string(),
            NamedKey::Space => "Space".to_string(),
            NamedKey::Up => "↑".to_string(),
            NamedKey::Down => "↓".to_string(),
            NamedKey::Left => "←".to_string(),
            NamedKey::Right => "→".to_string(),
            NamedKey::Home => "Home".to_string(),
            NamedKey::End => "End".to_string(),
            NamedKey::PageUp => "PgUp".to_string(),
            NamedKey::PageDown => "PgDn".to_string(),
            NamedKey::Function(n) => format!("F{n}"),
        }
    }

    fn parse(word: &str) -> Option<Self> {
        let named = match word {
            "enter" | "return" | "cr" => NamedKey::Enter,
            "escape" | "esc" => NamedKey::Escape,
            "tab" => NamedKey::Tab,
            "backspace" | "bs" => NamedKey::Backspace,
            "delete" | "del" => NamedKey::Delete,
            "space" => NamedKey::Space,
            "up" => NamedKey::Up,
            "down" => NamedKey::Down,
            "left" => NamedKey::Left,
            "right" => NamedKey::Right,
            "home" => NamedKey::Home,
            "end" => NamedKey::End,
            "pageup" | "pgup" => NamedKey::PageUp,
            "pagedown" | "pgdn" => NamedKey::PageDown,
            other => {
                let number = other.strip_prefix('f')?.parse::<u8>().ok()?;
                if !(1..=24).contains(&number) {
                    return None;
                }
                NamedKey::Function(number)
            }
        };
        Some(named)
    }
}

/// Which key, and what was held with it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeySpec {
    pub character: Option<char>,
    pub named: Option<NamedKey>,
    pub cmd: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
}

impl KeySpec {
    /// One typed character, with shift taken from its case: `M` is the
    /// press a hand makes, which is Shift and the M key together, and the
    /// message list reads the two differently.
    pub fn character(c: char) -> Self {
        KeySpec {
            character: Some(c),
            named: None,
            cmd: false,
            ctrl: false,
            alt: false,
            shift: c.is_uppercase(),
        }
    }

    pub fn named(named: NamedKey) -> Self {
        KeySpec {
            character: None,
            named: Some(named),
            cmd: false,
            ctrl: false,
            alt: false,
            shift: false,
        }
    }

    /// The text this press would insert, or `None` for a press that types
    /// nothing. A modifier other than shift makes it a chord, and a chord
    /// inserts nothing whatever key it names.
    pub fn typed_text(&self) -> Option<String> {
        if self.cmd || self.ctrl || self.alt {
            return None;
        }
        match (self.character, self.named) {
            (Some(c), _) => Some(c.to_string()),
            (None, Some(NamedKey::Space)) => Some(" ".to_string()),
            _ => None,
        }
    }

    /// How the overlay writes this press.
    pub fn label(&self) -> String {
        let mut label = String::new();
        if self.ctrl {
            label.push('⌃');
        }
        if self.alt {
            label.push('⌥');
        }
        // Shift is implied by an uppercase character and is written only
        // where it modifies something that has no case of its own.
        if self.shift && self.character.is_none() {
            label.push('⇧');
        }
        if self.cmd {
            label.push('⌘');
        }
        match (self.character, self.named) {
            (Some(c), _) => label.push(c),
            (None, Some(named)) => label.push_str(&named.label()),
            (None, None) => {}
        }
        label
    }

    /// Reads one key of a `send-keys` line: `escape`, `m`, `M`, `cmd-s`,
    /// `ctrl-shift-tab`.
    pub fn parse(word: &str) -> Result<Self, String> {
        let mut spec = KeySpec {
            character: None,
            named: None,
            cmd: false,
            ctrl: false,
            alt: false,
            shift: false,
        };
        let mut rest = word;
        // A lone `-` is the hyphen key, and so is the last segment of
        // `cmd--`; only a segment with something after it is a modifier.
        while let Some((head, tail)) = rest.split_once('-')
            && !tail.is_empty()
        {
            match head.to_ascii_lowercase().as_str() {
                "cmd" | "command" | "super" | "meta" | "win" => spec.cmd = true,
                "ctrl" | "control" => spec.ctrl = true,
                "alt" | "opt" | "option" => spec.alt = true,
                "shift" => spec.shift = true,
                _ => break,
            }
            rest = tail;
        }
        if rest.is_empty() {
            return Err(format!("`{word}` names modifiers but no key"));
        }
        if let Some(named) = NamedKey::parse(&rest.to_ascii_lowercase()) {
            spec.named = Some(named);
            return Ok(spec);
        }
        let mut characters = rest.chars();
        let (Some(c), None) = (characters.next(), characters.next()) else {
            return Err(format!("`{rest}` is neither a key name nor a single character"));
        };
        // `shift-m` and `M` are the same press, and the window is handed
        // the character a hand would have typed.
        let c = if spec.shift { c.to_ascii_uppercase() } else { c };
        spec.shift |= c.is_uppercase();
        spec.character = Some(c);
        Ok(spec)
    }
}

/// A run of presses the window is working through: what is left of it,
/// when the next press is due, and the connection waiting for the last
/// one.
#[cfg(demo)]
pub struct KeyRun {
    pub presses: std::collections::VecDeque<(KeySpec, Duration)>,
    pub overlay: Overlay,
    pub due: std::time::Instant,
    pub reply: Option<crate::control::Reply>,
}

/// What the window is asked to do in a demo build.
#[derive(Debug, Clone, PartialEq)]
pub enum DemoAction {
    Key { spec: KeySpec, overlay: Overlay },
    /// A whole line of presses, and the rest to take after each one.
    ///
    /// The window works through it on its own clock. Sending the presses
    /// one at a time would cost a round trip and a painted frame between
    /// every two of them, and the window paints when the event queue runs
    /// dry, so a line typed press by press plays at the speed the window
    /// can paint instead of the speed it was written at.
    Run { presses: Vec<(KeySpec, Duration)>, overlay: Overlay },
    Click { x: f64, y: f64, overlay: Overlay },
    Move { x: f64, y: f64 },
    Scroll { dx: f64, dy: f64 },
    /// The next frame the window paints, written to this file.
    Screenshot { path: PathBuf },
    RecordStart { path: PathBuf, fps: u32 },
    RecordStop,
    /// What an action that names no overlay of its own gets from here on.
    SetOverlay(bool),
}

/// The speed the rests in `typing_pause` are written at, in words a minute
/// at five characters a word. What `type-natural` types at when the line
/// names no speed of its own.
pub const NATURAL_WPM: f64 = 160.0;

/// How long a hand rests after typing `c`, before the next character, at
/// `wpm` words a minute.
///
/// Typing at a fixed interval reads as a machine filling in a form, which
/// is the one thing a demo of a mail client must not look like. The rhythm
/// here is the shape of a real one: a base beat, a wobble around it, a
/// longer rest after a word and a longer one still after a sentence.
///
/// Every one of those is written at `NATURAL_WPM` and taken at the speed
/// asked for, so a hand told to go faster crosses a space faster too. A
/// speed that only shortened the gaps between letters would buy less the
/// higher it was asked to go, until a line was mostly the rests that never
/// moved.
///
/// The wobble is derived from the character and its position, never drawn
/// at random, so the same line types the same way every run and a recording
/// can be made twice.
pub fn typing_pause(c: char, index: usize, wpm: f64) -> std::time::Duration {
    const BASE_MS: u64 = 52;
    const WOBBLE_MS: u64 = 46;
    const AFTER_WORD_MS: u64 = 55;
    const AFTER_SENTENCE_MS: u64 = 260;

    // A small integer hash of the character and its position, so
    // consecutive letters take different delays.
    let mut state = (index as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15) ^ u64::from(c as u32);
    state ^= state >> 33;
    state = state.wrapping_mul(0xff51_afd7_ed55_8ccd);
    state ^= state >> 29;

    let mut millis = BASE_MS + state % WOBBLE_MS;
    if c == ' ' {
        millis += AFTER_WORD_MS;
    }
    if matches!(c, '.' | '?' | '!' | ',' | ';' | ':') {
        millis += AFTER_SENTENCE_MS;
    }
    let beat = NATURAL_WPM / wpm.max(f64::MIN_POSITIVE);
    std::time::Duration::from_millis(((millis as f64) * beat).round() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_bare_letter_is_the_press_a_hand_would_make() {
        let lower = KeySpec::parse("m").expect("parses");
        assert_eq!(lower.character, Some('m'));
        assert!(!lower.shift && !lower.cmd && !lower.ctrl && !lower.alt);

        // The list reads `m` and `M` as different marks, so the case has to
        // reach it together with the shift a hand would have held.
        let upper = KeySpec::parse("M").expect("parses");
        assert_eq!(upper.character, Some('M'));
        assert!(upper.shift);
        assert_eq!(KeySpec::parse("shift-m").expect("parses"), upper);
    }

    #[test]
    fn modifiers_stack_ahead_of_the_key() {
        let spec = KeySpec::parse("cmd-shift-s").expect("parses");
        assert!(spec.cmd && spec.shift);
        assert_eq!(spec.character, Some('S'));

        let chord = KeySpec::parse("ctrl-alt-tab").expect("parses");
        assert!(chord.ctrl && chord.alt);
        assert_eq!(chord.named, Some(NamedKey::Tab));
        assert!(chord.character.is_none());
    }

    #[test]
    fn a_key_name_is_read_whatever_its_case_and_its_spelling() {
        for word in ["escape", "Esc", "ESC"] {
            assert_eq!(KeySpec::parse(word).expect("parses").named, Some(NamedKey::Escape));
        }
        assert_eq!(KeySpec::parse("f7").expect("parses").named, Some(NamedKey::Function(7)));
        assert_eq!(KeySpec::parse("pgdn").expect("parses").named, Some(NamedKey::PageDown));
    }

    #[test]
    fn a_hyphen_is_a_key_of_its_own() {
        assert_eq!(KeySpec::parse("-").expect("parses").character, Some('-'));
        let chord = KeySpec::parse("cmd--").expect("parses");
        assert!(chord.cmd);
        assert_eq!(chord.character, Some('-'));
    }

    #[test]
    fn a_spec_that_names_no_key_or_too_many_characters_is_refused() {
        assert!(KeySpec::parse("cmd-").is_err());
        assert!(KeySpec::parse("wat").is_err());
        assert!(KeySpec::parse("f99").is_err());
    }

    #[test]
    fn only_a_press_that_types_something_carries_text() {
        assert_eq!(KeySpec::parse("a").expect("parses").typed_text().as_deref(), Some("a"));
        assert_eq!(KeySpec::parse("space").expect("parses").typed_text().as_deref(), Some(" "));
        // A chord names a command; nothing is inserted by it.
        assert!(KeySpec::parse("cmd-a").expect("parses").typed_text().is_none());
        assert!(KeySpec::parse("enter").expect("parses").typed_text().is_none());
    }

    #[test]
    fn an_overlay_label_shows_the_modifiers_that_are_not_already_in_the_character() {
        assert_eq!(KeySpec::parse("cmd-s").expect("parses").label(), "⌘s");
        // Shift is visible in the letter itself, so writing it again would
        // say the same thing twice.
        assert_eq!(KeySpec::parse("M").expect("parses").label(), "M");
        assert_eq!(KeySpec::parse("shift-tab").expect("parses").label(), "⇧⇥");
        assert_eq!(KeySpec::parse("escape").expect("parses").label(), "Esc");
    }

    #[test]
    fn typing_rests_longer_after_a_word_and_longer_still_after_a_sentence() {
        let letter = typing_pause('a', 0, NATURAL_WPM);
        let space = typing_pause(' ', 0, NATURAL_WPM);
        let stop = typing_pause('.', 0, NATURAL_WPM);
        assert!(space > letter);
        assert!(stop > space);
    }

    #[test]
    fn twice_the_speed_is_half_the_time_over_a_space_as_well_as_a_letter() {
        for c in ['a', ' ', '.'] {
            let quoted = typing_pause(c, 3, NATURAL_WPM).as_millis() as i64;
            let quick = typing_pause(c, 3, NATURAL_WPM * 2.0).as_millis() as i64;
            // Rounding to whole milliseconds is the only difference.
            assert!((quoted - quick * 2).abs() <= 1, "{c:?}: {quoted}ms against {quick}ms");
        }
    }

    #[test]
    fn the_same_line_types_the_same_way_twice_and_two_letters_do_not_share_a_beat() {
        let beat = |text: &str| -> Vec<_> {
            text.chars().enumerate().map(|(i, c)| typing_pause(c, i, NATURAL_WPM)).collect()
        };
        let once = beat("hello");
        let again = beat("hello");
        assert_eq!(once, again);
        // The two `l`s are at different places in the word, so they are
        // held for different times.
        assert_ne!(once[2], once[3]);
    }

    #[test]
    fn an_action_shows_its_overlay_by_its_own_word_and_otherwise_by_the_standing_one() {
        assert!(Overlay::On.shown(false));
        assert!(!Overlay::Off.shown(true));
        assert!(Overlay::Default.shown(true));
        assert!(!Overlay::Default.shown(false));
    }
}
