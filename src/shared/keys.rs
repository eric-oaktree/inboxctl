//! One decoded key press, and the answer a component gives to it.
//!
//! Bindings attach to the component that owns them: the innermost
//! component sees the press first and returns `Handled` for keys it
//! consumes; `Pass` lets the enclosing component try next.

use winit::event::{KeyEvent, Modifiers};
use winit::keyboard::{Key, NamedKey};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyFlow {
    Handled,
    Pass,
}

pub struct KeyPress<'a> {
    pub key: &'a Key,
    /// `key` with Option composition undone. macOS reports Option-b as
    /// `Character("∫")`; alt chords match against this instead.
    pub key_unmodified: Option<Key>,
    /// Text this press would insert, with shift/option already applied.
    pub text: Option<&'a str>,
    pub cmd: bool,
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl<'a> KeyPress<'a> {
    /// One press from the event and the modifier state, with two things
    /// the platform decides already decided: whether Alt is held as a
    /// chord key (`alt`) and, when it is, what the key reads as without
    /// it (`key_unmodified`).
    pub fn decoded(
        event: &'a KeyEvent,
        modifiers: &Modifiers,
        alt: bool,
        key_unmodified: Option<Key>,
    ) -> Self {
        let state = modifiers.state();
        KeyPress {
            key: &event.logical_key,
            key_unmodified,
            text: event.text.as_deref(),
            cmd: state.super_key(),
            shift: state.shift_key(),
            ctrl: state.control_key(),
            alt,
        }
    }

    /// A press that types `text`, which the keyboard layout composed:
    /// Option or a dead key did layout work, so neither is a chord key.
    pub fn typed(key: &'a Key, text: &'a str, modifiers: &Modifiers) -> Self {
        let state = modifiers.state();
        KeyPress {
            key,
            key_unmodified: None,
            text: Some(text),
            cmd: state.super_key(),
            shift: state.shift_key(),
            ctrl: state.control_key(),
            alt: false,
        }
    }

    /// The key is `wanted`, Shift aside: a letter in either case, any
    /// other character exactly as the layout types it. German types `/`
    /// as Shift-7, so `/` is the `/` key there however it is reached.
    /// For bindings where Shift is a parameter (extend the selection,
    /// search backwards) rather than part of the key.
    pub fn key_is(&self, wanted: char) -> bool {
        match self.key_unmodified.as_ref().unwrap_or(self.key) {
            Key::Character(s) => {
                let mut chars = s.chars();
                match (chars.next(), chars.next()) {
                    (Some(c), None) if is_cased(wanted) => {
                        c.to_lowercase().eq(wanted.to_lowercase())
                    }
                    (Some(c), None) => c == wanted,
                    _ => false,
                }
            }
            Key::Named(NamedKey::Space) => wanted == ' ',
            _ => false,
        }
    }

    /// No chord key held, and the press types `wanted`. A letter's case
    /// names Shift (`'F'` is Shift-f; Caps Lock does not count). Any
    /// other character is bound as the layout types it, whatever Shift
    /// took to get there: `'?'` and `'/'` both work on US and German.
    pub fn types(&self, wanted: char) -> bool {
        self.plain() && self.chord_key(wanted)
    }

    /// Control, and no other chord key, with `wanted` (case names Shift).
    pub fn with_ctrl(&self, wanted: char) -> bool {
        self.ctrl && !self.cmd && !self.alt && self.chord_key(wanted)
    }

    /// Command, and no other chord key, with `wanted` (case names Shift).
    pub fn with_cmd(&self, wanted: char) -> bool {
        self.cmd && !self.ctrl && !self.alt && self.chord_key(wanted)
    }

    /// Alt as a chord key, and no other, with `wanted` (case names Shift).
    pub fn with_alt(&self, wanted: char) -> bool {
        self.alt && !self.cmd && !self.ctrl && self.chord_key(wanted)
    }

    /// The press is this key under the accelerator. Command and
    /// Control both count: the clipboard and undo chords answer either,
    /// so a hand that learned Ctrl-C elsewhere keeps it here. Case names
    /// Shift, so `accel('z')` is undo and `accel('Z')` redo.
    pub fn accel(&self, wanted: char) -> bool {
        (self.cmd || self.ctrl) && !self.alt && self.chord_key(wanted)
    }

    /// `key_is`, with Shift required exactly when `wanted` is an upper-case
    /// letter.
    fn chord_key(&self, wanted: char) -> bool {
        self.key_is(wanted) && (!is_cased(wanted) || self.shift == wanted.is_uppercase())
    }

    pub fn named(&self) -> Option<NamedKey> {
        match self.key {
            Key::Named(named) => Some(*named),
            _ => None,
        }
    }

    /// No command/control/alt held — the press is plain typing territory.
    pub fn plain(&self) -> bool {
        !self.cmd && !self.ctrl && !self.alt
    }

    /// The press is a modifier by itself — Shift on its way to `M`, say.
    /// It carries no key of its own, so a pending sequence waits through
    /// it rather than treating it as the suffix it is not.
    pub fn is_modifier(&self) -> bool {
        matches!(
            self.named(),
            Some(
                NamedKey::Shift
                    | NamedKey::Control
                    | NamedKey::Alt
                    | NamedKey::Super
                    | NamedKey::Meta
                    | NamedKey::Hyper
                    | NamedKey::CapsLock
                    | NamedKey::NumLock
                    | NamedKey::ScrollLock
                    | NamedKey::Fn
                    | NamedKey::FnLock
                    | NamedKey::Symbol
                    | NamedKey::SymbolLock
                    | NamedKey::AltGraph
            )
        )
    }
}


/// A character with an upper and a lower case, whose case Shift picks.
fn is_cased(c: char) -> bool {
    c.is_lowercase() || c.is_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(key: &Key, shift: bool, ctrl: bool, alt: bool) -> KeyPress<'_> {
        KeyPress { key, key_unmodified: None, text: None, cmd: false, shift, ctrl, alt }
    }

    #[test]
    fn punctuation_matches_the_typed_character_whatever_shift_took() {
        let slash = Key::Character("/".into());
        // US types "/" bare; German types it with Shift-7.
        assert!(press(&slash, false, false, false).types('/'));
        assert!(press(&slash, true, false, false).types('/'));
        let seven = Key::Character("7".into());
        assert!(!press(&seven, true, false, false).types('/'));
    }

    #[test]
    fn a_letter_case_names_shift_and_caps_lock_does_not() {
        let upper = Key::Character("F".into());
        assert!(press(&upper, true, false, false).types('F'));
        assert!(!press(&upper, true, false, false).types('f'));
        // Caps Lock: "F" reported, Shift not held.
        assert!(press(&upper, false, false, false).types('f'));
        assert!(!press(&upper, false, false, false).types('F'));
    }

    #[test]
    fn chords_name_their_modifiers_exactly() {
        let slash = Key::Character("/".into());
        // German Ctrl-Shift-7 is Ctrl-/.
        assert!(press(&slash, true, true, false).with_ctrl('/'));
        assert!(!press(&slash, true, true, true).with_ctrl('/'));
        let z = Key::Character("z".into());
        assert!(press(&z, false, true, false).accel('z'));
        assert!(!press(&z, true, true, false).accel('z'));
        assert!(press(&z, true, true, false).accel('Z'));
        assert!(!press(&z, false, false, false).accel('z'));
    }

    #[test]
    fn an_alt_chord_matches_the_key_without_option() {
        let composed = Key::Character("≤".into());
        let mut chord = press(&composed, false, false, true);
        chord.key_unmodified = Some(Key::Character("<".into()));
        assert!(chord.with_alt('<'));
        assert!(!chord.types('<'));
    }

    #[test]
    fn key_is_leaves_shift_to_the_caller() {
        let upper = Key::Character("R".into());
        assert!(press(&upper, true, true, false).key_is('r'));
        let space = Key::Named(NamedKey::Space);
        assert!(press(&space, false, false, false).key_is(' '));
    }
}
