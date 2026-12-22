//! What Option means on this platform, and how the window is told.

use crate::settings::config::AltGr;
use winit::event::{KeyEvent, Modifiers};
use winit::event::ElementState;
use winit::keyboard::{Key, ModifiersKeyState, NamedKey};
use std::cell::Cell;

/// The press with Option composition undone, for an Alt chord: macOS
/// reports Option-b as `Character("∫")`. The layout supplies the key
/// with Shift still applied, so Alt-Shift-7 on German is Alt-`/`, the
/// same character a plain press of those keys types.
pub fn key_without_option(event: &KeyEvent, modifiers: &Modifiers, alt: bool) -> Option<Key> {
    use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
    use winit::platform::scancode::PhysicalKeyExtScancode;
    if !alt {
        return None;
    }
    let unmodified = match event.key_without_modifiers() {
        Key::Character(text) => Some(text),
        _ => None,
    };
    let shifted = event.physical_key.to_scancode().and_then(|code| {
        let code = resolve_code(&Active, code as u16, unmodified.as_deref());
        layout::translate(code, modifiers.state().shift_key(), false, &mut 0, true)
    });
    match shifted {
        Some(text) if !text.is_empty() && !text.chars().any(char::is_control) => {
            Some(Key::Character(text.as_str().into()))
        }
        _ => Some(event.key_without_modifiers()),
    }
}

/// Whether a press with Option/Alt down counts as the Alt modifier (a
/// chord like Alt-B) or as AltGr composition (typing "ż"). The configured
/// `altgr` side composes; the other side is Alt.
///
/// macOS reports which Option key is down only on real hardware events.
/// Events reposted by key remappers carry the summary Alt flag with
/// neither side set; for those the composed text decides — an Option that
/// changed what the key types was doing layout work, not modifying.
pub fn alt_is_meta(event: &KeyEvent, modifiers: &Modifiers, altgr: AltGr) -> bool {
    if !modifiers.state().alt_key() {
        return false;
    }
    let left = modifiers.lalt_state() == ModifiersKeyState::Pressed;
    let right = modifiers.ralt_state() == ModifiersKeyState::Pressed;
    match alt_side_is_meta(left, right, altgr) {
        Some(meta) => meta,
        None => !option_composed(event),
    }
}

fn alt_side_is_meta(left: bool, right: bool, altgr: AltGr) -> Option<bool> {
    if !left && !right {
        return None;
    }
    Some(match altgr {
        AltGr::None => true,
        AltGr::Left => right,
        AltGr::Right => left,
        AltGr::Both => false,
    })
}

/// Option composed iff it changed the character the key types, beyond
/// what shift accounts for ("ż" from the Z key — but not "Z" from it).
fn option_composed(event: &KeyEvent) -> bool {
    use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
    let (Key::Character(typed), Key::Character(base)) =
        (&event.logical_key, &event.key_without_modifiers())
    else {
        return false;
    };
    typed.to_lowercase() != base.to_lowercase()
}

/// The winit window setting matching an `altgr` choice: the side that is
/// NOT AltGr is the one macOS should treat as Alt (stripping its
/// composition so chords see the plain key).
pub fn option_as_alt(altgr: AltGr) -> winit::platform::macos::OptionAsAlt {
    use winit::platform::macos::OptionAsAlt;
    match altgr {
        AltGr::None => OptionAsAlt::Both,
        AltGr::Left => OptionAsAlt::OnlyRight,
        AltGr::Right => OptionAsAlt::OnlyLeft,
        AltGr::Both => OptionAsAlt::None,
    }
}

/// What the keyboard layout itself types for a press, where the window
/// never reported it: the character behind an Option chord macOS stripped
/// for Alt, and the character a dead key composes with the next press.
pub struct Typed {
    pub key: Key,
    pub text: String,
    /// `text` goes in ahead of the press, which then acts as itself: the
    /// "`" a waiting dead key leaves before an Enter or an arrow.
    pub leading: bool,
}

thread_local! {
    /// The layout state a dead key left for the next press to compose with.
    static DEAD_KEY: Cell<u32> = const { Cell::new(0) };
}

/// The text the layout types for this press when the event lacks it.
///
/// Two cases. A layout that puts ASCII punctuation under Option (German
/// Option-L is "@", Option-5 is "[") types it from either Option key:
/// Alt chords never name those characters, and without them an address
/// cannot be written. A dead key ("^", or Shift-´ for "`" on German)
/// leaves state behind, and the next press types what the two compose to
/// ("ê", "`" itself, or the "`" and then the key).
pub fn layout_text(event: &KeyEvent, modifiers: &Modifiers, alt: bool) -> Option<Typed> {
    use winit::platform::modifier_supplement::KeyEventExtModifierSupplement;
    use winit::platform::scancode::PhysicalKeyExtScancode;
    if event.state != ElementState::Pressed {
        return None;
    }
    let state = modifiers.state();
    // Shift on its way to "E" must not spend the "^" waiting for it.
    if let Key::Named(named) = &event.logical_key
        && matches!(named, NamedKey::Shift | NamedKey::Alt | NamedKey::Control | NamedKey::Super | NamedKey::CapsLock)
    {
        return None;
    }
    let unmodified = match event.key_without_modifiers() {
        Key::Character(text) => Some(text),
        _ => None,
    };
    let code = resolve_code(&Active, event.physical_key.to_scancode()? as u16, unmodified.as_deref());
    if state.super_key() || state.control_key() {
        DEAD_KEY.set(0);
        return None;
    }
    let kind = match &event.logical_key {
        Key::Dead(_) => PressKind::Dead,
        Key::Named(NamedKey::Backspace | NamedKey::Escape) => PressKind::Cancel,
        _ => PressKind::Other,
    };
    let shift = state.shift_key();
    let mut pending = DEAD_KEY.get();
    let composed = compose(&Active, &mut pending, kind, code, shift, state.alt_key() && !alt);
    DEAD_KEY.set(pending);
    match composed {
        Composed::Text(text) => return typed(text, false),
        Composed::Then(text) => return typed(text, true),
        Composed::Swallow => return Some(Typed { key: Key::Dead(None), text: String::new(), leading: false }),
        Composed::Keep => {}
    }
    if !alt {
        return None;
    }
    let with_option = Active.translate(code, shift, true, &mut 0, true)?;
    let without = Active.translate(code, shift, false, &mut 0, true)?;
    option_types(&with_option, &without).and_then(|c| typed(c.to_string(), false))
}

/// What a press is to a dead key waiting for it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PressKind {
    /// A dead key of its own.
    Dead,
    /// Backspace or Escape: takes the waiting accent back, as the marked
    /// accent of a native text field goes.
    Cancel,
    /// Anything else, typing or not.
    Other,
}

/// What a press comes to with the dead-key state the layout holds.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Composed {
    /// Nothing waits: the press is read as the window reported it.
    Keep,
    /// The press only changed the waiting state, and types nothing.
    Swallow,
    /// The press types this text in its place.
    Text(String),
    /// This text goes in, and the press then acts as itself.
    Then(String),
}

/// Runs one press through the layout's dead-key state in `pending`.
///
/// The layout decides every case, so this asks it and splits the answer.
/// German Shift-´ twice is "`" with a dead key waiting again, the way
/// "```" is typed; a waiting "`" before Enter, Tab or an arrow comes out
/// as "`" and a control character, which is the "`" and then the key.
fn compose(layout: &impl Layout, pending: &mut u32, kind: PressKind, code: u16, shift: bool, option: bool) -> Composed {
    if kind != PressKind::Dead && *pending == 0 {
        return Composed::Keep;
    }
    if kind == PressKind::Cancel {
        *pending = 0;
        return Composed::Swallow;
    }
    let mut dead = *pending;
    let text = layout.translate(code, shift, option, &mut dead, false).unwrap_or_default();
    *pending = dead;
    let printable: String = text.chars().take_while(|c| !c.is_control()).collect();
    match (kind, printable.is_empty(), printable.len() < text.len()) {
        (PressKind::Dead, true, _) => Composed::Swallow,
        (_, true, _) => Composed::Keep,
        (_, false, true) => Composed::Then(printable),
        (_, false, false) => Composed::Text(printable),
    }
}

/// The key code of the press. winit names two keys `Backquote` and hands
/// back one code for both, which on an ISO keyboard is the key beside
/// Shift ("<" on German) where the press was the key left of 1 ("^").
/// What the key types with no modifiers tells the two apart.
fn resolve_code(layout: &impl Layout, code: u16, unmodified: Option<&str>) -> u16 {
    const GRAVE: u16 = 0x32;
    const ISO_SECTION: u16 = 0x0A;
    if code != GRAVE {
        return code;
    }
    let types = |code| layout.translate(code, false, false, &mut 0, true);
    match unmodified {
        Some(text) if types(GRAVE).as_deref() != Some(text) && types(ISO_SECTION).as_deref() == Some(text) => {
            ISO_SECTION
        }
        _ => GRAVE,
    }
}

fn typed(text: String, leading: bool) -> Option<Typed> {
    if text.is_empty() || text.chars().any(char::is_control) {
        return None;
    }
    Some(Typed { key: Key::Character(text.as_str().into()), text, leading })
}

/// The character an Option press types rather than chords: ASCII
/// punctuation that Option alone put on the key.
fn option_types(with_option: &str, without: &str) -> Option<char> {
    let mut chars = with_option.chars();
    let (Some(c), None) = (chars.next(), chars.next()) else {
        return None;
    };
    (c.is_ascii_punctuation() && with_option != without).then_some(c)
}

/// What a keyboard layout types for a key. `dead` carries dead-key state
/// in and out; a press that only starts a dead key types "".
trait Layout {
    fn translate(&self, code: u16, shift: bool, option: bool, dead: &mut u32, no_dead_keys: bool) -> Option<String>;
}

/// The layout the reader has selected now.
struct Active;

impl Layout for Active {
    fn translate(&self, code: u16, shift: bool, option: bool, dead: &mut u32, no_dead_keys: bool) -> Option<String> {
        layout::translate(code, shift, option, dead, no_dead_keys)
    }
}

mod layout {
    use core_foundation::base::{CFRelease, CFTypeRef};
    use core_foundation::data::CFDataRef;
    use core_foundation::string::CFStringRef;
    use std::ffi::c_void;

    // The Text Input Sources and Unicode Utilities calls that read the
    // active layout. Carbon has no binding crate in this tree.
    #[link(name = "Carbon", kind = "framework")]
    unsafe extern "C" {
        static kTISPropertyUnicodeKeyLayoutData: CFStringRef;
        #[cfg(test)]
        static kTISPropertyInputSourceID: CFStringRef;
        fn TISCopyCurrentKeyboardLayoutInputSource() -> CFTypeRef;
        #[cfg(test)]
        fn TISCreateInputSourceList(properties: CFTypeRef, include_all_installed: u8) -> CFTypeRef;
        fn TISGetInputSourceProperty(source: CFTypeRef, key: CFStringRef) -> *const c_void;
        fn LMGetKbdType() -> u8;
        fn UCKeyTranslate(
            layout: *const u8,
            virtual_key_code: u16,
            key_action: u16,
            modifier_key_state: u32,
            keyboard_type: u32,
            options: u32,
            dead_key_state: *mut u32,
            max_length: usize,
            actual_length: *mut usize,
            unicode: *mut u16,
        ) -> i32;
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFDataGetBytePtr(data: CFDataRef) -> *const u8;
    }

    const KEY_DOWN: u16 = 0;
    const NO_DEAD_KEYS: u32 = 1;
    // Carbon modifier bits, shifted down a byte as UCKeyTranslate wants.
    const SHIFT: u32 = 1 << 1;
    const OPTION: u32 = 1 << 3;

    /// What the active layout types for a key.
    pub fn translate(code: u16, shift: bool, option: bool, dead: &mut u32, no_dead_keys: bool) -> Option<String> {
        // SAFETY: the source is checked for null and released once read.
        unsafe {
            let source = TISCopyCurrentKeyboardLayoutInputSource();
            if source.is_null() {
                return None;
            }
            let typed = translate_in(source, code, shift, option, dead, no_dead_keys);
            CFRelease(source);
            typed
        }
    }

    /// What the layout of input source `source` types for a key.
    ///
    /// # Safety
    /// `source` is a live input source.
    unsafe fn translate_in(
        source: CFTypeRef,
        code: u16,
        shift: bool,
        option: bool,
        dead: &mut u32,
        no_dead_keys: bool,
    ) -> Option<String> {
        let modifiers = if shift { SHIFT } else { 0 } | if option { OPTION } else { 0 };
        let options = if no_dead_keys { NO_DEAD_KEYS } else { 0 };
        let mut buffer = [0u16; 8];
        let mut length = 0usize;
        // SAFETY: the layout data belongs to the live source; the buffer
        // and its length are passed together.
        unsafe {
            let data = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData) as CFDataRef;
            if data.is_null() {
                return None;
            }
            let status = UCKeyTranslate(
                CFDataGetBytePtr(data),
                code,
                KEY_DOWN,
                modifiers,
                LMGetKbdType() as u32,
                options,
                dead,
                buffer.len(),
                &mut length,
                buffer.as_mut_ptr(),
            );
            (status == 0).then(|| String::from_utf16_lossy(&buffer[..length.min(buffer.len())]))
        }
    }

    /// An installed layout read by its identifier, without selecting it:
    /// what the tests type on, whatever layout the machine has selected.
    #[cfg(test)]
    pub struct Named {
        list: CFTypeRef,
        source: CFTypeRef,
    }

    #[cfg(test)]
    impl Named {
        pub fn new(id: &str) -> Option<Self> {
            use core_foundation::base::TCFType;
            use core_foundation::dictionary::CFDictionary;
            use core_foundation::string::CFString;
            // SAFETY: the key is the framework's constant; the list is
            // checked for null and owned by the returned value.
            unsafe {
                let key = CFString::wrap_under_get_rule(kTISPropertyInputSourceID);
                let filter = CFDictionary::from_CFType_pairs(&[(key, CFString::new(id))]);
                let list = TISCreateInputSourceList(filter.as_CFTypeRef(), 1);
                if list.is_null() {
                    return None;
                }
                let array = list as core_foundation::array::CFArrayRef;
                if core_foundation::array::CFArrayGetCount(array) == 0 {
                    CFRelease(list);
                    return None;
                }
                let source = core_foundation::array::CFArrayGetValueAtIndex(array, 0);
                Some(Named { list, source })
            }
        }
    }

    #[cfg(test)]
    impl Drop for Named {
        fn drop(&mut self) {
            // SAFETY: the list was created for this value; the source is
            // held by it.
            unsafe { CFRelease(self.list) };
        }
    }

    #[cfg(test)]
    impl super::Layout for Named {
        fn translate(&self, code: u16, shift: bool, option: bool, dead: &mut u32, no_dead_keys: bool) -> Option<String> {
            // SAFETY: the source lives as long as the list that holds it.
            unsafe { translate_in(self.source, code, shift, option, dead, no_dead_keys) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_configured_altgr_side_composes_and_the_other_side_is_alt() {
        // (left, right) held → is the press an Alt chord?
        assert_eq!(alt_side_is_meta(true, false, AltGr::Right), Some(true));
        assert_eq!(alt_side_is_meta(false, true, AltGr::Right), Some(false));
        assert_eq!(alt_side_is_meta(true, false, AltGr::Left), Some(false));
        assert_eq!(alt_side_is_meta(false, true, AltGr::Left), Some(true));
        assert_eq!(alt_side_is_meta(true, false, AltGr::None), Some(true));
        assert_eq!(alt_side_is_meta(false, true, AltGr::Both), Some(false));
        // Both sides down: the non-AltGr side wins as Alt.
        assert_eq!(alt_side_is_meta(true, true, AltGr::Right), Some(true));
        // Remapper events name no side; the caller falls back to whether
        // Option composed a character.
        assert_eq!(alt_side_is_meta(false, false, AltGr::Right), None);
    }

    #[test]
    fn altgr_selects_the_option_key_reserved_for_typing() {
        use winit::platform::macos::OptionAsAlt;
        assert_eq!(option_as_alt(AltGr::None), OptionAsAlt::Both);
        assert_eq!(option_as_alt(AltGr::Left), OptionAsAlt::OnlyRight);
        assert_eq!(option_as_alt(AltGr::Right), OptionAsAlt::OnlyLeft);
    assert_eq!(option_as_alt(AltGr::Both), OptionAsAlt::None);
}

#[test]
fn option_types_punctuation_only_it_puts_on_the_key() {
    // German Option-L and Option-5.
    assert_eq!(option_types("@", "l"), Some('@'));
    assert_eq!(option_types("[", "5"), Some('['));
    // US Option-B composes a symbol an Alt chord may keep.
    assert_eq!(option_types("∫", "b"), None);
    // A key Option leaves alone stays a chord: Alt-- is not "-".
    assert_eq!(option_types("-", "-"), None);
    assert_eq!(option_types("L", "l"), None);
    assert_eq!(option_types("", "e"), None);
}

    // Hardware key codes (Carbon `kVK_*`), the same on every layout.
    const ACUTE: u16 = 0x18;
    const ISO_SECTION: u16 = 0x0A;
    const GRAVE: u16 = 0x32;
    const SPACE: u16 = 0x31;
    const ENTER: u16 = 0x24;
    const BACKSPACE: u16 = 0x33;
    const KEY_C: u16 = 0x08;
    const KEY_E: u16 = 0x0E;

    /// The German layout, read without selecting it, with the lock the
    /// layout tests share: Text Input Sources aborts when two threads
    /// call it at once. `None` where the system has no German layout,
    /// which skips the test.
    fn german() -> Option<(layout::Named, std::sync::MutexGuard<'static, ()>)> {
        static TIS: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let held = TIS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let named = layout::Named::new("com.apple.keylayout.German");
        if named.is_none() {
            eprintln!("skipped: no German layout installed");
        }
        // The layout goes before the lock: tuple fields drop in order.
        named.map(|named| (named, held))
    }

    /// Runs presses through one dead-key state, as one keyboard would.
    fn run(layout: &impl Layout, presses: &[(PressKind, u16, bool)]) -> Vec<Composed> {
        let mut pending = 0;
        presses.iter().map(|&(kind, code, shift)| compose(layout, &mut pending, kind, code, shift, false)).collect()
    }

    /// What the layout types for Shift-´ and Space, the plain way to a
    /// backtick, so the expectations are the layout's and not this file's.
    fn backtick(layout: &impl Layout) -> String {
        let mut dead = 0;
        layout.translate(ACUTE, true, false, &mut dead, false);
        layout.translate(SPACE, false, false, &mut dead, false).expect("Space ends the dead key")
    }

    #[test]
    fn german_backticks_type_however_the_next_key_ends_them() {
        let Some((de, _held)) = german() else { return };
        let tick = backtick(&de);
        let dead = (PressKind::Dead, ACUTE, true);
        // A code fence: each Shift-´ after the first types the waiting
        // backtick and waits again; Enter types the last and breaks the line.
        assert_eq!(
            run(&de, &[dead, dead, dead, (PressKind::Other, ENTER, false)]),
            [Composed::Swallow, Composed::Text(tick.clone()), Composed::Text(tick.clone()), Composed::Then(tick.clone())]
        );
        // Space types it alone; a letter it does not combine with follows it.
        assert_eq!(run(&de, &[dead, (PressKind::Other, SPACE, false)])[1], Composed::Text(tick.clone()));
        assert!(matches!(&run(&de, &[dead, (PressKind::Other, KEY_C, false)])[1],
            Composed::Text(text) if text.starts_with(&tick) && text.len() > tick.len()));
        // Backspace takes the waiting backtick back, and nothing waits after.
        assert_eq!(
            run(&de, &[dead, (PressKind::Cancel, BACKSPACE, false), (PressKind::Other, SPACE, false)]),
            [Composed::Swallow, Composed::Swallow, Composed::Keep]
        );
    }

    #[test]
    fn a_press_with_no_dead_key_waiting_is_left_to_the_window() {
        let Some((de, _held)) = german() else { return };
        for code in [SPACE, ENTER, KEY_C, KEY_E] {
            for kind in [PressKind::Other, PressKind::Cancel] {
                assert_eq!(compose(&de, &mut 0, kind, code, false, false), Composed::Keep);
            }
        }
    }

    #[test]
    fn the_key_left_of_one_is_told_from_the_key_beside_shift() {
        let Some((de, _held)) = german() else { return };
        let types = |code| de.translate(code, false, false, &mut 0, true);
        let section = types(ISO_SECTION);
        let grave = types(GRAVE);
        assert_eq!(resolve_code(&de, GRAVE, section.as_deref()), ISO_SECTION);
        assert_eq!(resolve_code(&de, GRAVE, grave.as_deref()), GRAVE);
        assert_eq!(resolve_code(&de, ACUTE, section.as_deref()), ACUTE);
        // And the "^" there composes once it is the key that was pressed.
        let composed = run(&de, &[(PressKind::Dead, ISO_SECTION, false), (PressKind::Other, KEY_E, false)]);
        let mut dead = 0;
        de.translate(ISO_SECTION, false, false, &mut dead, false);
        let expected = de.translate(KEY_E, false, false, &mut dead, false).expect("e ends the dead key");
        assert_eq!(composed[1], Composed::Text(expected));
    }
}
