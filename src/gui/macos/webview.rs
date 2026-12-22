//! The WKWebView a message body renders in: an NSView subview over the
//! Body pane's html area, with the canvas drawing the pane frame and
//! headers underneath it. The page itself is built in `super::webview`.

use std::cell::RefCell;
use std::ptr::NonNull;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{Arc, Weak};

use block2::RcBlock;
use objc2::rc::Retained;
use objc2::runtime::{AnyObject, ProtocolObject};
use objc2::{
    AnyThread, DefinedClass, MainThreadMarker, MainThreadOnly, define_class, msg_send, sel,
};
use objc2_app_kit::{
    NSAppearance, NSAppearanceCustomization, NSAppearanceNameAqua, NSApplication, NSBitmapImageRep,
    NSCompositingOperation, NSDeviceRGBColorSpace, NSEvent, NSEventMask, NSEventModifierFlags,
    NSGraphicsContext, NSImage, NSView, NSWorkspace,
};
use objc2_foundation::{NSError, NSObject, NSObjectProtocol, NSPoint, NSRect, NSSize, NSString};
use objc2_web_kit::{
    WKContentWorld, WKNavigation, WKNavigationAction, WKNavigationActionPolicy,
    WKNavigationDelegate, WKNavigationType, WKSnapshotConfiguration, WKWebView,
    WKWebViewConfiguration,
};
use raw_window_handle::{HasWindowHandle, RawWindowHandle};

use crate::gui::draw::Rect;
use crate::gui::webview::{
    Blocking, SELECTION_SCRIPT, Still, follow_script, html_page, is_copy_chord, is_loaded_page,
    linked_part, opens_externally, replace_script,
};
use winit::window::Window;

pub struct HtmlView {
    parent: Retained<NSView>,
    webview: Retained<WKWebView>,
    /// The webview only holds a weak reference to it.
    _navigation_delegate: Retained<NavigationDelegate>,
    /// (message id, what the page blocks) currently loaded, so redraws
    /// don't re-load the page but unblocking does.
    loaded_for: Option<(i64, Blocking)>,
    /// Cleared by `load`, set by the navigation delegate once WebKit has
    /// the page on screen. Shared with the delegate, which runs on this
    /// same thread.
    committed: Arc<AtomicBool>,
    /// The Content-ID of the part a click in the page asked for, until
    /// `take_linked_part` collects it. Written by the navigation delegate
    /// — WebKit asks it on this same thread — and read by the event loop
    /// the delegate wakes.
    linked_part: Rc<RefCell<Option<String>>>,
    /// Watches for keys typed while the webview holds focus; see
    /// `install_key_monitor`.
    key_monitor: Option<Retained<AnyObject>>,
    /// The HTML of the page's selected range as of the last time the
    /// reader finished selecting. Written by the completion handler of
    /// an asynchronous `evaluateJavaScript` — WebKit answers on this
    /// same thread — and read synchronously by the reply keys, which
    /// cannot wait for a round trip. See `install_selection_monitor`.
    selection: Rc<RefCell<String>>,
    selection_monitor: Option<Retained<AnyObject>>,
    /// The body line the page is kept scrolled to, shared with the
    /// navigation delegate: a page WebKit has not committed yet cannot be
    /// scrolled, so the delegate does it the moment it can. `-1` is a view
    /// that follows nothing, which is every view but a compose preview.
    follow: Arc<AtomicI64>,
    /// The line `follow_line` last acted on, so a redraw that moves
    /// nothing costs no round trip into the page.
    followed: Option<usize>,
    /// The last picture WebKit handed back, held for as long as a modal
    /// stands over the pane. Written by the completion handler of
    /// `capture_still` — WebKit answers on this same thread — and read
    /// by the frame that draws it.
    still: Rc<RefCell<Option<Rc<Still>>>>,
    /// Whether a load leaves the last picture standing. The reader's pane
    /// takes a new page when the message changes, and a picture of the
    /// message before it is worth nothing; the composer's preview takes a
    /// new page on every keystroke, and the one before it is the same
    /// page a character shorter, which is what a recording wants to draw
    /// while the writer types.
    keeps_still: bool,
}

impl HtmlView {
    /// Best effort: `None` (no HTML rendering, text fallback remains)
    /// if the native view can't be reached.
    pub fn new(window: &Arc<Window>) -> Option<Self> {
        let mtm = MainThreadMarker::new()?;
        let RawWindowHandle::AppKit(handle) = window.window_handle().ok()?.as_raw() else {
            return None;
        };
        let parent = unsafe { Retained::retain(handle.ns_view.as_ptr().cast::<NSView>()) }?;
        let webview = unsafe {
            let configuration = WKWebViewConfiguration::new(mtm);
            configuration
                .defaultWebpagePreferences()
                .setAllowsContentJavaScript(false);
            WKWebView::initWithFrame_configuration(
                WKWebView::alloc(mtm),
                NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
                &configuration,
            )
        };
        webview.setHidden(true);
        // The page is white paper (see `PAGE_STYLE`), and a view left on
        // the system appearance tells WebKit otherwise while the reader
        // runs macOS in dark mode: mail that carries dark-mode CSS then
        // paints its text near-white on that white page. The stylesheet
        // says the same thing in CSS; this says it to the view, for the
        // parts of rendering CSS does not reach.
        if let Some(aqua) = unsafe { NSAppearance::appearanceNamed(NSAppearanceNameAqua) } {
            webview.setAppearance(Some(&aqua));
        }
        let committed = Arc::new(AtomicBool::new(false));
        let follow = Arc::new(AtomicI64::new(NOTHING_FOLLOWED));
        let linked_part = Rc::new(RefCell::new(None));
        let navigation_delegate = NavigationDelegate::new(
            mtm,
            Arc::clone(&committed),
            Arc::clone(&follow),
            Rc::clone(&linked_part),
            Arc::downgrade(window),
        );
        unsafe {
            webview.setNavigationDelegate(Some(ProtocolObject::from_ref(&*navigation_delegate)))
        };
        parent.addSubview(&webview);
        // WebKit registers the view for file drags and swallows a file
        // dropped on it, so a file dropped on the compose preview never
        // reached the window and was never attached. Unregistered, the drop
        // falls through to the window, which hands it to the composer.
        webview.unregisterDraggedTypes();
        let key_monitor = install_key_monitor(&parent, &webview);
        Some(HtmlView {
            parent,
            webview,
            _navigation_delegate: navigation_delegate,
            loaded_for: None,
            committed,
            linked_part,
            follow,
            followed: None,
            key_monitor,
            selection: Rc::new(RefCell::new(String::new())),
            selection_monitor: None,
            still: Rc::new(RefCell::new(None)),
            keeps_still: false,
        })
    }

    /// Starts tracking what the reader selects, so
    /// [`HtmlView::selection_html`] can answer. Only the view a reply
    /// quotes from needs it: the compose preview is a view nobody
    /// selects out of, and a monitor per view would run the read on
    /// every mouse-up for each open composer.
    pub fn watch_selection(&mut self) {
        if self.selection_monitor.is_none() {
            self.selection_monitor =
                install_selection_monitor(&self.webview, Rc::clone(&self.selection));
        }
    }

    /// Places the webview over `rect` (physical pixels, top-left origin).
    pub fn set_frame(&self, rect: Rect, scale: f64) {
        let (x, w, h) = (rect.x / scale, rect.w / scale, rect.h / scale);
        let y = if self.parent.isFlipped() {
            rect.y / scale
        } else {
            self.parent.frame().size.height - rect.y / scale - h
        };
        self.webview
            .setFrame(NSRect::new(NSPoint::new(x, y), NSSize::new(w, h)));
    }

    pub fn set_visible(&self, visible: bool) {
        self.webview.setHidden(!visible);
        // A page taken off screen with the keyboard still in it leaves
        // every key dead until something clicks elsewhere.
        if !visible {
            release_focus(&self.parent);
        }
    }

    /// Asks WebKit for a picture of what the page looks like now, to
    /// stand in for the view while a modal is up.
    ///
    /// WebKit renders in another process and answers this on its own
    /// schedule, so the picture lands a frame or two after the ask —
    /// `window` is redrawn when it does. It is asked for while the view
    /// is still on screen: a hidden view has nothing to photograph.
    pub fn capture_still(&self, window: &Arc<Window>) {
        let Some(mtm) = MainThreadMarker::new() else {
            return;
        };
        if self.webview.isHidden() || self.showing().is_none() {
            return;
        }
        let scale = window.scale_factor();
        let configuration = unsafe { WKSnapshotConfiguration::new(mtm) };
        // The view is about to be hidden for the modal, so waiting for
        // the next screen update is waiting for a screen this page is
        // no longer on. What it looks like now is the picture wanted.
        unsafe { configuration.setAfterScreenUpdates(false) };
        let store = Rc::clone(&self.still);
        let window = Arc::clone(window);
        let keeps = self.keeps_still;
        let handler = RcBlock::new(move |image: *mut NSImage, _error: *mut NSError| {
            let Some(image) = (unsafe { image.as_ref() }) else {
                return;
            };
            let Some(still) = still_pixels(image, scale) else {
                return;
            };
            // A page part-way through a load pictures as one flat color.
            // For a view that keeps its picture between loads that is
            // most snapshots taken while somebody types, and storing them
            // would blink the pane between the document and an empty
            // sheet; the picture already held is the better answer.
            if keeps && store.borrow().is_some() && is_flat(&still) {
                return;
            }
            *store.borrow_mut() = Some(Rc::new(still));
            window.request_redraw();
        });
        unsafe {
            self.webview
                .takeSnapshotWithConfiguration_completionHandler(Some(&configuration), &handler)
        };
    }

    /// The picture `capture_still` asked for, once WebKit has handed it
    /// over. `None` until then, and once the modal that wanted it is
    /// gone.
    pub fn still(&self) -> Option<Rc<Still>> {
        self.still.borrow().clone()
    }

    /// Drops the picture. What it shows is only true of the moment it
    /// was taken, so nothing keeps it past the modal it was taken for.
    pub fn clear_still(&self) {
        self.still.borrow_mut().take();
    }

    /// Keeps the last picture through a load, for a view whose pages are
    /// versions of one document.
    pub fn keep_still_across_loads(&mut self) {
        self.keeps_still = true;
    }

    pub fn load(&mut self, id: i64, html: &str, blocking: Blocking) {
        if self.loaded_for == Some((id, blocking)) {
            return;
        }
        // The selection and the still both belonged to the page being
        // replaced.
        self.selection.borrow_mut().clear();
        if !self.keeps_still {
            self.clear_still();
        }
        self.loaded_for = Some((id, blocking));
        self.committed.store(false, Ordering::Relaxed);
        let page = html_page(html, blocking);
        unsafe {
            self.webview
                .loadHTMLString_baseURL(&NSString::from_str(&page), None);
        }
    }

/// Puts a new version of the document on screen in place of the one
/// there: the page keeps its scroll position and the view never
/// shows the blank a fresh load starts from. For a page WebKit has
/// not committed yet, or one held back differently, this is a `load`.
///
/// The compose preview calls this on every keystroke; a load there
/// is a flash, and a page that starts back at the top before the
/// followed line is asked for again is a jump.
pub fn replace(&mut self, id: i64, html: &str, blocking: Blocking) {
    if self.loaded_for == Some((id, blocking)) {
        return;
    }
    let same_page = self.loaded_for.is_some_and(|(_, held)| held == blocking);
    if !same_page || !self.committed.load(Ordering::Relaxed) {
        self.load(id, html, blocking);
        return;
    }
    self.selection.borrow_mut().clear();
    self.loaded_for = Some((id, blocking));
    // The followed line may have moved with the text around it, so
    // the next `follow_line` has to ask for it again.
    self.followed = None;
    evaluate(&self.webview, &replace_script(html));
}

    /// The page handed to `load`, whether or not WebKit has drawn it yet.
    pub fn loaded(&self) -> Option<(i64, Blocking)> {
        self.loaded_for
    }

    /// The page WebKit has actually put on screen. Between `load` and the
    /// delegate's completion this is the previous page — `None` once the
    /// first `load` of the view's life is still in flight.
    pub fn showing(&self) -> Option<(i64, Blocking)> {
        self.committed
            .load(Ordering::Relaxed)
            .then_some(self.loaded_for)
            .flatten()
    }

    /// True while a load is in flight. WebKit announces its completion to
    /// the delegate and nothing else, so a caller that reveals the view on
    /// `showing` has to look again while this holds.
    pub fn awaiting_page(&self) -> bool {
        self.loaded_for.is_some() && !self.committed.load(Ordering::Relaxed)
    }

    /// The HTML of what the reader has selected in the page, if
    /// anything. Whitespace-only selections count as none.
    pub fn selection_html(&self) -> Option<String> {
        let selection = self.selection.borrow();
        (!selection.trim().is_empty()).then(|| selection.clone())
    }

    /// The part the reader last clicked a link to, once. A link into the
    /// message's own parts is a request for the file, not a page, so the
    /// delegate holds the Content-ID here for the app to save.
    pub fn take_linked_part(&self) -> Option<String> {
        self.linked_part.borrow_mut().take()
    }

    /// Scrolls the page by `points` CSS pixels (positive scrolls down).
    /// The keyboard has no native path into a WKWebView it isn't focused
    /// on, so this drives the page's own scroller. It runs in the default
    /// client world, which stays enabled while page scripts are off.
    pub fn scroll_by(&self, points: f64) {
        evaluate(&self.webview, &format!("window.scrollBy(0,{points});"));
    }

    /// Keeps the page scrolled to the body line being typed on. The
    /// compose preview reloads on every keystroke and a fresh page starts
    /// at the top, so the line has to be asked for again each time — from
    /// here when the page is already up, and from the navigation delegate
    /// when this call caught one still loading.
    pub fn follow_line(&mut self, line: usize) {
        self.follow.store(line as i64, Ordering::Relaxed);
        if self.followed == Some(line) {
            return;
        }
        self.followed = Some(line);
        if self.awaiting_page() {
            return;
        }
        evaluate(&self.webview, &follow_script(line));
    }
}

/// A view that is not following a line. The compose preview is the only
/// one that follows anything.
const NOTHING_FOLLOWED: i64 = -1;

/// Runs a script in the default client world, which stays enabled while
/// page scripts are off, and drops whatever it answers.
fn evaluate(webview: &WKWebView, script: &str) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    let script = NSString::from_str(script);
    unsafe {
        let world = WKContentWorld::defaultClientWorld(mtm);
        webview.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &script, None, &world, None,
        );
    }
}

impl Drop for HtmlView {
    fn drop(&mut self) {
        for monitor in [self.key_monitor.take(), self.selection_monitor.take()]
            .into_iter()
            .flatten()
        {
            unsafe { NSEvent::removeMonitor(&monitor) };
        }
        // The parent view owns its subviews, so dropping this side of the
        // pairing takes nothing off screen by itself: a closed composer
        // would leave its preview standing over the canvas, still drawing
        // the last page it was handed and still taking every click that
        // lands inside its frame.
        detach(&self.parent, &self.webview);
    }
}

/// Takes a webview out of the window: off the delegate, out of the view
/// hierarchy, and off the keyboard if it held it.
fn detach(parent: &NSView, webview: &WKWebView) {
    unsafe { webview.setNavigationDelegate(None) };
    webview.setHidden(true);
    webview.removeFromSuperview();
    release_focus(parent);
}

/// Reads an `NSImage` WebKit handed back into RGBA pixels the canvas
/// can draw.
///
/// The image is drawn into a bitmap of this program's own making
/// rather than read out of whatever representation WebKit chose: the
/// layout of that one is WebKit's business, while this one is known to
/// be eight bits a sample, four samples a pixel, unpadded. Drawing it
/// at `scale` also takes the picture at the resolution the pane is
/// drawn at instead of at point size.
/// How many rows and columns [`is_flat`] reads: the grid it makes spans
/// the picture, corner to corner.
const FLAT_SAMPLES: usize = 24;

/// Whether a picture is one color all over, which is what a page that has
/// not painted yet comes back as. Read over a grid instead of every pixel:
/// a page with anything on it fails within a few samples, and a blank one
/// costs a few hundred reads.
fn is_flat(still: &Still) -> bool {
    let Some(first) = still.rgba.get(0..4) else { return true };
    if still.width == 0 || still.height == 0 {
        return true;
    }
    let span = |index: usize, size: usize| index * (size - 1) / (FLAT_SAMPLES - 1);
    for row in 0..FLAT_SAMPLES {
        for column in 0..FLAT_SAMPLES {
            let at = (span(row, still.height) * still.width + span(column, still.width)) * 4;
            let Some(pixel) = still.rgba.get(at..at + 4) else { continue };
            if pixel != first {
                return false;
            }
        }
    }
    true
}

fn still_pixels(image: &NSImage, scale: f64) -> Option<Still> {
    let size = image.size();
    let width = (size.width * scale).round() as usize;
    let height = (size.height * scale).round() as usize;
    if width == 0 || height == 0 {
        return None;
    }
    let rep = unsafe {
        NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
            NSBitmapImageRep::alloc(),
            std::ptr::null_mut(),
            width as isize,
            height as isize,
            8,
            4,
            true,
            false,
            NSDeviceRGBColorSpace,
            (width * 4) as isize,
            32,
        )
    }?;
    let context = NSGraphicsContext::graphicsContextWithBitmapImageRep(&rep)?;
    NSGraphicsContext::saveGraphicsState_class();
    NSGraphicsContext::setCurrentContext(Some(&context));
    image.drawInRect_fromRect_operation_fraction(
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(width as f64, height as f64)),
        NSRect::new(NSPoint::new(0.0, 0.0), NSSize::new(0.0, 0.0)),
        NSCompositingOperation::Copy,
        1.0,
    );
    context.flushGraphics();
    NSGraphicsContext::restoreGraphicsState_class();
    let data = rep.bitmapData();
    if data.is_null() {
        return None;
    }
    let mut rgba =
        unsafe { std::slice::from_raw_parts(data.cast::<u8>(), width * height * 4) }.to_vec();
    // A page draws its own background, so what came back is opaque
    // whatever the alpha byte says; the canvas holds opaque pixels.
    for pixel in rgba.as_chunks_mut::<4>().0.iter_mut() {
        pixel[3] = 255;
    }
    Some(Still { width, height, rgba })
}

/// Keeps [`HtmlView::selection_html`] answerable without a round trip.
///
/// The selection lives in the web content process, and reading it is
/// asynchronous — but `n r` has to decide what to quote in the same
/// press that opens the composer. So the selection is read *ahead* of
/// being asked for: when the reader lets go of the mouse, or lifts a
/// key that could have extended a selection, the answer is fetched and
/// cached, and by the time any key opens a reply it is already there.
///
/// Selecting is the only thing that changes it — page scripts are off
/// — so these two events cover every way the selection moves.
fn install_selection_monitor(
    webview: &Retained<WKWebView>,
    selection: Rc<RefCell<String>>,
) -> Option<Retained<AnyObject>> {
    let webview = webview.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        read_selection(&webview, Rc::clone(&selection));
        (unsafe { event.as_ref() } as *const NSEvent).cast_mut()
    });
    unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(
            NSEventMask::LeftMouseUp | NSEventMask::KeyUp,
            &handler,
        )
    }
}

/// Asks the page for its selected range and stores the answer. WebKit
/// calls the completion handler on the main thread, which is this one,
/// so the `RefCell` is never contended.
///
/// Only a page that holds focus is asked. Selecting requires clicking
/// into the page, so every read that can find something happens while
/// the page is focused — but `install_key_monitor` hands first
/// responder back to the app on the first plain key press, which is
/// the `n` of `n r`. Asking an unfocused page on that key's release
/// answers for a page that is no longer the one being pointed at, and
/// the empty answer would wipe the selection the reply is opening to
/// quote.
fn read_selection(webview: &WKWebView, selection: Rc<RefCell<String>>) {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    if !holds_focus(webview) {
        return;
    }
    let completion = RcBlock::new(move |result: *mut AnyObject, _error: *mut NSError| {
        let html = NonNull::new(result)
            .and_then(|result| unsafe { Retained::retain(result.as_ptr()) })
            .and_then(|result| result.downcast::<NSString>().ok())
            .map(|result| result.to_string())
            .unwrap_or_default();
        *selection.borrow_mut() = html;
    });
    let script = NSString::from_str(SELECTION_SCRIPT);
    unsafe {
        let world = WKContentWorld::defaultClientWorld(mtm);
        webview.evaluateJavaScript_inFrame_inContentWorld_completionHandler(
            &script,
            None,
            &world,
            Some(&completion),
        );
    }
}

/// Clicking inside the webview makes it the window's first responder, and
/// AppKit then routes every key press to the web content — `j`, `k` and
/// the rest stop reaching the app for good, since nothing hands focus
/// back. This watches key presses the app never sees and returns first
/// responder to the window's own view before the press is dispatched, so
/// the app handles it.
///
/// Every press but the copy chords. A chord left with the page would be
/// a dead key: the page has no menu of its own here, so nothing turns
/// Cmd-C into a copy, and the keyboard would stay in the page for the
/// next press too. So a copy is carried out from here instead, on the
/// page's own selection, which is what the reader pointed at and what
/// the context menu's Copy takes. The press is then spent. Handing
/// focus back on it would drop the selection it copied, and the app's
/// own copy would overwrite the pasteboard with a selection made
/// somewhere else.
fn install_key_monitor(
    parent: &Retained<NSView>,
    webview: &Retained<WKWebView>,
) -> Option<Retained<AnyObject>> {
    let parent = parent.clone();
    let webview = webview.clone();
    let handler = RcBlock::new(move |event: NonNull<NSEvent>| -> *mut NSEvent {
        let event = unsafe { event.as_ref() };
        if holds_focus(&webview) && is_copy_press(event) {
            copy_selection();
            return std::ptr::null_mut();
        }
        release_focus(&parent);
        (event as *const NSEvent).cast_mut()
    });
    unsafe {
        NSEvent::addLocalMonitorForEventsMatchingMask_handler(NSEventMask::KeyDown, &handler)
    }
}

/// Whether the key press is one of the app's copy chords.
fn is_copy_press(event: &NSEvent) -> bool {
    let flags = event.modifierFlags();
    let Some(character) = event.charactersIgnoringModifiers() else {
        return false;
    };
    is_copy_chord(
        &character.to_string(),
        flags.contains(NSEventModifierFlags::Command),
        flags.contains(NSEventModifierFlags::Control),
        flags.contains(NSEventModifierFlags::Option),
        flags.contains(NSEventModifierFlags::Shift),
    )
}

/// Copies what is selected in the focused page. The action goes to the
/// responder chain, not to the webview itself: WebKit nests the view
/// that holds the selection, and that view is the one with the copy.
/// It is the same one the context menu's Copy reaches, so the clipboard
/// gets the page's rich text, not a flattened line.
fn copy_selection() {
    let Some(mtm) = MainThreadMarker::new() else {
        return;
    };
    unsafe {
        NSApplication::sharedApplication(mtm).sendAction_to_from(sel!(copy:), None, None);
    }
}

/// Hands first responder back to `parent` whenever the key window's
/// typing is going somewhere else.
///
/// It asks the window who holds focus rather than asking the page —
/// WebKit nests the view that actually takes the keys, and a first
/// responder that does not answer as an `NSView` reads as "the page does
/// not hold focus" while the page keeps every press. Anything that is
/// not the window's own canvas is handed back, so a hidden page cannot
/// keep the keyboard either.
fn release_focus(parent: &NSView) {
    let Some(window) = parent.window() else { return };
    if !window.isKeyWindow() {
        return;
    }
    let focused = window
        .firstResponder()
        .is_some_and(|responder| responder.isEqual(Some(&**parent)));
    if !focused {
        window.makeFirstResponder(Some(parent));
    }
}

/// Whether the page is where the key window's typing goes — the
/// webview itself, or one of the views WebKit nests inside it.
fn holds_focus(webview: &WKWebView) -> bool {
    webview
        .window()
        .filter(|window| window.isKeyWindow())
        .and_then(|window| window.firstResponder())
        .and_then(|responder| responder.downcast::<NSView>().ok())
        .is_some_and(|focused| focused.isDescendantOf(webview))
}

struct DelegateIvars {
    committed: Arc<AtomicBool>,
    /// See `HtmlView::follow`.
    follow: Arc<AtomicI64>,
    /// See `HtmlView::linked_part`.
    linked_part: Rc<RefCell<Option<String>>>,
    /// The window the view sits in, woken when a click leaves something
    /// for the app to act on: WebKit tells the delegate and nothing the
    /// event loop waits on.
    window: Weak<Window>,
}

define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // implements no Drop (the generated `dealloc` drops the ivars).
    #[unsafe(super(NSObject))]
    #[thread_kind = MainThreadOnly]
    #[name = "InboxctlWebviewNavigationDelegate"]
    #[ivars = DelegateIvars]
    struct NavigationDelegate;

    unsafe impl NSObjectProtocol for NavigationDelegate {}

    /// The body pane renders one message and stays on it. Left to itself
    /// WebKit would follow a clicked link in place, replacing the message
    /// with a live web page inside a view that has no address bar, no back
    /// and no way out. So the only navigation allowed is the message page
    /// `load` put there; a link the reader activates goes to the system
    /// instead, which opens it in the browser or mail client. A link to
    /// one of the message's own parts (`cid:`) is handed to the app, which
    /// saves the part the way a click on its name in the header does.
    unsafe impl WKNavigationDelegate for NavigationDelegate {
        #[unsafe(method(webView:decidePolicyForNavigationAction:decisionHandler:))]
        fn decide_policy(
            &self,
            _webview: &WKWebView,
            action: &WKNavigationAction,
            decision: &block2::DynBlock<dyn Fn(WKNavigationActionPolicy)>,
        ) {
            let url = unsafe { action.request() }.URL();
            let scheme = url
                .as_ref()
                .and_then(|url| url.scheme())
                .map(|scheme| scheme.to_string())
                .unwrap_or_default();
            if is_loaded_page(&scheme) {
                decision.call((WKNavigationActionPolicy::Allow,));
                return;
            }
            // Only a click travels; a redirect or a subframe the markup
            // asks for on its own gets no such reach.
            if unsafe { action.navigationType() } == WKNavigationType::LinkActivated
                && let Some(url) = url
            {
                if opens_externally(&scheme) {
                    NSWorkspace::sharedWorkspace().openURL(&url);
                } else if let Some(cid) =
                    url.absoluteString().and_then(|url| linked_part(&url.to_string()))
                {
                    *self.ivars().linked_part.borrow_mut() = Some(cid);
                    if let Some(window) = self.ivars().window.upgrade() {
                        window.request_redraw();
                    }
                }
            }
            decision.call((WKNavigationActionPolicy::Cancel,));
        }

        /// WebKit has the loaded page on screen; the pane may reveal it.
        #[unsafe(method(webView:didFinishNavigation:))]
        fn did_finish(&self, webview: &WKWebView, _navigation: Option<&WKNavigation>) {
            self.ivars().committed.store(true, Ordering::Relaxed);
            // The page the composer just reloaded is at the top; the line
            // being typed on may be anywhere in it.
            let line = self.ivars().follow.load(Ordering::Relaxed);
            if line >= 0 {
                evaluate(webview, &follow_script(line as usize));
            }
        }

        /// A load that will never finish still has to end the wait, or the
        /// pane would hold an empty html area and keep looking for a page
        /// that is not coming. Cancelled link navigations land here too;
        /// the message page they interrupted is already on screen.
        #[unsafe(method(webView:didFailNavigation:withError:))]
        fn did_fail(
            &self,
            _webview: &WKWebView,
            _navigation: Option<&WKNavigation>,
            _error: &NSError,
        ) {
            self.ivars().committed.store(true, Ordering::Relaxed);
        }

        #[unsafe(method(webView:didFailProvisionalNavigation:withError:))]
        fn did_fail_provisional(
            &self,
            _webview: &WKWebView,
            _navigation: Option<&WKNavigation>,
            _error: &NSError,
        ) {
            self.ivars().committed.store(true, Ordering::Relaxed);
        }
    }
);

impl NavigationDelegate {
    fn new(
        mtm: MainThreadMarker,
        committed: Arc<AtomicBool>,
        follow: Arc<AtomicI64>,
        linked_part: Rc<RefCell<Option<String>>>,
        window: Weak<Window>,
    ) -> Retained<Self> {
        let this = Self::alloc(mtm).set_ivars(DelegateIvars { committed, follow, linked_part, window });
        unsafe { msg_send![super(this), init] }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn still(width: usize, height: usize, fill: u8) -> Still {
        Still { width, height, rgba: vec![fill; width * height * 4] }
    }

    /// A page that has not painted comes back one color all over, and a
    /// take drawing the picture it already has beats blinking to that.
    #[test]
    fn a_picture_of_one_color_is_read_as_a_page_that_has_not_painted() {
        assert!(is_flat(&still(64, 48, 255)));
        assert!(is_flat(&still(1, 1, 0)));
        assert!(is_flat(&Still { width: 0, height: 0, rgba: Vec::new() }));
    }

    /// Anything drawn on the page, wherever it falls on the grid this
    /// reads over.
    #[test]
    fn a_picture_with_anything_on_it_is_kept() {
        let mut page = still(64, 48, 255);
        let at = (30 * 64 + 30) * 4;
        page.rgba[at..at + 4].copy_from_slice(&[10, 20, 30, 255]);
        assert!(!is_flat(&page));

        let mut wide = still(1200, 900, 255);
        let corner = (899 * 1200 + 1199) * 4;
        wide.rgba[corner..corner + 4].copy_from_slice(&[0, 0, 0, 255]);
        assert!(!is_flat(&wide), "the grid reaches the far corner");
    }
}
