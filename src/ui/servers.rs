//! Menu bar item listing what runs for development on this computer, in tabs: servers (one row per listening port, a click
//! opens its process tree and per-process resource use inline), watchers and checks (no port: where they came from, and a
//! Stop), and the programs using the most memory and CPU. Installed and removed at runtime from Settings › General › Menu bar.
use super::{Workspace, metrics, theme::Palette};
use super::view::Tipped as _;
use crate::servers::{self, Job, Kind, Proc, Server, Snapshot};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;
use std::collections::{HashMap, HashSet, VecDeque};
use std::time::{Duration, Instant};

const CARD_WIDTH: f32 = 420.;
// Leave room for the shared card shadow, including below the rounded corners.
const SHADOW_X: f32 = 10.;
const SHADOW_TOP: f32 = 4.;
const SHADOW_BOTTOM: f32 = 10.;
const WIDTH: f32 = CARD_WIDTH + 2. * SHADOW_X;
const MAX_HEIGHT: f32 = 680.;
const HEIGHT: f32 = 220.;
/// Two-second samples: 10 minutes of history.
const HISTORY: usize = 300;
const POPUP_TITLE: &str = "Parcel local servers";
const MENU_OPEN: &str = "parcel-servers-open";
const MENU_HIDE: &str = "parcel-servers-hide";

/// The tray icon, its popover and the task keeping the count current. Present only while the item is shown.
struct Tray { icon: tray_icon::TrayIcon, popup: Option<AnyWindowHandle>, closed_at: Option<Instant>, count: (usize, usize, usize), _poll: Task<()> }
impl Global for Tray {}

/// Where to send "open terminal" and "restart": the main window's workspace.
#[derive(Clone)]
pub struct MainWindow { pub window: AnyWindowHandle, pub workspace: WeakEntity<Workspace> }
impl Global for MainWindow {}

/// Parcel's logo p, flattened to a monochrome template at 2x. macOS supplies
/// the menu bar's light/dark tint; the original silhouette and counter are kept.
fn glyph() -> tray_icon::Icon {
    use resvg::{tiny_skia, usvg};
    let tree = usvg::Tree::from_data(include_bytes!("../../assets/tray-parcel.svg"), &usvg::Options::default()).expect("valid Parcel tray SVG");
    let mut pixels = tiny_skia::Pixmap::new(36, 44).expect("tray icon canvas");
    let scale = 32. / tree.size().height();
    let x = (36. - tree.size().width() * scale) / 2.;
    let y = (44. - tree.size().height() * scale) / 2.;
    resvg::render(&tree, tiny_skia::Transform::from_row(scale, 0., 0., scale, x, y), &mut pixels.as_mut());
    tray_icon::Icon::from_rgba(pixels.take(), 36, 44).expect("valid tray icon")
}

/// Fit the native frame without moving its top edge. Apart from initial setup,
/// call this from the foreground executor with no GPUI App/Window borrowed:
/// AppKit delivers resize callbacks synchronously and GPUI must receive them.
#[cfg(target_os = "macos")]
fn fit_macos_popup(target_h: f32) {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Copy, Clone, Debug)]
    struct NSPoint { x: f64, y: f64 }
    #[repr(C)]
    #[derive(Copy, Clone, Debug)]
    struct NSSize { width: f64, height: f64 }
    #[repr(C)]
    #[derive(Copy, Clone, Debug)]
    struct NSRect { origin: NSPoint, size: NSSize }
    unsafe extern "C" {
        fn objc_getClass(name: *const i8) -> *mut c_void;
        fn sel_registerName(name: *const i8) -> *mut c_void;
        fn objc_msgSend();
    }
    unsafe {
        let msg_ptr: unsafe extern "C" fn(*mut c_void, *mut c_void) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_usize: unsafe extern "C" fn(*mut c_void, *mut c_void) -> usize = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_isize: unsafe extern "C" fn(*mut c_void, *mut c_void) -> isize = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_at: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_bool: unsafe extern "C" fn(*mut c_void, *mut c_void, bool) = std::mem::transmute(objc_msgSend as *const c_void);
        #[cfg(target_arch = "aarch64")]
        let msg_frame: unsafe extern "C" fn(*mut c_void, *mut c_void) -> NSRect = std::mem::transmute(objc_msgSend as *const c_void);
        #[cfg(target_arch = "x86_64")]
        let msg_frame = |obj: *mut c_void, sel: *mut c_void| -> NSRect {
            unsafe extern "C" { fn objc_msgSend_stret(); }
            let send: unsafe extern "C" fn(*mut NSRect, *mut c_void, *mut c_void) = std::mem::transmute(objc_msgSend_stret as *const c_void);
            let mut result = std::mem::MaybeUninit::uninit();
            send(result.as_mut_ptr(), obj, sel);
            result.assume_init()
        };
        let msg_set_frame: unsafe extern "C" fn(*mut c_void, *mut c_void, NSRect, bool) = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_set_mask: unsafe extern "C" fn(*mut c_void, *mut c_void, usize) = std::mem::transmute(objc_msgSend as *const c_void);

        let msg_text: unsafe extern "C" fn(*mut c_void, *mut c_void, *const i8) -> *mut c_void = std::mem::transmute(objc_msgSend as *const c_void);
        let msg_equal: unsafe extern "C" fn(*mut c_void, *mut c_void, *mut c_void) -> i8 = std::mem::transmute(objc_msgSend as *const c_void);
        let title_c = std::ffi::CString::new(POPUP_TITLE).expect("popup title");
        let title = msg_text(objc_getClass(c"NSString".as_ptr()), sel_registerName(c"stringWithUTF8String:".as_ptr()), title_c.as_ptr());
        let ns_app_cls = objc_getClass(c"NSApplication".as_ptr());
        if ns_app_cls.is_null() { return; }
        let app = msg_ptr(ns_app_cls, sel_registerName(c"sharedApplication".as_ptr()));
        if app.is_null() { return; }
        let windows = msg_ptr(app, sel_registerName(c"windows".as_ptr()));
        if windows.is_null() { return; }
        let count = msg_usize(windows, sel_registerName(c"count".as_ptr()));
        let sel_obj_at = sel_registerName(c"objectAtIndex:".as_ptr());
        let sel_level = sel_registerName(c"level".as_ptr());
        let sel_std_btn = sel_registerName(c"standardWindowButton:".as_ptr());
        let sel_set_hidden = sel_registerName(c"setHidden:".as_ptr());
        let sel_frame = sel_registerName(c"frame".as_ptr());
        let sel_set_frame = sel_registerName(c"setFrame:display:".as_ptr());

        for i in 0..count {
            let win = msg_at(windows, sel_obj_at, i);
            if win.is_null() { continue; }
            // NSPopUpMenuWindowLevel == 101
            if msg_isize(win, sel_level) == 101 && msg_equal(msg_ptr(win, sel_registerName(c"title".as_ptr())), sel_registerName(c"isEqualToString:".as_ptr()), title) != 0 {
                // GPUI creates a titled NSPanel even for a transparent popup. On macOS 26
                // its native glass frame remains behind our card. Use a borderless,
                // nonactivating panel; the GPUI card supplies the entire visible surface.
                const BORDERLESS_NONACTIVATING: usize = 1 << 7;
                if msg_usize(win, sel_registerName(c"styleMask".as_ptr())) != BORDERLESS_NONACTIVATING {
                    msg_set_mask(win, sel_registerName(c"setStyleMask:".as_ptr()), BORDERLESS_NONACTIVATING);
                }
                // The OS shadow is far heavier than Parcel's floating surfaces.
                msg_bool(win, sel_registerName(c"setHasShadow:".as_ptr()), false);
                for btn_idx in 0..=2usize {
                    let btn = msg_at(win, sel_std_btn, btn_idx);
                    if !btn.is_null() {
                        msg_bool(btn, sel_set_hidden, true);
                    }
                }
                let h = (target_h as f64).clamp(80.0, MAX_HEIGHT as f64);
                let frame = msg_frame(win, sel_frame);
                if (frame.size.height - h).abs() > 1.0 || (frame.size.width - WIDTH as f64).abs() > 1.0 {
                    let top = frame.origin.y + frame.size.height;
                    let new_frame = NSRect {
                        origin: NSPoint { x: frame.origin.x, y: top - h },
                        size: NSSize { width: WIDTH as f64, height: h },
                    };
                    msg_set_frame(win, sel_set_frame, new_frame, true);
                }
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
fn fit_macos_popup(_target_h: f32) {}

/// Remembers the main window, so the item can be shown later from Settings. Call once at launch.
pub fn register(main: MainWindow, cx: &mut App) { cx.set_global(main); }

/// Shows or removes the menu bar item right away (Settings › Menu bar, or "Hide from menu bar").
pub fn set_enabled(on: bool, cx: &mut App) {
    if !on { uninstall(cx); return; }
    if let Some(main) = cx.try_global::<MainWindow>().cloned() { install(main, cx); }
}

enum TrayMsg { Click(tray_icon::Rect), Open, Hide }

/// Creates the menu bar item and starts watching for servers, on the main thread. Does nothing if it is already shown.
pub fn install(main: MainWindow, cx: &mut App) {
    cx.set_global(main);
    if cx.has_global::<Tray>() { return; }
    use tray_icon::menu::{Menu, MenuItem, PredefinedMenuItem};
    let menu = Menu::new();
    let _ = menu.append_items(&[
        &MenuItem::with_id(MENU_OPEN, "Open Parcel", true, None),
        &PredefinedMenuItem::separator(),
        &MenuItem::with_id(MENU_HIDE, "Hide from menu bar", true, None),
    ]);
    // macOS recolours a template icon to match the menu bar, light or dark; other systems draw it as it is.
    let builder = tray_icon::TrayIconBuilder::new();
    #[cfg(target_os = "macos")]
    let builder = builder.with_icon_templated(glyph());
    #[cfg(not(target_os = "macos"))]
    let builder = builder.with_icon(glyph());
    let icon = match builder
        .with_tooltip("Parcel · Local servers")
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
    {
        Ok(icon) => icon,
        Err(e) => { eprintln!("Menu bar item unavailable: {e}"); return; }
    };
    let (tx, mut rx) = futures::channel::mpsc::unbounded::<TrayMsg>();
    let click_tx = tx.clone();
    tray_icon::TrayIconEvent::set_event_handler(Some(move |e: tray_icon::TrayIconEvent| {
        if let tray_icon::TrayIconEvent::Click { rect, button: tray_icon::MouseButton::Left, button_state: tray_icon::MouseButtonState::Up, .. } = e { let _ = click_tx.unbounded_send(TrayMsg::Click(rect)); }
    }));
    tray_icon::menu::MenuEvent::set_event_handler(Some(move |e: tray_icon::menu::MenuEvent| {
        let msg = if e.id == MENU_OPEN { TrayMsg::Open } else if e.id == MENU_HIDE { TrayMsg::Hide } else { return };
        let _ = tx.unbounded_send(msg);
    }));
    // Ends by itself once `uninstall` drops the handlers (and with them the senders).
    cx.spawn(async move |cx| {
        use futures::StreamExt;
        while let Some(msg) = rx.next().await {
            let _ = cx.update(|cx| match msg {
                TrayMsg::Click(rect) => toggle(rect, cx),
                TrayMsg::Open => open_parcel(cx),
                TrayMsg::Hide => hide_from_menu_bar(cx),
            });
        }
    }).detach();
    // Keep the count next to the icon current, even while the popover is closed.
    let poll = cx.spawn(async move |cx| loop {
        let snap = cx.background_spawn(async { servers::scan() }).await;
        let _ = cx.update(|cx| set_count(&snap, cx));
        cx.background_executor().timer(Duration::from_secs(5)).await;
    });
    cx.set_global(Tray { icon, popup: None, closed_at: None, count: (0, 0, 0), _poll: poll });
    if std::env::args().any(|arg| arg == "--servers") {
        cx.spawn(async move |cx| {
            cx.background_executor().timer(Duration::from_millis(150)).await;
            let _ = cx.update(|cx| {
                if let Some(rect) = cx.try_global::<Tray>().and_then(|tray| tray.icon.rect()) { toggle(rect, cx); }
            });
        }).detach();
    }
}

/// Removes the menu bar item: drops the icon, closes the popover and stops polling.
pub fn uninstall(cx: &mut App) {
    if !cx.has_global::<Tray>() { return; }
    tray_icon::TrayIconEvent::set_event_handler(None::<fn(tray_icon::TrayIconEvent)>);
    tray_icon::menu::MenuEvent::set_event_handler(None::<fn(tray_icon::menu::MenuEvent)>);
    let tray = cx.remove_global::<Tray>();
    if let Some(handle) = tray.popup {
        // Deferred: this may run while the popover itself is being updated.
        cx.defer(move |cx| { let _ = handle.update(cx, |_, window, _| window.remove_window()); });
    }
    drop(tray);
}

/// Turns the setting off (saved) and removes the item.
fn hide_from_menu_bar(cx: &mut App) {
    match cx.try_global::<MainWindow>().and_then(|m| m.workspace.upgrade()) {
        Some(ws) => ws.update(cx, |ws, cx| ws.set_menu_bar_servers(false, cx)),
        None => uninstall(cx),
    }
}

fn open_parcel(cx: &mut App) {
    let Some(main) = cx.try_global::<MainWindow>().cloned() else { return };
    cx.activate(true);
    let _ = main.window.update(cx, |_, w, _| w.activate_window());
}

/// The number beside the icon is everything running (servers, watchers, checks); the tooltip says which.
fn set_count(snap: &Snapshot, cx: &mut App) {
    let Some(tray) = cx.try_global::<Tray>() else { return };
    let now = snap.counts();
    if tray.count == now { return; }
    let tray = cx.global_mut::<Tray>();
    tray.count = now;
    let total = now.0 + now.1 + now.2;
    tray.icon.set_title(if total == 0 { None } else { Some(total.to_string()) });
    let _ = tray.icon.set_tooltip(Some(tooltip(now)));
}

fn tooltip((servers, watchers, checks): (usize, usize, usize)) -> String {
    let part = |n: usize, one: &str, many: &str| (n > 0).then(|| format!("{n} {}", if n == 1 { one } else { many }));
    let parts: Vec<String> = [part(servers, "server", "servers"), part(watchers, "watcher", "watchers"), part(checks, "check", "checks")].into_iter().flatten().collect();
    if parts.is_empty() { "Parcel · Nothing running".to_string() } else { format!("Parcel · {} running", parts.join(", ")) }
}

fn toggle(rect: tray_icon::Rect, cx: &mut App) {
    let Some(tray) = cx.try_global::<Tray>() else { return };
    if let Some(handle) = tray.popup { let _ = handle.update(cx, |_, window, _| window.remove_window()); cx.global_mut::<Tray>().popup = None; return; }
    // The click that made the open popover lose focus also closed it; don't reopen right away.
    if tray.closed_at.is_some_and(|t| t.elapsed() < Duration::from_millis(300)) { return; }
    let main = cx.try_global::<MainWindow>().map(|m| m.window);
    let scale = main.and_then(|w| w.update(cx, |_, w, _| w.scale_factor()).ok()).unwrap_or(2.);
    let (x, y) = (rect.position.x as f32 / scale, rect.position.y as f32 / scale);
    let (w, h) = (rect.size.width as f32 / scale, rect.size.height as f32 / scale);
    let anchor = point(px(x + w / 2.), px(y + h));
    let screen = cx.displays().into_iter().find(|d| d.bounds().contains(&anchor)).or_else(|| cx.primary_display());
    let left = screen.as_ref().map(|d| f32::from(d.bounds().left()) + 8.).unwrap_or(8.);
    let right = screen.as_ref().map(|d| f32::from(d.bounds().right()) - WIDTH - 8.).unwrap_or(f32::MAX).max(left);
    let origin = point(px((x + w / 2. - WIDTH / 2.).clamp(left, right)), px(y + h));
    if let Ok(handle) = open_popup_window(origin, cx) {
        cx.global_mut::<Tray>().popup = Some(handle.into());
        cx.activate(true);
    }
}

/// Production and UI checks use the same small initial window and resize path.
fn open_popup_window(origin: Point<Pixels>, cx: &mut App) -> anyhow::Result<WindowHandle<ServersView>> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(Bounds { origin, size: size(px(WIDTH), px(HEIGHT)) })),
        titlebar: Some(TitlebarOptions {
            title: Some(POPUP_TITLE.into()),
            appears_transparent: true,
            traffic_light_position: Some(point(px(-100.), px(-100.))),
        }),
        focus: true,
        show: true,
        kind: WindowKind::PopUp,
        is_movable: false,
        is_resizable: false,
        is_minimizable: false,
        window_background: WindowBackgroundAppearance::Transparent,
        ..Default::default()
    };
    cx.open_window(options, |window, cx| {
        // Set up the borderless panel before installing activation observers.
        #[cfg(target_os = "macos")]
        { fit_macos_popup(HEIGHT); window.bounds_changed(cx); }
        cx.new(|cx| ServersView::new(window, cx))
    })
}

fn close_popup(window: &mut Window, cx: &mut App) {
    window.remove_window();
    if cx.has_global::<Tray>() { let tray = cx.global_mut::<Tray>(); tray.popup = None; tray.closed_at = Some(Instant::now()); }
}


/// What Parcel knows about a server: the terminal tab it runs in and the command that started it.
struct Session { tab: u64, title: String, command: Option<(std::path::PathBuf, String)> }

/// The popover's tabs, in the order of the control.
#[derive(Clone, Copy, PartialEq)]
enum Tab { Servers, Watchers, Checks, Heavy }

impl Tab {
    fn of(i: usize) -> Tab { match i { 1 => Tab::Watchers, 2 => Tab::Checks, 3 => Tab::Heavy, _ => Tab::Servers } }
}

pub struct ServersView {
    snap: Snapshot,
    history: HashMap<u16, VecDeque<(f32, f32)>>,
    focus: FocusHandle,
    resize_pending: std::rc::Rc<std::cell::Cell<bool>>,
    /// Open servers and folded process branches survive polling and are independent.
    expanded: HashSet<u16>,
    collapsed: HashSet<(u16, u32)>,
    cleaning: bool,
    selected: HashSet<u16>,
    loaded: bool,
    /// Servers asked to stop (by port), shown as stopping until they are gone.
    stopping: HashSet<u16>,
    tab: Tab,
    /// Watchers and checks opened to show where they came from, and those asked to stop (by pid).
    open_jobs: HashSet<u32>,
    stopping_jobs: HashSet<u32>,
    _poll: Task<()>,
}

impl ServersView {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe_window_activation(window, |_, window, cx| if !window.is_window_active() { close_popup(window, cx); }).detach();
        let poll = cx.spawn(async move |this, cx| loop {
            let snap = cx.background_spawn(async { servers::scan() }).await;
            if this.update(cx, |v, cx| v.apply(snap, cx)).is_err() { break; }
            cx.background_executor().timer(Duration::from_secs(2)).await;
        });
        let focus = cx.focus_handle();
        focus.focus(window, cx);
        Self { snap: Snapshot::default(), history: HashMap::new(), focus, resize_pending: Default::default(), expanded: HashSet::new(),
            collapsed: HashSet::new(), cleaning: false, selected: HashSet::new(), loaded: false, stopping: HashSet::new(), tab: Tab::Servers, open_jobs: HashSet::new(), stopping_jobs: HashSet::new(), _poll: poll }
    }

    /// Stop: the card dims at once and goes when the server has; the list is read again soon after.
    fn stop_server(&mut self, port: u16, pid: u32, cx: &mut Context<Self>) {
        self.stopping.insert(port);
        servers::stop(pid);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = this.update(cx, |v, cx| v.refresh_now(cx));
            cx.background_executor().timer(Duration::from_millis(1800)).await;
            let _ = this.update(cx, |v, cx| v.refresh_now(cx));
        }).detach();
    }

    /// Stop a watcher or a check: the card dims at once and goes when the command has.
    fn stop_job(&mut self, pid: u32, cx: &mut Context<Self>) {
        self.stopping_jobs.insert(pid);
        servers::stop(pid);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(700)).await;
            let _ = this.update(cx, |v, cx| v.refresh_now(cx));
            cx.background_executor().timer(Duration::from_millis(1800)).await;
            let _ = this.update(cx, |v, cx| v.refresh_now(cx));
        }).detach();
    }

    /// Reads the servers again now (the poll keeps its own two-second pace).
    fn refresh_now(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let snap = cx.background_spawn(async { servers::scan() }).await;
            let _ = this.update(cx, |v, cx| v.apply(snap, cx));
        }).detach();
    }

    fn apply(&mut self, snap: Snapshot, cx: &mut Context<Self>) {
        for s in &snap.servers {
            let h = self.history.entry(s.port).or_default();
            h.push_back((s.rss as f32 / 1_048_576., s.cpu));
            while h.len() > HISTORY { h.pop_front(); }
        }
        self.history.retain(|port, _| snap.servers.iter().any(|s| s.port == *port));
        self.expanded.retain(|port| snap.servers.iter().any(|s| s.port == *port));
        self.collapsed.retain(|(port, pid)| snap.servers.iter().any(|s| s.port == *port && s.procs.iter().any(|p| p.pid == *pid)));
        self.open_jobs.retain(|pid| snap.jobs.iter().any(|j| j.pid == *pid));
        self.stopping_jobs.retain(|pid| snap.jobs.iter().any(|j| j.pid == *pid));
        set_count(&snap, cx);
        self.selected.retain(|port| snap.servers.iter().any(|s| s.port == *port));
        self.stopping.retain(|port| snap.servers.iter().any(|s| s.port == *port));
        self.snap = snap;
        self.loaded = true;
        cx.notify();
    }

    fn session(&self, s: &Server, cx: &App) -> Option<Session> { self.session_of(&s.ancestors, cx) }

    /// The terminal tab that started a command, from its parent chain.
    fn session_of(&self, ancestors: &[u32], cx: &App) -> Option<Session> {
        let main = cx.try_global::<MainWindow>()?;
        let ws = main.workspace.upgrade()?;
        let ws = ws.read(cx);
        ws.terminal_for(ancestors, cx).map(|(tab, title, command)| Session { tab, title, command })
    }

    fn open_terminal(tab: u64, window: &mut Window, cx: &mut App) {
        let Some(main) = cx.try_global::<MainWindow>().cloned() else { return };
        close_popup(window, cx);
        let _ = main.window.update(cx, |_, w, cx| { w.activate_window(); let _ = main.workspace.update(cx, |ws, cx| ws.activate_tab(tab, cx)); });
    }

    fn restart(s: &Server, command: Option<(std::path::PathBuf, String)>, cx: &mut Context<Self>) {
        let fallback = s.cwd.clone().map(|cwd| (cwd, s.command.clone())).filter(|(_, cmd)| !cmd.is_empty());
        let Some(cmd) = command.or(fallback) else {
            servers::stop(s.pid);
            return;
        };
        servers::stop(s.pid);
        let Some(main) = cx.try_global::<MainWindow>().cloned() else { return };
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(900)).await;
            let _ = cx.update(|cx| main.window.update(cx, |_, w, cx| {
                let _ = main.workspace.update(cx, |ws, cx| ws.run_command(cmd.0.clone(), crate::deploy::Command { label: "Restart".into(), command: cmd.1.clone(), production: false, primary: false }, String::new(), w, cx));
            }));
        }).detach();
    }
}


fn mb(bytes: u64) -> String {
    let m = bytes as f64 / 1_048_576.;
    if m >= 1024. { format!("{:.2} GB", m / 1024.) }
    else if m > 0. && m < 1. { "<1 MB".into() }
    else { format!("{m:.0} MB") }
}

/// How long a check ran: seconds when short.
fn took(secs: u64) -> String { if secs < 60 { format!("{secs}s") } else { servers::human_uptime(secs) } }

fn ago(secs: u64) -> String { if secs < 60 { "just now".to_string() } else { format!("{} ago", servers::human_uptime(secs)) } }

fn fmt_cpu(cpu: f32) -> String {
    if !cpu.is_finite() || cpu <= 0. { "0%".into() }
    else if cpu < 0.1 { "<0.1%".into() }
    else { format!("{cpu:.1}%") }
}

/// A restrained macOS menu-like shadow, painted inside the transparent window.
fn tray_shadow(p: &Palette) -> Vec<BoxShadow> {
    vec![
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.26 } else { 0.10 }), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false },
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.18 } else { 0.08 }), offset: point(px(0.), px(3.)), blur_radius: px(10.), spread_radius: px(-4.), inset: false },
    ]
}

fn history_line(values: Vec<f32>, color: Hsla) -> impl IntoElement {
    canvas(|_, _, _| {}, move |b, _, window, _| {
        let peak = values.iter().copied().fold(1., f32::max) * 1.15;
        let mut line = PathBuilder::stroke(px(1.25));
        for (i, value) in values.iter().enumerate() {
            let pt = point(b.left() + b.size.width * (i as f32 / (values.len().max(2) - 1) as f32),
                b.bottom() - b.size.height * (value / peak).clamp(0.05, 0.95));
            if i == 0 { line.move_to(pt); } else { line.line_to(pt); }
        }
        if values.len() < 2 {
            line.move_to(point(b.left(), b.bottom() - px(2.)));
            line.line_to(point(b.right(), b.bottom() - px(2.)));
        }
        if let Ok(path) = line.build() { window.paint_path(path, color); }
    }).w_full().h(px(20.))
}

impl Render for ServersView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let resize_pending = self.resize_pending.clone();
        let max_h = window.display(cx).map(|d| f32::from(d.bounds().size.height) - 64.).unwrap_or(MAX_HEIGHT).clamp(160., MAX_HEIGHT) - SHADOW_TOP - SHADOW_BOTTOM;
        v_flex()
            .on_children_prepainted(move |bounds, window, cx| {
                let Some(card) = bounds.first() else { return };
                let height = f32::from(card.size.height) + SHADOW_TOP + SHADOW_BOTTOM;
                let viewport = window.viewport_size();
                if (f32::from(viewport.height) - height).abs() <= 1. && (f32::from(viewport.width) - WIDTH).abs() <= 1. { return; }
                if resize_pending.replace(true) { return; }
                let pending = resize_pending.clone();
                let handle = window.window_handle();
                let mut app = cx.to_async();
                // Native setFrame: invokes GPUI's resize callback synchronously.
                // Run it after drawing, outside App/Window's mutable borrow.
                cx.foreground_executor().spawn(async move {
                    if handle.update(&mut app, |_, _, _| {}).is_ok() {
                        #[cfg(target_os = "macos")]
                        {
                            fit_macos_popup(height);
                            let _ = handle.update(&mut app, |_, w, cx| w.bounds_changed(cx));
                        }
                        #[cfg(not(target_os = "macos"))]
                        let _ = handle.update(&mut app, |_, w, _| w.resize(size(px(WIDTH), px(height))));
                    }
                    pending.set(false);
                }).detach();
            })
            .id("servers-popup").track_focus(&self.focus)
            .on_key_down(cx.listener(|v, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if v.cleaning { v.cleaning = false; v.selected.clear(); cx.notify(); }
                    else if !v.expanded.is_empty() { v.expanded.clear(); cx.notify(); }
                    else { close_popup(window, cx); }
                }
            }))
            .w(px(WIDTH)).px(px(SHADOW_X)).pt(px(SHADOW_TOP)).pb(px(SHADOW_BOTTOM))
            .child(v_flex().id("servers-card").w_full().flex_shrink_0().max_h(px(max_h))
                .rounded(px(metrics::POPUP_RADIUS)).shadow(tray_shadow(&p)).overflow_hidden()
                .border_1().border_color(p.card_border.opacity(0.4))
                .bg(p.window_solid).text_color(p.text)
                .font_family(cx.theme().font_family.clone()).text_size(px(metrics::body()))
                .child(self.render_header(&p, cx))
                .child(self.render_summary(&p, cx))
                .child(self.render_tabs(&p, window, cx))
                .child(self.render_list((max_h - 215.).max(100.), &p, cx))
                .child(self.render_footer(&p, cx)))
    }
}

impl ServersView {
    fn mono(cx: &App) -> SharedString { super::terminal::resolve_font("SF Mono", cx).family }

    fn toggle_server(&mut self, port: u16, cx: &mut Context<Self>) {
        if self.cleaning {
            if !self.selected.remove(&port) { self.selected.insert(port); }
        } else if !self.expanded.remove(&port) { self.expanded.insert(port); }
        cx.notify();
    }

    fn render_header(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex().h(px(42.)).px(px(12.)).gap_2().items_center().flex_shrink_0()
            .child(Icon::new(IconName::Server).size(px(14.)).text_color(p.icon))
            .child(div().font_weight(FontWeight::MEDIUM).child("Dev processes"))
            .child(div().px_1p5().py(px(1.)).rounded(px(4.)).bg(p.hover_strong)
                .text_size(px(metrics::caption())).text_color(p.muted).child(self.snap.running().to_string()))
            .child(div().flex_1())
            .child(super::view::bar_button_tip("servers-refresh", IconName::RefreshCw, "Refresh now", p, cx.listener(|v, _, _, cx| v.refresh_now(cx))))
            .child(super::view::bar_button_tip("servers-settings", IconName::Settings, "Settings", p, |_, window, cx| {
                close_popup(window, cx);
                open_parcel(cx);
                if let Some(main) = cx.try_global::<MainWindow>().cloned() {
                    let _ = main.window.update(cx, |_, w, cx| { let _ = main.workspace.update(cx, |ws, cx| {
                        if ws.settings_page.is_none() { ws.toggle_settings(w, cx); }
                    }); });
                }
            }))
    }

    fn render_summary(&self, p: &Palette, cx: &App) -> impl IntoElement {
        let mono = Self::mono(cx);
        let stat = |label: &'static str, value: String, icon| {
            v_flex().flex_1().min_w_0().px_2p5().py_2().gap_1().rounded(px(7.)).bg(p.card)
                .child(h_flex().gap_1p5().items_center().text_size(px(metrics::caption())).text_color(p.muted)
                    .child(Icon::new(icon).size(px(12.))).child(label))
                .child(div().font_family(mono.clone()).text_size(px(metrics::title())).font_weight(FontWeight::MEDIUM).child(value))
        };
        v_flex().px(px(10.)).pb_2().gap_1p5().flex_shrink_0()
            .child(h_flex().gap_2()
                .child(stat("Dev memory", mb(self.snap.dev_mem()), IconName::MemoryStick))
                .child(div().id("servers-cpu-summary").flex_1().tip("CPU of everything listed here (servers, watchers, checks) and what they started. 100% is one logical core.")
                    .child(stat("Dev CPU", fmt_cpu(self.snap.dev_cpu()), IconName::Activity))))
            .when(self.snap.total_mem > 0, |d| d.child(h_flex().px_1().items_center().justify_between().text_size(px(metrics::caption())).text_color(p.faint)
                .child("Computer")
                .child(div().font_family(mono).child(format!("{:.0}% CPU · {} / {}", self.snap.total_cpu, mb(self.snap.used_mem), mb(self.snap.total_mem))))))
    }

    fn render_tabs(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (s, w, c) = self.snap.counts();
        let named = |name: &str, n: usize| if n == 0 { name.to_string() } else { format!("{name} {n}") };
        let labels = [named("Servers", s), named("Watchers", w), named("Checks", c), "Heavy".to_string()];
        let refs: Vec<&str> = labels.iter().map(|l| l.as_str()).collect();
        let this = cx.entity().downgrade();
        div().px(px(10.)).pb_2().flex_shrink_0()
            .child(metrics::segmented_wide("servers-tabs", &refs, self.tab as usize, metrics::small(), p, window, cx, move |i, _, cx| {
                let _ = this.update(cx, |v, cx| { v.tab = Tab::of(i); v.cleaning = false; v.selected.clear(); cx.notify(); });
            }))
    }

    fn render_list(&self, max_h: f32, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let body = match self.tab {
            Tab::Servers => self.servers_list(p, cx),
            Tab::Watchers => self.jobs_list(Kind::Watcher, p, cx),
            Tab::Checks => self.jobs_list(Kind::Check, p, cx),
            Tab::Heavy => self.heavy_list(p, cx),
        };
        div().id(("servers-scroll", self.tab as usize)).w_full().max_h(px(max_h)).overflow_y_scroll().child(body)
    }

    /// Nothing to show on a tab: a spinner while the first look is under way, then what would appear here.
    fn empty_state(&self, title: &str, hint: &str, p: &Palette) -> Div {
        v_flex().py(px(24.)).items_center().gap_2()
            .child(if self.loaded { Icon::new(IconName::Radio).size(px(22.)).text_color(p.faint).into_any_element() } else { super::icons::spinner(20., p.muted).into_any_element() })
            .child(div().text_color(p.muted).child(if self.loaded { title.to_string() } else { "Looking…".to_string() }))
            .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(hint.to_string()))
    }

    /// "Idle · 3d 4h": up for half a day and using no CPU, likely forgotten.
    fn idle_pill(uptime: u64, p: &Palette) -> Div {
        div().flex_shrink_0().text_size(px(metrics::caption())).text_color(p.warning).px_1p5().py(px(1.)).rounded(px(4.)).bg(p.hover)
            .child(format!("Idle · {}", servers::human_uptime(uptime)))
    }

    fn servers_list(&self, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut list = v_flex().px(px(8.)).pb_2().gap(px(5.));
        if self.snap.servers.is_empty() {
            list = list.child(self.empty_state("No servers running", "Start a dev server in any terminal.", p));
        }
        for server in &self.snap.servers {
            let open = self.expanded.contains(&server.port) && !self.cleaning;
            let stopping = self.stopping.contains(&server.port);
            // Each card rises a few pixels and fades in when it appears; a stopping one dims.
            list = list.child(v_flex().id(("server-card", server.port as usize)).w_full().flex_shrink_0().rounded(px(8.)).bg(p.card).overflow_hidden()
                .when(stopping, |d| d.opacity(0.45))
                .child(self.server_row(server, open, p, cx))
                .when(open, |d| d.child(self.process_tree(server, p, cx)))
                .with_animation(ElementId::Name(format!("server-in-{}", server.port).into()), Animation::new(Duration::from_millis(260)).with_easing(|t| 1. - (1. - t).powi(3)),
                    |d, t| d.opacity(t).relative().top(px(6. * (1. - t)))));
        }
        list
    }

    /// Watchers or checks: one card per command, opened to show where it came from. Checks that ended in the last
    /// minutes are listed under the running ones.
    fn jobs_list(&self, kind: Kind, p: &Palette, cx: &mut Context<Self>) -> Div {
        let mut list = v_flex().px(px(8.)).pb_2().gap(px(5.));
        let jobs: Vec<&Job> = self.snap.jobs.iter().filter(|j| j.kind == kind).collect();
        let recent = if kind == Kind::Check { servers::recent() } else { vec![] };
        if jobs.is_empty() && recent.is_empty() {
            list = list.child(match kind {
                Kind::Watcher => self.empty_state("No watchers running", "Programs that rebuild on every change, like pnpm dev, show up here.", p),
                Kind::Check => self.empty_state("No checks running", "Lint, type checks, tests and builds show up here while they run.", p),
            });
        }
        for j in jobs {
            let open = self.open_jobs.contains(&j.pid);
            let stopping = self.stopping_jobs.contains(&j.pid);
            list = list.child(v_flex().id(("job-card", j.pid as usize)).w_full().flex_shrink_0().rounded(px(8.)).bg(p.card).overflow_hidden()
                .when(stopping, |d| d.opacity(0.45))
                .child(self.job_row(j, open, p, cx))
                .when(open, |d| d.child(self.job_detail(j, p, cx)))
                .with_animation(ElementId::Name(format!("job-in-{}", j.pid).into()), Animation::new(Duration::from_millis(260)).with_easing(|t| 1. - (1. - t).powi(3)),
                    |d, t| d.opacity(t).relative().top(px(6. * (1. - t)))));
        }
        if !recent.is_empty() { list = list.child(self.finished_list(&recent, p, cx)); }
        list
    }

    fn job_row(&self, j: &Job, open: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let pid = j.pid;
        let group: SharedString = format!("job-row-{pid}").into();
        let ground = p.card.blend(p.hover);
        let mono = Self::mono(cx);
        let from = self.session_of(&j.ancestors, cx).map(|s| s.title);
        let line = match &from { Some(t) => format!("{} · {t}", servers::human_uptime(j.uptime)), None => servers::human_uptime(j.uptime) };
        h_flex().id(("job", pid as usize)).group(group.clone()).relative().w_full().h(px(64.)).px_2p5().gap_2().items_center().cursor_pointer()
            .hover(|d| d.bg(ground))
            .on_click(cx.listener(move |v, _, _, cx| { if !v.open_jobs.remove(&pid) { v.open_jobs.insert(pid); } cx.notify(); }))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).flex_shrink_0().text_color(p.faint))
            .child(v_flex().flex_1().min_w_0().gap(px(3.))
                .child(h_flex().gap_1p5().items_center()
                    .child(div().size(px(5.)).rounded_full().bg(if j.kind == Kind::Check { p.accent } else { p.success }).flex_shrink_0())
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(j.project.clone()))
                    .when(servers::forgotten(j.uptime, j.cpu), |d| d.child(Self::idle_pill(j.uptime, p))))
                .child(div().truncate().font_family(mono.clone()).text_size(px(metrics::caption())).text_color(p.muted).child(j.command.clone()))
                .child(div().truncate().text_size(px(metrics::caption())).text_color(p.faint).child(line)))
            .child(v_flex().w(px(70.)).flex_shrink_0().items_end().font_family(mono).gap(px(3.))
                .child(div().text_size(px(metrics::small())).text_color(if j.rss >= 2 * 1_073_741_824 { p.warning } else { p.text }).child(mb(j.rss)))
                .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(format!("{} CPU", fmt_cpu(j.cpu)))))
            .child(h_flex().absolute().top_0().bottom_0().right(px(8.)).pl(px(18.)).gap(px(2.)).items_center()
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.3)))
                .opacity(0.).group_hover(group, |d| d.opacity(1.))
                .child(super::view::hover_action(("job-stop", pid as usize), IconName::Square, "Stop", p,
                    cx.listener(move |v, _, _, cx| { cx.stop_propagation(); v.stop_job(pid, cx); }))))
    }

    /// An opened watcher or check: its whole command, the terminal it was started from (a click goes there) and Stop.
    fn job_detail(&self, j: &Job, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let pid = j.pid;
        let mono = Self::mono(cx);
        let processes = if j.procs.len() == 1 { "1 process".to_string() } else { format!("{} processes", j.procs.len()) };
        let mut col = v_flex().w_full().px_2p5().pb_2p5().gap_2()
            .child(div().w_full().h(px(1.)).bg(p.border.opacity(0.45)))
            .child(div().id(("job-command", pid as usize)).truncate().text_size(px(metrics::caption())).text_color(p.faint).font_family(mono)
                .tip(j.command.clone()).child(j.command.clone()))
            .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(format!("{processes} · PID {pid}")));
        if let Some(session) = self.session_of(&j.ancestors, cx) {
            let tab = session.tab;
            col = col.child(h_flex().id(("job-session", pid as usize)).gap_1().items_center().cursor_pointer().text_size(px(metrics::caption())).text_color(p.muted).hover(|d| d.text_color(p.text))
                .child(Icon::new(IconName::SquareTerminal).size(px(12.)))
                .child(div().min_w_0().truncate().child(format!("Started from {}", session.title)))
                .on_click(move |_, w, cx| Self::open_terminal(tab, w, cx)));
        }
        col.child(h_flex().items_center().gap_1().child(div().flex_1())
            .child(super::view::ghost_button(format!("job-stop-{pid}"), "Stop", p).text_color(p.danger).on_click(cx.listener(move |v, _, _, cx| v.stop_job(pid, cx)))))
    }

    /// Checks that ended in the last ten minutes: green when they passed, red with their exit code when they failed
    /// (known for commands typed in a Parcel terminal; one an agent ran was only seen to end).
    fn finished_list(&self, items: &[servers::Finished], p: &Palette, cx: &App) -> Div {
        let mono = Self::mono(cx);
        let mut col = v_flex().w_full().gap(px(2.)).pt_1()
            .child(div().px_1().pb_1().text_size(px(metrics::caption())).text_color(p.faint).child("Finished in the last 10 minutes"));
        for (i, f) in items.iter().enumerate() {
            let (dot, status) = match f.code { Some(0) => (p.success, "passed".to_string()), Some(c) => (p.danger, format!("exit {c}")), None => (p.muted, "finished".to_string()) };
            let name = f.project.clone().unwrap_or_else(|| "Project".to_string());
            col = col.child(h_flex().id(("finished", i)).w_full().flex_shrink_0().min_h(px(44.)).px_2p5().gap_2().items_center().rounded(px(8.)).bg(p.card)
                .child(div().size(px(5.)).rounded_full().bg(dot).flex_shrink_0())
                .child(v_flex().flex_1().min_w_0().gap(px(2.))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(name))
                    .child(div().truncate().font_family(mono.clone()).text_size(px(metrics::caption())).text_color(p.faint).child(f.command.clone())))
                .child(v_flex().flex_shrink_0().items_end().gap(px(2.))
                    .child(div().text_size(px(metrics::small())).text_color(if f.code.is_some_and(|c| c != 0) { p.danger } else { p.muted }).child(status))
                    .child(div().font_family(mono.clone()).text_size(px(metrics::caption())).text_color(p.faint).child(format!("{} · {}", took(f.secs), ago(f.ended.elapsed().as_secs()))))));
        }
        col
    }

    /// The programs using the most memory and CPU, their processes together (a browser, a language server), whether
    /// or not they are development tools.
    fn heavy_list(&self, p: &Palette, cx: &App) -> Div {
        let mono = Self::mono(cx);
        let mut list = v_flex().px(px(8.)).pb_2().gap(px(5.));
        if self.snap.heavy.is_empty() {
            return list.child(self.empty_state("Nothing to show yet", "The programs using the most memory and CPU show up here.", p));
        }
        list = list.child(div().px_1().text_size(px(metrics::caption())).text_color(p.faint).child("Using the most right now. 100% CPU is one logical core."));
        let largest = self.snap.heavy.iter().map(|h| h.rss).max().unwrap_or(1).max(1);
        for (i, h) in self.snap.heavy.iter().enumerate() {
            let count = if h.count == 1 { "1 process".to_string() } else { format!("{} processes", h.count) };
            list = list.child(h_flex().id(("heavy", i)).w_full().flex_shrink_0().h(px(48.)).px_2p5().gap_2().items_center().rounded(px(8.)).bg(p.card)
                .child(v_flex().flex_1().min_w_0().gap(px(3.))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(h.name.clone()))
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(count)))
                .child(div().w(px(56.)).flex_shrink_0().text_right().font_family(mono.clone()).text_size(px(metrics::small())).text_color(if h.cpu >= 50. { p.warning } else { p.muted }).child(fmt_cpu(h.cpu)))
                .child(v_flex().w(px(70.)).flex_shrink_0().gap(px(3.)).items_end()
                    .child(div().font_family(mono.clone()).text_size(px(metrics::small())).text_color(if h.rss >= 2 * 1_073_741_824 { p.warning } else { p.text }).child(mb(h.rss)))
                    .child(div().w(px(40.)).h(px(2.)).rounded_full().bg(p.hover_strong)
                        .child(div().h_full().w(relative((h.rss as f32 / largest as f32).clamp(0., 1.))).rounded_full().bg(p.muted.opacity(0.45))))));
        }
        list
    }

    fn server_row(&self, s: &Server, open: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let port = s.port;
        let pid = s.pid;
        let group: SharedString = format!("srv-row-{port}").into();
        let ground = p.card.blend(p.hover);
        let name = s.project.as_ref().unwrap_or(&s.name).clone();
        let context = s.branch.as_ref().map(|b| format!("{b} · {}", servers::human_uptime(s.uptime)))
            .unwrap_or_else(|| format!("{} · {}", s.name, servers::human_uptime(s.uptime)));
        let mut row = h_flex().id(("server", port as usize)).group(group.clone()).relative().w_full()
            .h(px(56.)).px_2p5().gap_2().items_center().cursor_pointer()
            .hover(|d| d.bg(ground))
            .on_click(cx.listener(move |v, _, _, cx| v.toggle_server(port, cx)));
        if self.cleaning {
            row = row.child(div().size(px(14.)).flex_shrink_0().rounded(px(4.)).border_1().border_color(p.border_strong)
                .when(self.selected.contains(&port), |d| d.bg(p.text).child(Icon::new(IconName::Check).size(px(12.)).text_color(p.card))));
        } else {
            row = row.child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).flex_shrink_0().text_color(p.faint));
        }
        row = row.child(v_flex().flex_1().min_w_0().gap(px(3.))
            .child(h_flex().gap_1p5().items_center()
                .child(div().size(px(5.)).rounded_full().bg(p.success).flex_shrink_0())
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(name))
                .when(servers::forgotten(s.uptime, s.cpu), |d| d.child(Self::idle_pill(s.uptime, p)))
                .child(div().font_family(Self::mono(cx)).text_size(px(metrics::caption())).text_color(p.muted)
                    .px_1p5().py(px(1.)).rounded(px(4.)).bg(p.hover).child(format!(":{port}"))))
            .child(div().truncate().text_size(px(metrics::caption())).text_color(p.faint).child(context)))
            // The last ten minutes of CPU at a glance (opening the row shows memory and CPU in full).
            .child(div().w(px(56.)).flex_shrink_0().child(history_line(self.history.get(&port).map(|h| h.iter().map(|x| x.1).collect()).unwrap_or_default(),
                if s.cpu >= 50. { p.warning } else { p.muted.opacity(0.7) })))
            .child(v_flex().w(px(70.)).flex_shrink_0().items_end().font_family(Self::mono(cx)).gap(px(3.))
                .child(div().text_size(px(metrics::small())).text_color(if s.rss >= 2 * 1_073_741_824 { p.warning } else { p.text }).child(mb(s.rss)))
                .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(format!("{} CPU", fmt_cpu(s.cpu)))));
        if !self.cleaning {
            let url = format!("http://localhost:{port}");
            row = row.child(h_flex().absolute().top_0().bottom_0().right(px(8.)).pl(px(18.)).gap(px(2.)).items_center()
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.3)))
                .opacity(0.).group_hover(group, |d| d.opacity(1.))
                .child(super::view::hover_action(("srv-open", port as usize), IconName::ArrowUpRight, "Open in browser", p,
                    move |_, _, cx| { cx.stop_propagation(); cx.open_url(&url); }))
                .child(super::view::hover_action(("srv-stop", port as usize), IconName::Square, "Stop server", p,
                    cx.listener(move |v, _, _, cx| { cx.stop_propagation(); v.stop_server(port, pid, cx); }))));
        }
        row
    }

    fn process_tree(&self, server: &Server, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let port = server.port;
        let mono = Self::mono(cx);
        let history: Vec<_> = self.history.get(&port).map(|h| h.iter().copied().collect()).unwrap_or_default();
        let chart = |label: &'static str, values: Vec<f32>| v_flex().flex_1().min_w_0().gap_1()
            .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(label))
            .child(history_line(values, p.muted.opacity(0.7)));
        let mut tree = v_flex().w_full().px_2p5().pb_2p5().gap_2()
            .child(div().w_full().h(px(1.)).bg(p.border.opacity(0.45)))
            .child(h_flex().gap_3()
                .child(chart("Memory · 10 min", history.iter().map(|x| x.0).collect()))
                .child(chart("CPU · 10 min", history.iter().map(|x| x.1).collect())))
            .child(h_flex().items_center().gap_2().text_size(px(metrics::caption())).text_color(p.faint)
                .child(div().flex_1().child(format!("Processes · {}", server.procs.len())))
                .child(div().id(("process-cpu-help", port as usize)).w(px(48.)).text_right().tip("Own process CPU, excluding children. 100% is one logical core.").child("CPU"))
                .child(div().id(("process-memory-help", port as usize)).w(px(68.)).text_right().tip("Resident memory of this process. Children are listed separately.").child("Memory")));
        let mut rows = v_flex().gap(px(2.));
        let largest = server.procs.iter().map(|p| p.rss).max().unwrap_or(1).max(1);
        for (proc, has_children) in visible_processes(port, &server.procs, &self.collapsed) {
            let pid = proc.pid;
            let folded = self.collapsed.contains(&(port, pid));
            let depth = proc.depth.min(6);
            let program = std::path::Path::new(&proc.name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| proc.name.clone());
            let full_command = if proc.args.is_empty() { proc.name.clone() } else { proc.args.clone() };
            let mut row = h_flex().id(SharedString::from(format!("server-proc-{port}-{pid}"))).relative().min_h(px(36.)).gap_2().items_center().rounded(px(5.))
                .when(has_children, |d| d.cursor_pointer().hover(|d| d.bg(p.hover))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        if !v.collapsed.remove(&(port, pid)) { v.collapsed.insert((port, pid)); }
                        cx.notify();
                    })))
                .child(h_flex().relative().flex_1().min_w_0().pl(px(depth as f32 * 12.)).gap_1().items_center()
                    .child(Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(10.)).flex_shrink_0().when(!has_children, |i| i.opacity(0.)))
                    .child(v_flex().flex_1().min_w_0().gap(px(1.))
                        .child(h_flex().gap_1().items_center()
                            .child(div().id(SharedString::from(format!("server-proc-name-{port}-{pid}"))).min_w_0().truncate().tip(full_command)
                                .text_size(px(metrics::small())).text_color(if proc.pid == server.pid { p.text } else { p.muted }).child(program))
                            .when(proc.pid == server.pid, |d| d.child(div().size(px(4.)).rounded_full().bg(p.success).flex_shrink_0())))
                        .child(div().font_family(mono.clone()).text_size(px(metrics::caption() - 1.)).text_color(p.faint).child(format!("PID {pid}")))))
                .child(div().w(px(48.)).flex_shrink_0().text_right().font_family(mono.clone()).text_size(px(metrics::small())).text_color(if proc.cpu >= 50. { p.warning } else { p.muted }).child(fmt_cpu(proc.cpu)))
                .child(v_flex().w(px(68.)).flex_shrink_0().gap(px(3.)).items_end()
                    .child(div().font_family(mono.clone()).text_size(px(metrics::small())).child(mb(proc.rss)))
                    .child(div().w(px(40.)).h(px(2.)).rounded_full().bg(p.hover_strong)
                        .child(div().h_full().w(relative((proc.rss as f32 / largest as f32).clamp(0., 1.))).rounded_full().bg(p.muted.opacity(0.45)))));
            for level in 0..depth {
                row = row.child(div().absolute().left(px(4. + level as f32 * 12.)).top(px(1.)).bottom(px(1.)).w(px(1.)).bg(p.border.opacity(0.6)));
            }
            rows = rows.child(row);
        }
        tree = tree.child(rows);
        let url = format!("http://localhost:{port}");
        let copy = url.clone();
        let command = server.command.clone();
        tree = tree.child(div().id(("server-command", port as usize)).truncate().text_size(px(metrics::caption())).text_color(p.faint).font_family(mono)
            .tip(command.clone()).child(command));
        let session = self.session(server, cx);
        if let Some(ref session) = session {
            let tab = session.tab;
            tree = tree.child(h_flex().id(("server-session", port as usize)).gap_1().items_center().cursor_pointer().text_size(px(metrics::caption())).text_color(p.muted).hover(|d| d.text_color(p.text))
                .child(Icon::new(IconName::SquareTerminal).size(px(12.)))
                .child(div().min_w_0().truncate().child(session.title.clone()))
                .on_click(move |_, w, cx| Self::open_terminal(tab, w, cx)));
        }
        let restart_cmd = session.and_then(|s| s.command);
        let can_restart = restart_cmd.is_some() || server.cwd.is_some() && !server.command.is_empty();
        let restart_server = server.clone();
        let pid = server.pid;
        tree.child(h_flex().items_center().gap_1()
            .child(super::view::small_button(format!("server-browser-{port}"), "Open in browser", p).on_click(move |_, _, cx| cx.open_url(&url)))
            .child(super::view::hover_action(("server-copy", port as usize), IconName::Copy, "Copy URL", p,
                move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))))
            .child(div().flex_1())
            .child(super::view::bar_button_tip_enabled("server-restart", IconName::RotateCw, "Restart server", p, can_restart,
                cx.listener(move |_, _, _, cx| Self::restart(&restart_server, restart_cmd.clone(), cx))))
            .child(super::view::ghost_button(format!("server-stop-{port}"), "Stop", p).text_color(p.danger).on_click(cx.listener(move |v, _, _, cx| v.stop_server(port, pid, cx)))))
    }

    fn render_footer(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let mut footer = h_flex().px_3().py_2().items_center().gap_2().flex_shrink_0();
        if self.cleaning {
            let count = self.selected.len();
            footer = footer
                .child(super::view::small_button("servers-done-selecting", "Done", p).on_click(cx.listener(|v, _, _, cx| { v.cleaning = false; v.selected.clear(); cx.notify(); })))
                .child(div().flex_1())
                .child(metrics::button("servers-stop-selected").danger().disabled(count == 0).label(format!("Stop {count} · {}", mb(selected_memory(&self.snap, &self.selected))))
                    .on_click(cx.listener(|v, _, _, cx| {
                        let mut stopped = HashSet::new();
                        let picked: Vec<(u16, u32)> = v.snap.servers.iter().filter(|s| v.selected.contains(&s.port)).map(|s| (s.port, s.pid)).collect();
                        for (port, pid) in picked { if stopped.insert(pid) { v.stopping.insert(port); servers::stop(pid); } }
                        v.selected.clear(); v.cleaning = false; cx.notify();
                    })));
        } else if self.tab == Tab::Servers {
            footer = footer
                .child(metrics::button("servers-clean-up").subtle().label("Select servers").disabled(self.snap.servers.is_empty())
                    .on_click(cx.listener(|v, _, _, cx| { v.cleaning = true; v.selected.clear(); cx.notify(); })))
                .child(div().flex_1())
                .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("Updated every 2s"));
        } else {
            footer = footer.child(div().flex_1()).child(div().text_size(px(metrics::caption())).text_color(p.faint).child("Updated every 2s"));
        }
        footer
    }
}

/// The scanner emits a depth-first tree. Fold only descendants of a collapsed
/// process, keeping its siblings and the order of the scanner's samples intact.
fn visible_processes<'a>(port: u16, procs: &'a [Proc], collapsed: &HashSet<(u16, u32)>) -> Vec<(&'a Proc, bool)> {
    let mut hidden_below = None;
    let mut visible = vec![];
    for (i, process) in procs.iter().enumerate() {
        if hidden_below.is_some_and(|depth| process.depth > depth) { continue; }
        hidden_below = None;
        let children = procs.get(i + 1).is_some_and(|p| p.depth > process.depth);
        visible.push((process, children));
        if children && collapsed.contains(&(port, process.pid)) { hidden_below = Some(process.depth); }
    }
    visible
}

fn selected_memory(snap: &Snapshot, selected: &HashSet<u16>) -> u64 {
    let mut seen = HashSet::new();
    snap.servers.iter().filter(|s| selected.contains(&s.port)).flat_map(|s| &s.procs).filter(|p| seen.insert(p.pid)).map(|p| p.rss).sum()
}

#[cfg(test)]
mod tests {
    use super::{HashSet, Proc, Server, Snapshot, selected_memory, visible_processes};

    #[test]
    fn folding_a_process_preserves_siblings_and_other_servers() {
        let procs: Vec<_> = [(1, 0), (2, 1), (3, 2), (4, 1), (5, 2)].into_iter()
            .map(|(pid, depth)| Proc { pid, depth, ..Default::default() }).collect();
        let folded = HashSet::from([(3000, 2)]);
        let visible = visible_processes(3000, &procs, &folded);
        assert_eq!(visible.iter().map(|(p, _)| p.pid).collect::<Vec<_>>(), [1, 2, 4, 5]);
        assert_eq!(visible.iter().map(|(_, branch)| *branch).collect::<Vec<_>>(), [true, true, true, false]);
        assert_eq!(visible_processes(3001, &procs, &folded).len(), 5);
        assert_eq!(visible_processes(3000, &procs, &HashSet::from([(3000, 1)])).len(), 1);
    }

    #[test]
    fn selecting_shared_process_trees_counts_each_process_once() {
        let proc = Proc { pid: 42, rss: 1024, ..Default::default() };
        let snap = Snapshot { servers: vec![
            Server { port: 3000, procs: vec![proc.clone()], ..Default::default() },
            Server { port: 3001, procs: vec![proc], ..Default::default() },
        ], ..Default::default() };
        assert_eq!(selected_memory(&snap, &HashSet::from([3000, 3001])), 1024);
        assert_eq!(selected_memory(&snap, &HashSet::new()), 0);
    }
}
