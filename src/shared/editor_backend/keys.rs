//! One key press written in an editor's own key notation.
//!
//! Kakoune and Neovim both name keys as bracketed words with modifier
//! prefixes, and they disagree on the spelling of nearly every one of
//! them: `<ret>` against `<CR>`, `<c-a>` against `<C-a>`. A press is
//! decoded once into [`Stroke`] and written out by whichever backend
//! asked for it.

use super::super::keys::KeyPress;
use winit::keyboard::{Key, NamedKey};

/// A key that carries no character of its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Special {
    Escape,
    Enter,
    Tab,
    Backspace,
    Delete,
    Insert,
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

/// A press stripped to the key itself, with the modifiers that reach the
/// editor. Command is not among them: it belongs to the application's own
/// chords and neither editor has a notation for it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stroke {
    pub key: StrokeKey,
    pub ctrl: bool,
    pub alt: bool,
    /// Held shift, carried only for keys whose character does not already
    /// record it. `A` arrives as the character `A`, so it is false there.
    pub shift: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StrokeKey {
    Named(Special),
    Char(char),
}

impl Stroke {
    /// The press as an editor key, or `None` for one that carries nothing
    /// to type: a modifier on its own, or anything held with Command.
    pub fn from_press(press: &KeyPress) -> Option<Self> {
        if press.cmd || press.is_modifier() {
            return None;
        }
        if let Some(named) = press.named() {
            let special = match named {
                NamedKey::F1 => Special::Function(1),
                NamedKey::F2 => Special::Function(2),
                NamedKey::F3 => Special::Function(3),
                NamedKey::F4 => Special::Function(4),
                NamedKey::F5 => Special::Function(5),
                NamedKey::F6 => Special::Function(6),
                NamedKey::F7 => Special::Function(7),
                NamedKey::F8 => Special::Function(8),
                NamedKey::F9 => Special::Function(9),
                NamedKey::F10 => Special::Function(10),
                NamedKey::F11 => Special::Function(11),
                NamedKey::F12 => Special::Function(12),
                NamedKey::F13 => Special::Function(13),
                NamedKey::F14 => Special::Function(14),
                NamedKey::F15 => Special::Function(15),
                NamedKey::F16 => Special::Function(16),
                NamedKey::F17 => Special::Function(17),
                NamedKey::F18 => Special::Function(18),
                NamedKey::F19 => Special::Function(19),
                NamedKey::F20 => Special::Function(20),
                NamedKey::F21 => Special::Function(21),
                NamedKey::F22 => Special::Function(22),
                NamedKey::F23 => Special::Function(23),
                NamedKey::F24 => Special::Function(24),
                NamedKey::F25 => Special::Function(25),
                NamedKey::F26 => Special::Function(26),
                NamedKey::F27 => Special::Function(27),
                NamedKey::F28 => Special::Function(28),
                NamedKey::F29 => Special::Function(29),
                NamedKey::F30 => Special::Function(30),
                NamedKey::F31 => Special::Function(31),
                NamedKey::F32 => Special::Function(32),
                NamedKey::F33 => Special::Function(33),
                NamedKey::F34 => Special::Function(34),
                NamedKey::F35 => Special::Function(35),
                NamedKey::Escape => Special::Escape,
                NamedKey::Enter => Special::Enter,
                NamedKey::Tab => Special::Tab,
                NamedKey::Backspace => Special::Backspace,
                NamedKey::Delete => Special::Delete,
                NamedKey::Insert => Special::Insert,
                NamedKey::ArrowUp => Special::Up,
                NamedKey::ArrowDown => Special::Down,
                NamedKey::ArrowLeft => Special::Left,
                NamedKey::ArrowRight => Special::Right,
                NamedKey::Home => Special::Home,
                NamedKey::End => Special::End,
                NamedKey::PageUp => Special::PageUp,
                NamedKey::PageDown => Special::PageDown,
                // Space is a character to both editors, and one they
                // spell out instead of passing through.
                NamedKey::Space => {
                    return Some(Stroke {
                        key: StrokeKey::Char(' '),
                        ctrl: press.ctrl,
                        alt: press.alt,
                        shift: false,
                    });
                }
                _ => return None,
            };
            return Some(Stroke {
                key: StrokeKey::Named(special),
                ctrl: press.ctrl,
                alt: press.alt,
                shift: press.shift,
            });
        }
        // A chord names the unshifted letter, Ctrl-A and never
        // Ctrl-Shift-a, so the key under the modifiers is what the
        // notation wants. Plain typing takes the text the press would
        // insert, which already has shift and Option composition applied.
        let character = if press.ctrl || press.alt {
            base_char(press)?
        } else {
            let text = press.text?;
            let mut chars = text.chars();
            match (chars.next(), chars.next()) {
                (Some(c), None) if !c.is_control() => c,
                _ => return None,
            }
        };
        Some(Stroke {
            key: StrokeKey::Char(character),
            ctrl: press.ctrl,
            alt: press.alt,
            shift: false,
        })
    }

    /// Kakoune's notation, as the `-ui json` client reads it.
    pub fn kakoune(&self) -> String {
        self.written(&KAKOUNE)
    }

    /// Neovim's notation, as `nvim_input` reads it.
    pub fn neovim(&self) -> String {
        self.written(&NEOVIM)
    }

    /// The stroke as `notation` spells it.
    pub fn written(&self, notation: &Notation) -> String {
        let name = match self.key {
            StrokeKey::Named(Special::Function(n)) => format!("{}{n}", notation.function),
            StrokeKey::Named(special) => notation.name(special).to_string(),
            StrokeKey::Char(c) => match notation.spelling(c) {
                Some(word) => word.to_string(),
                // A bare printable character needs no brackets, and
                // wrapping it would make the editor look for a key name.
                None if !self.ctrl && !self.alt => return c.to_string(),
                None => c.to_string(),
            },
        };
        let mut out = String::from("<");
        if self.ctrl {
            out.push_str(notation.ctrl);
        }
        if self.alt {
            out.push_str(notation.alt);
        }
        if self.shift && matches!(self.key, StrokeKey::Named(_)) {
            out.push_str(notation.shift);
        }
        out.push_str(&name);
        out.push('>');
        out
    }
}

/// How one editor spells keys: its modifier prefixes, the word it has for
/// each key that carries no character, and the characters it wants
/// spelled out because they would otherwise open its notation.
pub struct Notation {
    ctrl: &'static str,
    alt: &'static str,
    shift: &'static str,
    /// What a function key's number follows.
    function: char,
    named: &'static [(Special, &'static str)],
    spelled: &'static [(char, &'static str)],
}

impl Notation {
    fn name(&self, special: Special) -> &'static str {
        self.named.iter().find(|(key, _)| *key == special).map_or("", |(_, name)| name)
    }

    fn spelling(&self, c: char) -> Option<&'static str> {
        self.spelled.iter().find(|(key, _)| *key == c).map(|(_, word)| *word)
    }
}

pub const KAKOUNE: Notation = Notation {
    ctrl: "c-",
    alt: "a-",
    shift: "s-",
    // Kakoune reads a function key only with a capital F.
    function: 'F',
    named: &[
        (Special::Escape, "esc"),
        (Special::Enter, "ret"),
        (Special::Tab, "tab"),
        (Special::Backspace, "backspace"),
        (Special::Delete, "del"),
        (Special::Insert, "ins"),
        (Special::Up, "up"),
        (Special::Down, "down"),
        (Special::Left, "left"),
        (Special::Right, "right"),
        (Special::Home, "home"),
        (Special::End, "end"),
        (Special::PageUp, "pageup"),
        (Special::PageDown, "pagedown"),
    ],
    // Angle brackets open Kakoune's own notation, so a typed one is
    // spelled out.
    spelled: &[(' ', "space"), ('<', "lt"), ('>', "gt")],
};

pub const NEOVIM: Notation = Notation {
    ctrl: "C-",
    alt: "A-",
    shift: "S-",
    function: 'F',
    named: &[
        (Special::Escape, "Esc"),
        (Special::Enter, "CR"),
        (Special::Tab, "Tab"),
        (Special::Backspace, "BS"),
        (Special::Delete, "Del"),
        (Special::Insert, "Insert"),
        (Special::Up, "Up"),
        (Special::Down, "Down"),
        (Special::Left, "Left"),
        (Special::Right, "Right"),
        (Special::Home, "Home"),
        (Special::End, "End"),
        (Special::PageUp, "PageUp"),
        (Special::PageDown, "PageDown"),
    ],
    // `<` opens a key name to nvim_input; nothing else does, so only it
    // needs spelling out.
    spelled: &[(' ', "Space"), ('<', "lt")],
};

/// The letter under a chord: the press with Option composition undone,
/// lowercased, since both notations name chords by the unshifted key.
fn base_char(press: &KeyPress) -> Option<char> {
    let key = press.key_unmodified.as_ref().unwrap_or(press.key);
    let Key::Character(text) = key else {
        return None;
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) => Some(c.to_ascii_lowercase()),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::super::widgets::fixtures::press;
    use super::*;

    fn stroke(key: StrokeKey, ctrl: bool, alt: bool, shift: bool) -> Stroke {
        Stroke {
            key,
            ctrl,
            alt,
            shift,
        }
    }

    /// A key a notation has no word for would go out as `<>`, which
    /// neither editor reads as anything.
    #[test]
    fn both_notations_have_a_word_for_every_key_without_a_character() {
        let keys = [
            Special::Escape,
            Special::Enter,
            Special::Tab,
            Special::Backspace,
            Special::Delete,
            Special::Insert,
            Special::Up,
            Special::Down,
            Special::Left,
            Special::Right,
            Special::Home,
            Special::End,
            Special::PageUp,
            Special::PageDown,
        ];
        for notation in [&KAKOUNE, &NEOVIM] {
            for key in keys {
                let written = stroke(StrokeKey::Named(key), false, false, false).written(notation);
                assert!(written.len() > 2, "{key:?} is written {written:?}");
            }
        }
    }

    #[test]
    fn function_key_modifiers_reach_both_editors() {
        let key = Key::Named(NamedKey::F12);
        let mut press = press(&key, None);
        press.ctrl = true;
        press.shift = true;
        let stroke = Stroke::from_press(&press).unwrap();
        assert_eq!(stroke.kakoune(), "<c-s-F12>");
        assert_eq!(stroke.neovim(), "<C-S-F12>");
    }

    #[test]
    fn the_space_bar_is_sent_as_a_space() {
        // winit names the space bar, and carries the character it types.
        let named = Key::Named(NamedKey::Space);
        let stroke = Stroke::from_press(&press(&named, Some(" "))).expect("a stroke");
        assert_eq!(stroke.kakoune(), "<space>");
        assert_eq!(stroke.neovim(), "<Space>");
        // A keyboard layout that reports it as a character reaches the
        // same place.
        let character = Key::Character(" ".into());
        let stroke = Stroke::from_press(&press(&character, Some(" "))).expect("a stroke");
        assert_eq!(stroke.kakoune(), "<space>");
    }

    #[test]
    fn a_typed_letter_is_sent_as_itself() {
        let key = Key::Character("h".into());
        let stroke = Stroke::from_press(&press(&key, Some("h"))).expect("a stroke");
        assert_eq!(stroke.kakoune(), "h");
    }

    #[test]
    fn a_press_that_types_nothing_is_not_sent() {
        let key = Key::Named(NamedKey::Shift);
        assert!(Stroke::from_press(&press(&key, None)).is_none());
    }

    #[test]
    fn a_plain_letter_needs_no_brackets_in_either_notation() {
        let press = stroke(StrokeKey::Char('w'), false, false, false);
        assert_eq!(press.kakoune(), "w");
        assert_eq!(press.neovim(), "w");
    }

    #[test]
    fn the_two_editors_spell_the_same_chord_differently() {
        let press = stroke(StrokeKey::Char('a'), true, false, false);
        assert_eq!(press.kakoune(), "<c-a>");
        assert_eq!(press.neovim(), "<C-a>");
    }

    #[test]
    fn a_named_key_is_bracketed_under_its_editors_own_name() {
        let escape = stroke(StrokeKey::Named(Special::Escape), false, false, false);
        assert_eq!(escape.kakoune(), "<esc>");
        assert_eq!(escape.neovim(), "<Esc>");
        let enter = stroke(StrokeKey::Named(Special::Enter), false, false, false);
        assert_eq!(enter.kakoune(), "<ret>");
        assert_eq!(enter.neovim(), "<CR>");
    }

    #[test]
    fn space_is_named_rather_than_sent_as_a_blank() {
        let press = stroke(StrokeKey::Char(' '), false, false, false);
        assert_eq!(press.kakoune(), "<space>");
        assert_eq!(press.neovim(), "<Space>");
    }

    #[test]
    fn a_typed_angle_bracket_is_spelled_out_so_it_opens_no_key_name() {
        let less = stroke(StrokeKey::Char('<'), false, false, false);
        assert_eq!(less.kakoune(), "<lt>");
        assert_eq!(less.neovim(), "<lt>");
        // Only Kakoune reads a closing bracket as notation.
        let greater = stroke(StrokeKey::Char('>'), false, false, false);
        assert_eq!(greater.kakoune(), "<gt>");
        assert_eq!(greater.neovim(), ">");
    }

    #[test]
    fn shift_is_written_only_where_the_character_does_not_carry_it() {
        // An uppercase letter arrives as its own character.
        let letter = stroke(StrokeKey::Char('A'), false, false, false);
        assert_eq!(letter.kakoune(), "A");
        let tab = stroke(StrokeKey::Named(Special::Tab), false, false, true);
        assert_eq!(tab.kakoune(), "<s-tab>");
        assert_eq!(tab.neovim(), "<S-Tab>");
    }

    #[test]
    fn both_modifiers_are_written_in_the_order_each_editor_reads() {
        let press = stroke(StrokeKey::Char('x'), true, true, false);
        assert_eq!(press.kakoune(), "<c-a-x>");
        assert_eq!(press.neovim(), "<C-A-x>");
    }
}
