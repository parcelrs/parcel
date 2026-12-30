// A release build on Windows opens no console window beside the app.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod ai;
mod appicon;
mod awake;
mod cleanup;
mod cliupdate;
mod config;
mod credentials;
mod deploy;
mod dock;
mod git;
mod github;
mod goal;
mod limit_history;
mod moved;
mod notes;
mod resume;
mod agy;
mod agent_logs;
mod hidden;
mod hooks;
mod import;
mod local;
mod remote;
mod transfer;
mod agents;
mod companion;
mod accounts;
mod ws_import;
mod servers;
mod stack;
mod store;
mod suggest;
mod testrun;
mod transcript;
mod notify;
mod update;
mod usage;
mod webdav;
mod ui;

use gpui::*;
use std::path::PathBuf;

fn paths_from_args() -> Vec<PathBuf> {
    std::env::args_os().skip(1).map(PathBuf::from).filter(|p| p.exists()).collect()
}

#[cfg(target_os = "macos")]
fn disable_macos_touchbar_kvo() {
    use std::ffi::c_void;
    unsafe extern "C" {
        fn objc_getClass(name: *const i8) -> *mut c_void;
        fn sel_registerName(name: *const i8) -> *mut c_void;
        fn class_getInstanceMethod(cls: *mut c_void, sel: *mut c_void) -> *mut c_void;
        fn method_setImplementation(method: *mut c_void, imp: *const c_void) -> *const c_void;
    }
    extern "C" fn noop_init(this: *mut c_void, _cmd: *mut c_void, _obj: *mut c_void, _kp: *mut c_void, _obs: *mut c_void) -> *mut c_void {
        this
    }
    extern "C" fn noop_invalidate(_this: *mut c_void, _cmd: *mut c_void) {}
    unsafe {
        let cls = objc_getClass(c"_NSTouchBarFinderObservation".as_ptr());
        if !cls.is_null() {
            let init_m = class_getInstanceMethod(cls, sel_registerName(c"initForObject:keyPaths:observer:".as_ptr()));
            if !init_m.is_null() {
                method_setImplementation(init_m, noop_init as *const c_void);
            }
            let inv_m = class_getInstanceMethod(cls, sel_registerName(c"invalidate".as_ptr()));
            if !inv_m.is_null() {
                method_setImplementation(inv_m, noop_invalidate as *const c_void);
            }
        }
    }
}

fn main() {
    #[cfg(target_os = "macos")]
    disable_macos_touchbar_kvo();
    // rustls needs one process-wide crypto provider; the phone relay's WebSocket (tokio-tungstenite) connects
    // through rustls's defaults and would otherwise panic inside its task, unseen.
    let _ = rustls::crypto::ring::default_provider().install_default();

    // Don't pass the launching session's agent/IDE markers on to terminals started here.
    for (key, _) in std::env::vars() {
        if key.starts_with("CLAUDE_CODE") || key.starts_with("CLAUDECODE") || key == "PARCEL_TERMINAL_ID" || key == "PARCEL_MANAGED_TERMINAL" || key == "PARCEL_WRAPPER_HOP" || key == "PARCEL_IN_AGENT" {
            // SAFETY: runs first in main, before any other thread exists.
            unsafe { std::env::remove_var(&key) };
        }
    }
    let args: Vec<String> = std::env::args().collect();
    let note = update::on_launch(&args);
    let initial = paths_from_args();
    let app = gpui_platform::application().with_assets(gpui_kit_assets::AllAssets::new(""));
    // Folders handed over by the OS ("Open With") while running.
    let (open_tx, open_rx) = futures::channel::mpsc::unbounded::<Vec<PathBuf>>();
    app.on_open_urls(move |urls| {
        let paths: Vec<PathBuf> = urls.iter().filter_map(|u| u.strip_prefix("file://")).map(|p| PathBuf::from(percent_decode(p))).collect();
        let _ = open_tx.unbounded_send(paths);
    });
    let mut note = note;
    app.run(move |cx: &mut App| {
        gpui_component::init(cx);
        ui::bind_keys(cx);
        ui::set_menus(cx);
        let (main_window, workspace) = ui::open_window(cx, initial.clone(), note.take(), false).expect("open window");
        // New Window (⌘⌥N): another window on the same data, see `ui::open_window`.
        cx.on_action(|_: &ui::NewWindow, cx| { ui::open_window(cx, vec![], None, true); });
        cx.on_app_quit(move |cx| {
            // Drafts of every window, not just the main one.
            if let Err(e) = ui::Workspace::preserve_all_unsaved(cx) { eprintln!("Could not preserve unsaved drafts: {e:#}"); }
            ui::quit_app(cx);
            async {}
        }).detach();
        let _ = main_window.update(cx, |_, window, cx| workspace.update(cx, |ws, cx| ws.restore_unsaved(window, cx)));
        let servers_main = ui::servers::MainWindow { window: main_window.into(), workspace: workspace.downgrade() };
        ui::servers::register(servers_main.clone(), cx);
        if store::State::load().settings.menu_bar_servers { ui::servers::install(servers_main, cx); }
        let weak = workspace.downgrade();
        cx.on_action(move |_: &ui::Quit, cx| {
            let _ = main_window.update(cx, |_, window, cx| { let _ = weak.update(cx, |ws, cx| ws.request_quit(window, cx)); });
        });
        cx.spawn(async move |cx| {
            use futures::StreamExt;
            let mut rx = open_rx;
            while let Some(paths) = rx.next().await {
                let _ = workspace.update(cx, |ws, cx| ws.open_projects(paths, cx));
                let _ = cx.update(|cx| cx.activate(true));
            }
        })
        .detach();
        cx.activate(true);
    });
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(b) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) { out.push(b); i += 3; continue; }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).trim_end_matches('/').to_string()
}
