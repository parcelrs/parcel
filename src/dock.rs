//! The app icon's badge in the Dock: how many agents need you (waiting for approval or a reply). macOS only;
//! elsewhere nothing happens. Call on the main thread.

/// Shows `count` on the Dock icon, or no badge at zero.
#[cfg(target_os = "macos")]
pub fn set_badge(count: usize) {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn objc_getClass(name: *const i8) -> *mut c_void;
        fn sel_registerName(name: *const i8) -> *mut c_void;
        fn objc_msgSend();
    }
    unsafe {
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_text: unsafe extern "C" fn(*mut c_void, *mut c_void, *const i8) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_set: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) = std::mem::transmute(objc_msgSend as *const c_void);
        let app_cls = objc_getClass(c"NSApplication".as_ptr());
        if app_cls.is_null() { return; }
        let app = msg_ptr(app_cls, sel_registerName(c"sharedApplication".as_ptr()));
        if app.is_null() { return; }
        let tile = msg_ptr(app, sel_registerName(c"dockTile".as_ptr()));
        if tile.is_null() { return; }
        let label = if count == 0 { std::ptr::null_mut() } else {
            let text = std::ffi::CString::new(count.to_string()).unwrap_or_default();
            msg_text(objc_getClass(c"NSString".as_ptr()), sel_registerName(c"stringWithUTF8String:".as_ptr()), text.as_ptr())
        };
        msg_set(tile, sel_registerName(c"setBadgeLabel:".as_ptr()), label);
    }
}

#[cfg(not(target_os = "macos"))]
pub fn set_badge(_count: usize) {}
