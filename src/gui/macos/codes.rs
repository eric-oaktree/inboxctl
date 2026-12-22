//! Handing a verification code to the system.
//!
//! There is no call that tells a browser a code has arrived. What macOS
//! offers to AutoFill it reads out of the notifications apps post, the
//! same way it reads the one Messages posts for an SMS. So a code the
//! reader's own action program found is posted as a notification, written
//! the way the reader expects to read it: the code, and who it is from.
//!
//! A code the program bound to a site carries the `@site #code` line as
//! well, which is what keeps it from being offered anywhere else.
//!
//! Posting needs a bundle identity. Run from `cargo run` there is none,
//! and the notification centre ends a process that asks without one, so
//! the identity is checked first and an unbundled run posts nothing.

use block2::RcBlock;
use objc2::runtime::Bool;
use objc2_foundation::{NSBundle, NSError, NSString};
use objc2_user_notifications::{
    UNAuthorizationOptions, UNMutableNotificationContent, UNNotificationRequest,
    UNUserNotificationCenter,
};

/// Posts one code, as a notification the system reads for AutoFill.
///
/// `title` names who the message is from, `body` is the text both the
/// system and the reader read, and `identifier` is what a second post of
/// the same code replaces rather than repeats. Nothing is reported back:
/// a code that cannot be posted is one the reader reads off the message
/// themselves, and the window is already showing that message.
pub fn deliver(title: &str, body: &str, identifier: &str) {
    if NSBundle::mainBundle().bundleIdentifier().is_none() {
        crate::debug_log!("{}", crate::labels::diagnostics::warning_code_needs_a_bundle());
        return;
    }

    let content = UNMutableNotificationContent::new();
    content.setTitle(&NSString::from_str(title));
    content.setBody(&NSString::from_str(body));
    let request = UNNotificationRequest::requestWithIdentifier_content_trigger(
        &NSString::from_str(identifier),
        &content,
        None,
    );

    // Asked every time, which is what the framework expects: after the
    // first answer the system answers from what it recorded, without
    // asking the reader again. The post waits for that answer, since a
    // notification added before permission is settled is dropped.
    let post = RcBlock::new(move |granted: Bool, _error: *mut NSError| {
        if !granted.as_bool() {
            crate::debug_log!("{}", crate::labels::diagnostics::warning_code_not_permitted());
            return;
        }
        let center = UNUserNotificationCenter::currentNotificationCenter();
        center.addNotificationRequest_withCompletionHandler(&request, None);
    });
    let center = UNUserNotificationCenter::currentNotificationCenter();
    center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &post);
}
