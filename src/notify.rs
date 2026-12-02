//! System notifications (Notification Center on macOS, toasts on Windows, the desktop's notification service on
//! Linux). Each is shown from its own thread; when the user clicks it, `on_click` runs there.
use std::sync::atomic::{AtomicUsize, Ordering};

/// Notifications still waiting for a click. Past a few, new ones are shown without waiting, so dismissed-later
/// notifications can't pile up threads.
static WAITING: AtomicUsize = AtomicUsize::new(0);
const MAX_WAITING: usize = 4;

/// Running from the app bundle: macOS's UserNotifications needs one (the app's identity and its permission).
#[cfg(target_os = "macos")]
fn in_bundle() -> bool { std::env::current_exe().is_ok_and(|p| p.to_string_lossy().contains(".app/Contents/MacOS/")) }

/// Asks macOS once for permission to notify (the system shows its prompt the first time). Call at startup.
pub fn authorize() {
    #[cfg(target_os = "macos")]
    if in_bundle() { mac::authorize(); }
}

#[cfg(target_os = "macos")]
mod mac {
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, ClassType};
    use objc2_foundation::{NSError, NSString};
    use objc2_user_notifications::{UNAuthorizationOptions, UNMutableNotificationContent, UNNotification, UNNotificationPresentationOptions, UNNotificationRequest,
        UNNotificationResponse, UNNotificationSound, UNUserNotificationCenter, UNUserNotificationCenterDelegate};
    use std::collections::HashMap;
    use std::sync::Mutex;

    /// What to do when a notification is clicked, by its identifier.
    static CLICKS: Mutex<Option<HashMap<String, Box<dyn FnOnce() + Send>>>> = Mutex::new(None);

    define_class!(
        #[unsafe(super(NSObject))]
        #[name = "ParcelNotificationDelegate"]
        struct Delegate;

        unsafe impl NSObjectProtocol for Delegate {}

        unsafe impl UNUserNotificationCenterDelegate for Delegate {
            /// Shown even while Parcel is in front (another window, a full-screen app over it).
            #[unsafe(method(userNotificationCenter:willPresentNotification:withCompletionHandler:))]
            fn will_present(&self, _center: &UNUserNotificationCenter, _n: &UNNotification, handler: &block2::DynBlock<dyn Fn(UNNotificationPresentationOptions)>) {
                handler.call((UNNotificationPresentationOptions::Banner | UNNotificationPresentationOptions::List | UNNotificationPresentationOptions::Sound,));
            }

            /// A click: the tab the notification is about comes to the front.
            #[unsafe(method(userNotificationCenter:didReceiveNotificationResponse:withCompletionHandler:))]
            fn did_receive(&self, _center: &UNUserNotificationCenter, response: &UNNotificationResponse, handler: &block2::DynBlock<dyn Fn()>) {
                let id = response.notification().request().identifier().to_string();
                let f = CLICKS.lock().ok().and_then(|mut m| m.as_mut().and_then(|m| m.remove(&id)));
                if let Some(f) = f { f(); }
                handler.call(());
            }
        }
    );

    pub fn authorize() {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        // The center keeps its delegate weakly: this one lives as long as the app.
        let delegate: Retained<Delegate> = unsafe { msg_send![Delegate::class(), new] };
        center.setDelegate(Some(ProtocolObject::from_ref(&*delegate)));
        std::mem::forget(delegate);
        let done = block2::RcBlock::new(|_granted: objc2::runtime::Bool, _err: *mut NSError| {});
        center.requestAuthorizationWithOptions_completionHandler(UNAuthorizationOptions::Alert | UNAuthorizationOptions::Sound | UNAuthorizationOptions::Badge, &done);
    }

    pub fn show(title: &str, body: &str, sound: bool, on_click: Option<Box<dyn FnOnce() + Send>>) {
        let center = UNUserNotificationCenter::currentNotificationCenter();
        let content = UNMutableNotificationContent::new();
        content.setTitle(&NSString::from_str(title));
        content.setBody(&NSString::from_str(body));
        if sound { content.setSound(Some(&UNNotificationSound::defaultSound())); }
        let key = uuid::Uuid::new_v4().to_string();
        if let Some(f) = on_click {
            if let Ok(mut m) = CLICKS.lock() {
                let m = m.get_or_insert_with(HashMap::new);
                // Old ones whose notification was dismissed are dropped past a few dozen.
                if m.len() > 40 { m.clear(); }
                m.insert(key.clone(), f);
            }
        }
        let id = NSString::from_str(&key);
        let request = UNNotificationRequest::requestWithIdentifier_content_trigger(&id, &content, None);
        center.addNotificationRequest_withCompletionHandler(&request, None);
    }
}

pub fn show(title: &str, body: &str, sound: bool, on_click: Option<Box<dyn FnOnce() + Send>>) {
    let (title, body) = (title.to_string(), body.to_string());
    // From the app bundle, macOS's current notification API (the old one is accepted and then dropped).
    #[cfg(target_os = "macos")]
    if in_bundle() { mac::show(&title, &body, sound, on_click); return; }
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            static APP: std::sync::Once = std::sync::Once::new();
            // Shown as Parcel (its icon, its Notification settings) when running from the app bundle.
            APP.call_once(|| { let _ = notify_rust::set_application("com.insya.parcel"); });
        }
        let mut n = notify_rust::Notification::new();
        n.summary(&title).body(&body).appname("Parcel");
        // Clicking the notification itself is its "default" action on Linux.
        #[cfg(all(unix, not(target_os = "macos")))]
        if on_click.is_some() { n.action("default", "Open"); }
        if sound { n.sound_name(if cfg!(target_os = "macos") { "Glass" } else if cfg!(windows) { "Default" } else { "message-new-instant" }); }
        let Ok(handle) = n.show() else { return };
        let Some(on_click) = on_click else { return };
        if WAITING.fetch_add(1, Ordering::SeqCst) >= MAX_WAITING { WAITING.fetch_sub(1, Ordering::SeqCst); return; }
        handle.wait_for_action(|action| if action != "__closed" { on_click() });
        WAITING.fetch_sub(1, Ordering::SeqCst);
    });
}
