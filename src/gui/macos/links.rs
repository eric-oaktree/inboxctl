//! `inboxctl://` URLs from Launch Services. The bundle's Info.plist
//! registers the scheme; AppKit delivers each opened URL as a `GURL` Apple
//! Event, launch included, and winit's delegate leaves those unhandled.
//!
//! The typed `NSAppleEventManager` bindings need `objc2-core-services` for
//! their four-character codes, so the two calls go through `msg_send!`.

type Dispatch = Box<dyn Fn(String)>;

thread_local! {
    static DISPATCH: std::cell::RefCell<Option<Dispatch>> = const { std::cell::RefCell::new(None) };
    static HANDLER: std::cell::RefCell<Option<objc2::rc::Retained<LinkHandler>>> =
        const { std::cell::RefCell::new(None) };
}

/// `kInternetEventClass` and `kAEGetURL`: both `'GURL'`.
const GET_URL: u32 = u32::from_be_bytes(*b"GURL");
/// `keyDirectObject`, where the event carries the URL.
const DIRECT_OBJECT: u32 = u32::from_be_bytes(*b"----");

/// Calls `dispatch` on the main thread with every URL the system opens in
/// this app. Call before the event loop runs, so the URL that launched
/// the app is not missed.
pub fn install(dispatch: impl Fn(String) + 'static) {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel, MainThreadMarker};

    let Some(mtm) = MainThreadMarker::new() else { return };
    DISPATCH.with_borrow_mut(|slot| *slot = Some(Box::new(dispatch)));
    // The manager does not retain its handler.
    let handler = HANDLER.with_borrow_mut(|slot| slot.get_or_insert_with(|| LinkHandler::new(mtm)).clone());
    let handler: &AnyObject = &handler;
    unsafe {
        let manager: *mut AnyObject = msg_send![class!(NSAppleEventManager), sharedAppleEventManager];
        let _: () = msg_send![
            manager,
            setEventHandler: handler,
            andSelector: sel!(handleGetURLEvent:withReplyEvent:),
            forEventClass: GET_URL,
            andEventID: GET_URL
        ];
    }
}

objc2::define_class!(
    // SAFETY: NSObject has no subclassing requirements, and the class
    // implements no Drop.
    #[unsafe(super(objc2_foundation::NSObject))]
    #[thread_kind = objc2::MainThreadOnly]
    #[name = "InboxctlLinkHandler"]
    struct LinkHandler;

    impl LinkHandler {
        #[unsafe(method(handleGetURLEvent:withReplyEvent:))]
        fn handle_get_url(&self, event: &objc2::runtime::AnyObject, _reply: &objc2::runtime::AnyObject) {
            use objc2::rc::Retained;
            use objc2::runtime::AnyObject;
            use objc2_foundation::NSString;

            let url: Option<Retained<NSString>> = unsafe {
                let parameter: Option<Retained<AnyObject>> =
                    objc2::msg_send![event, paramDescriptorForKeyword: DIRECT_OBJECT];
                match parameter {
                    Some(parameter) => objc2::msg_send![&parameter, stringValue],
                    None => None,
                }
            };
            let Some(url) = url else { return };
            let url = url.to_string();
            DISPATCH.with_borrow(|slot| {
                if let Some(dispatch) = slot {
                    dispatch(url);
                }
            });
        }
    }
);

impl LinkHandler {
    fn new(mtm: objc2::MainThreadMarker) -> objc2::rc::Retained<Self> {
        use objc2::MainThreadOnly;
        unsafe { objc2::msg_send![Self::alloc(mtm), init] }
    }
}
