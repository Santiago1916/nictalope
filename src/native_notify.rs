//! Native desktop notifications on macOS (`UNUserNotificationCenter`).
//!
//! `osascript -e 'display notification'` posts the notification as Script Editor: it carries Script
//! Editor's icon and clicking it opens Script Editor. Posting from the app itself shows nictalope's icon
//! and lets a click come back here: each notification carries the pane that sent it in its thread
//! identifier (`pane-<id>`, which also makes macOS group them per conversation), and the app focuses
//! that pane when the user clicks it.
//!
//! `UNUserNotificationCenter` only works inside an app bundle (it raises an exception otherwise), so
//! outside `nictalope.app` (e.g. `cargo run`), or when the user denied the permission, the caller keeps
//! using `osascript`.

use crate::layout::PaneId;
use eframe::egui;

/// Thread identifier for a pane's notifications (macOS groups notifications by it).
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn thread_id(pane: Option<PaneId>) -> String {
    match pane {
        Some(id) => format!("pane-{id}"),
        None => "nictalope".into(),
    }
}

/// The pane a clicked notification came from, if it was sent by one.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn pane_of(thread: &str) -> Option<PaneId> {
    thread.strip_prefix("pane-")?.parse().ok()
}

#[cfg(target_os = "macos")]
mod imp {
    use super::{pane_of, thread_id};
    use crate::layout::PaneId;
    use block2::RcBlock;
    use eframe::egui;
    use objc2::rc::Retained;
    use objc2::runtime::{Bool, NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{AnyThread, define_class, msg_send};
    use objc2_foundation::ns_string as ns;
    use objc2_foundation::{NSArray, NSBundle, NSError, NSString, NSURL};
    use objc2_user_notifications::{
        UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationAttachment,
        UNNotificationDismissActionIdentifier, UNNotificationPresentationOptions, UNNotificationRequest, UNNotificationResponse,
        UNUserNotificationCenter, UNUserNotificationCenterDelegate,
    };
    use std::sync::atomic::{AtomicU8, Ordering};
    use std::sync::{Mutex, OnceLock};

    const UNKNOWN: u8 = 0;
    const GRANTED: u8 = 1;
    const DENIED: u8 = 2;

    /// Whether the user allowed notifications. Unknown until the first one is sent.
    static AUTH: AtomicU8 = AtomicU8::new(UNKNOWN);
    /// Set by [`init`]: running inside `nictalope.app` with the delegate installed.
    static READY: OnceLock<egui::Context> = OnceLock::new();
    /// Clicked notifications not yet handled by the app: the pane each came from, if any.
    static CLICKS: Mutex<Vec<Option<PaneId>>> = Mutex::new(Vec::new());

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "NictalopeNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// With the app in front macOS hides notifications unless told otherwise. The callers already
            /// decide when to notify (most only with the window unfocused), so they are always shown.
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(
                &self,
                _center: &UNUserNotificationCenter,
                _notification: &UNNotification,
                handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>,
            ) {
                handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List,));
            }

            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(
                &self,
                _center: &UNUserNotificationCenter,
                response: &UNNotificationResponse,
                handler: &block2::DynBlock<dyn Fn()>,
            ) {
                // SAFETY: an immutable `NSString` constant from the framework.
                let dismissed = response.actionIdentifier().isEqualToString(unsafe { UNNotificationDismissActionIdentifier });
                if !dismissed {
                    let thread = response.notification().request().content().threadIdentifier().to_string();
                    if let Ok(mut clicks) = CLICKS.lock() {
                        clicks.push(pane_of(&thread));
                    }
                    if let Some(ctx) = READY.get() {
                        ctx.request_repaint();
                    }
                }
                handler.call(());
            }
        }
    );

    /// Installs the delegate that receives clicks. Does nothing outside an app bundle.
    pub fn init(ctx: &egui::Context) {
        let bundle = NSBundle::mainBundle();
        let in_app = bundle.bundleIdentifier().is_some() && bundle.bundlePath().to_string().ends_with(".app");
        if !in_app || READY.get().is_some() {
            return;
        }
        // SAFETY: `Delegate` has no ivars, so NSObject's `init` fully initializes it.
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::alloc(), init] };
        UNUserNotificationCenter::currentNotificationCenter().setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        // The center holds its delegate weakly: it must live as long as the app.
        std::mem::forget(delegate);
        let _ = READY.set(ctx.clone());
    }

    /// Sends a native notification, falling back to `osascript` if the user has not allowed them or
    /// it fails. Returns `false` (and sends nothing) when native notifications are unavailable.
    pub fn send(title: &str, body: &str, pane: Option<PaneId>, badge: Option<Vec<u8>>) -> bool {
        if READY.get().is_none() {
            return false;
        }
        match AUTH.load(Ordering::Relaxed) {
            GRANTED => post(title, body, pane, badge.as_deref()),
            DENIED => return false,
            _ => {
                let (title, body) = (title.to_string(), body.to_string());
                let done = RcBlock::new(move |granted: Bool, err: *mut NSError| {
                    if granted.as_bool() {
                        AUTH.store(GRANTED, Ordering::Relaxed);
                        post(&title, &body, pane, badge.as_deref());
                        return;
                    }
                    // A refusal without an error is the user's answer. An error (e.g. the app is not
                    // registered with Launch Services yet) is not: ask again next time.
                    if err.is_null() {
                        AUTH.store(DENIED, Ordering::Relaxed);
                    }
                    crate::platform::notify_script(&title, &body);
                });
                // macOS asks the user only once; later calls answer right away with the saved choice.
                UNUserNotificationCenter::currentNotificationCenter()
                    .requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert, &done);
            }
        }
        true
    }

    fn post(title: &str, body: &str, pane: Option<PaneId>, badge: Option<&[u8]>) {
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        content.setThreadIdentifier(&NSString::from_str(&thread_id(pane)));
        let mut temp = None;
        if let Some((attachment, path)) = badge.and_then(attachment) {
            content.setAttachments(&NSArray::from_retained_slice(&[attachment]));
            temp = Some(path);
        }
        let id = NSString::from_str(&uuid::Uuid::new_v4().to_string());
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        let (title, body) = (title.to_string(), body.to_string());
        let done = RcBlock::new(move |err: *mut NSError| {
            // macOS copied the thumbnail into its own store when it took the request.
            if let Some(path) = &temp {
                let _ = std::fs::remove_file(path);
            }
            if !err.is_null() {
                // Permission revoked in System Settings, or some other failure: ask again next time.
                AUTH.store(UNKNOWN, Ordering::Relaxed);
                crate::platform::notify_script(&title, &body);
            }
        });
        UNUserNotificationCenter::currentNotificationCenter().addNotificationRequest_withCompletionHandler(&request, Some(&done));
    }

    /// The kind's thumbnail as an attachment, written to a temp file (a few KB) that the caller removes
    /// once macOS has taken the request (it keeps its own copy).
    fn attachment(png: &[u8]) -> Option<(Retained<UNNotificationAttachment>, std::path::PathBuf)> {
        let path = std::env::temp_dir().join(format!("nictalope-notice-{}.png", uuid::Uuid::new_v4()));
        std::fs::write(&path, png).ok()?;
        let url = NSURL::fileURLWithPath(&NSString::from_str(&path.to_string_lossy()));
        // SAFETY: no options dictionary, so there is no generic type to get wrong.
        let made = unsafe { UNNotificationAttachment::attachmentWithIdentifier_URL_options_error(ns!("badge"), &url, None) };
        match made {
            Ok(a) => Some((a, path)),
            Err(_) => {
                let _ = std::fs::remove_file(&path);
                None
            }
        }
    }

    pub fn take_clicks() -> Vec<Option<PaneId>> {
        CLICKS.lock().map(|mut c| std::mem::take(&mut *c)).unwrap_or_default()
    }
}

#[cfg(not(target_os = "macos"))]
mod imp {
    use crate::layout::PaneId;
    use eframe::egui;

    pub fn init(_ctx: &egui::Context) {}

    pub fn send(_title: &str, _body: &str, _pane: Option<PaneId>, _badge: Option<Vec<u8>>) -> bool {
        false
    }

    pub fn take_clicks() -> Vec<Option<PaneId>> {
        Vec::new()
    }
}

/// Installs the click handler for native notifications (macOS inside `nictalope.app`; elsewhere a no-op).
pub fn init(ctx: &egui::Context) {
    imp::init(ctx);
}

/// Sends a native notification for `pane`, with `badge` (a PNG) as its thumbnail. `false` means
/// unavailable: the caller uses another way. Title and body must already be sanitized.
pub fn send(title: &str, body: &str, pane: Option<PaneId>, badge: Option<Vec<u8>>) -> bool {
    imp::send(title, body, pane, badge)
}

/// Notifications the user clicked since the last call: the pane each came from, if any.
pub fn take_clicks() -> Vec<Option<PaneId>> {
    imp::take_clicks()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thread_id_round_trips_the_pane() {
        assert_eq!(pane_of(&thread_id(Some(42))), Some(42));
        assert_eq!(pane_of(&thread_id(None)), None);
        assert_eq!(pane_of("pane-"), None);
        assert_eq!(pane_of("pane-x"), None);
        assert_eq!(pane_of("otro-3"), None);
    }
}
