//! The AppKit menu bar: the spec in `super::menu` built into an NSMenu.
//!
//! Only Command chords get key equivalents. AppKit matches an item's key
//! equivalent before winit sees the press, so binding the bare keys (`j`,
//! `g`, the `m` sequences) here would swallow them everywhere, typing
//! included. An uppercase equivalent is how a menu item asks for Shift.
//!
//! Those bare bindings still have to be visible: a menu that hides them
//! teaches nothing. AppKit draws a shortcut only for an equivalent it also
//! matches, so the item's title carries its own: an attributed title with
//! the keys past a left-aligned tab stop, in a column the menu's widest
//! title decides. Left, not right: AppKit right-aligns a Command chord
//! because the modifier run varies and the final key is what the eye looks
//! for, but these hints are keys typed in order (`m r`, `o t`, `^J`), and
//! reading one starts at its first key, so that is what lines up.

use crate::gui::menu::{Item, MenuCommand, Role, Shortcut, from_tag, spec, tag_of};

/// Builds the bar and makes it the application's. `dispatch` is called on
/// the main thread with the command whose item was picked.
pub fn install(keymap: &crate::gui::keys::Keymap, dispatch: impl Fn(MenuCommand) + 'static) {
    use objc2::{MainThreadMarker, MainThreadOnly};
    use objc2_app_kit::{NSApplication, NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    let Some(mtm) = MainThreadMarker::new() else { return };
    DISPATCH.with_borrow_mut(|slot| *slot = Some(Box::new(dispatch)));
    // A menu item does not retain its target, so the one every command item
    // points at has to outlive the bar.
    let target = TARGET.with_borrow_mut(|slot| slot.get_or_insert_with(|| MenuTarget::new(mtm)).clone());

    let application = NSApplication::sharedApplication(mtm);
    let bar = NSMenu::new(mtm);
    for menu in spec(keymap) {
        let submenu = NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(menu.title));
        fill(&submenu, &menu.items, &target, mtm);
        // The bar's own items are titleless holders; the submenu's title is
        // what the menu bar shows.
        let holder = NSMenuItem::new(mtm);
        holder.setSubmenu(Some(&submenu));
        bar.addItem(&holder);
        match menu.role {
            Role::Windows => application.setWindowsMenu(Some(&submenu)),
            Role::Help => application.setHelpMenu(Some(&submenu)),
            Role::Plain => {}
        }
    }
    application.setMainMenu(Some(&bar));
}

fn fill(
    menu: &objc2_app_kit::NSMenu,
    items: &[Item],
    target: &MenuTarget,
    mtm: objc2::MainThreadMarker,
) {
    use objc2::runtime::Sel;
    use objc2::{sel, MainThreadOnly};
    use objc2_app_kit::{NSMenu, NSMenuItem};
    use objc2_foundation::NSString;

    // One column for this menu, so its hints line up with each other.
    let column = hint_column(items);
    for item in items {
        let entry = match item {
            Item::Separator => NSMenuItem::separatorItem(mtm),
            Item::Command { title, command, shortcut } => {
                let entry = new_item(title, Some(sel!(menuAction:)), shortcut, column, mtm);
                unsafe { entry.setTarget(Some(target)) };
                entry.setTag(tag_of(*command));
                entry
            }
            // No target: the responder chain finds whoever answers, which
            // for these is NSApplication or the key window.
            Item::System { title, selector, shortcut } => {
                new_item(title, Some(Sel::register(selector)), shortcut, column, mtm)
            }
            Item::Submenu { title, items } => {
                let submenu =
                    NSMenu::initWithTitle(NSMenu::alloc(mtm), &NSString::from_str(title));
                fill(&submenu, items, target, mtm);
                let entry = new_item(title, None, &Shortcut::None, 0.0, mtm);
                entry.setSubmenu(Some(&submenu));
                entry
            }
        };
        menu.addItem(&entry);
    }
}

/// The gap between a menu's longest title and its shortcut column.
const HINT_GAP: f64 = 32.0;

/// Where a menu's shortcut column starts: past every title in it. Zero when
/// nothing in the menu needs a column.
fn hint_column(items: &[Item]) -> f64 {
    let attributes = menu_attributes(None);
    let width = |text: &str| {
        use objc2_app_kit::NSStringDrawing;
        unsafe { objc2_foundation::NSString::from_str(text).sizeWithAttributes(Some(&attributes)) }
            .width
    };
    let (mut titles, mut hinted) = (0.0f64, false);
    for item in items {
        hinted |= matches!(item.shortcut(), Shortcut::Hint(_));
        if let Some(title) = item.title() {
            titles = titles.max(width(title));
        }
    }
    if hinted { titles + HINT_GAP } else { 0.0 }
}

/// The menu font, optionally with a paragraph style — what titles are
/// measured and drawn with.
fn menu_attributes(
    paragraph: Option<&objc2_app_kit::NSParagraphStyle>,
) -> objc2::rc::Retained<
    objc2_foundation::NSDictionary<
        objc2_foundation::NSAttributedStringKey,
        objc2::runtime::AnyObject,
    >,
> {
    use objc2::runtime::AnyObject;
    use objc2_app_kit::{NSFont, NSFontAttributeName, NSParagraphStyleAttributeName};
    use objc2_foundation::NSDictionary;

    // Size 0 asks for the standard menu size.
    let font = NSFont::menuFontOfSize(0.0);
    match paragraph {
        None => NSDictionary::from_slices(
            &[unsafe { NSFontAttributeName }],
            &[&*font as &AnyObject],
        ),
        Some(paragraph) => NSDictionary::from_slices(
            &[unsafe { NSFontAttributeName }, unsafe { NSParagraphStyleAttributeName }],
            &[&*font as &AnyObject, paragraph],
        ),
    }
}

/// The item's title with its keys set in the shortcut column: a tab, and a
/// tab stop that starts whatever follows at `column`. No color of its own,
/// so a highlighted item still inverts the whole line.
fn shortcut_title(
    title: &str,
    hint: &str,
    column: f64,
) -> objc2::rc::Retained<objc2_foundation::NSAttributedString> {
    use objc2::AnyThread;
    use objc2_app_kit::{NSMutableParagraphStyle, NSTextAlignment, NSTextTab};
    use objc2_foundation::{NSArray, NSAttributedString, NSDictionary, NSString};

    let tab = unsafe {
        NSTextTab::initWithTextAlignment_location_options(
            NSTextTab::alloc(),
            NSTextAlignment::Left,
            column,
            &NSDictionary::new(),
        )
    };
    let paragraph = NSMutableParagraphStyle::new();
    paragraph.setTabStops(Some(&NSArray::from_slice(&[&*tab])));
    let text = NSString::from_str(&format!("{title}\t{hint}"));
    unsafe { NSAttributedString::new_with_attributes(&text, &menu_attributes(Some(&paragraph))) }
}

fn new_item(
    title: &str,
    action: Option<objc2::runtime::Sel>,
    shortcut: &Shortcut,
    column: f64,
    mtm: objc2::MainThreadMarker,
) -> objc2::rc::Retained<objc2_app_kit::NSMenuItem> {
    use objc2::MainThreadOnly;
    use objc2_app_kit::NSMenuItem;
    use objc2_foundation::NSString;

    let key = match shortcut {
        Shortcut::Key(key) => key,
        Shortcut::Hint(_) | Shortcut::None => "",
    };
    let entry = unsafe {
        NSMenuItem::initWithTitle_action_keyEquivalent(
            NSMenuItem::alloc(mtm),
            &NSString::from_str(title),
            action,
            &NSString::from_str(key),
        )
    };
    if let Shortcut::Hint(hint) = shortcut {
        entry.setAttributedTitle(Some(&shortcut_title(title, hint, column)));
    }
    entry
}

/// Hands a chosen menu item to the window.
type Dispatch = Box<dyn Fn(MenuCommand)>;

thread_local! {
    static DISPATCH: std::cell::RefCell<Option<Dispatch>> =
        const { std::cell::RefCell::new(None) };
    static TARGET: std::cell::RefCell<Option<objc2::rc::Retained<MenuTarget>>> =
        const { std::cell::RefCell::new(None) };
}

objc2::define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // implements no Drop.
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "InboxctlMenuTarget"]
    struct MenuTarget;

    impl MenuTarget {
        /// Every command item's action. The item's tag is all AppKit
        /// carries back, so it names the command.
        #[unsafe(method(menuAction:))]
        fn menu_action(&self, sender: &objc2_app_kit::NSMenuItem) {
            let Some(command) = from_tag(sender.tag()) else { return };
            DISPATCH.with_borrow(|slot| {
                if let Some(dispatch) = slot {
                    dispatch(command);
                }
            });
        }
    }
);

impl MenuTarget {
    fn new(mtm: objc2::MainThreadMarker) -> objc2::rc::Retained<Self> {
        use objc2::MainThreadOnly;
        unsafe { objc2::msg_send![Self::alloc(mtm), init] }
    }
}

