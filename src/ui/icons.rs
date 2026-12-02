//! File-type icons for the file tree (Lucide set).
use gpui_kit_assets::IconName;

/// The same circular, steadily rotating indicator for every loading state: a faint full circle with a
/// turning arc, stroked thicker than the icon font.
/// The arc's place comes from a clock, so it is right whenever a frame is drawn; what keeps frames coming is
/// `turning` (below), which wakes the views that hold a spinner and nothing else.
pub fn spinner(size: f32, color: gpui::Hsla) -> gpui::Div {
    use gpui::{Styled as _, ParentElement as _, px, point};
    static START: std::sync::LazyLock<std::time::Instant> = std::sync::LazyLock::new(std::time::Instant::now);
    let ring = gpui::canvas(|_, _, _| {}, move |bounds, _, window, cx| {
        let stroke = (size / 6.5).max(1.9);
        let r = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - stroke / 2.;
        let c = bounds.center();
        let at = |a: f32| point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
        let mut track = gpui::PathBuilder::stroke(px(stroke));
        track.move_to(at(0.)); track.arc_to(point(px(r), px(r)), px(0.), false, true, at(std::f32::consts::PI)); track.arc_to(point(px(r), px(r)), px(0.), false, true, at(0.));
        if let Ok(path) = track.build() { window.paint_path(path, color.opacity(0.22)); }
        // With "Reduce motion" on (System Settings → Accessibility) the arc stands still.
        let moving = !cx.reduce_motion();
        let start = if moving { START.elapsed().as_secs_f32() * std::f32::consts::TAU } else { -std::f32::consts::FRAC_PI_2 };
        let mut arc = gpui::PathBuilder::stroke(px(stroke));
        arc.move_to(at(start)); arc.arc_to(point(px(r), px(r)), px(0.), false, true, at(start + std::f32::consts::FRAC_PI_2 * 1.2));
        if let Ok(path) = arc.build() { window.paint_path(path, color); }
        if moving { turning(&bounds, window, cx); }
    }).size_full();
    gpui::div().size(px(size)).flex_shrink_0().child(ring)
}

// ---- Keeping spinners turning ---------------------------------------------------------------------------
//
// Every frame redraws the window's chrome (several milliseconds), so frames are what a spinner costs, and
// asking for one on every paint kept an idle window at 60 fps once. Three things keep it cheap and still smooth:
//  * Only the views that painted a spinner are woken. The workspace's own chrome is woken through the window's
//    root view, because notifying the workspace itself would redraw the sidebar and the right panel too; those
//    (and the chat) are cached views that nothing else wakes, which is why a spinner inside one used to stand
//    still until something else happened to redraw it.
//  * A frame is waited for on a timer, then caught on the display's own beat (`on_next_frame`), so the gap
//    between two frames is always a whole number of refreshes. A plain timer drifts against the screen, and
//    the arc then lurches between gaps of 3 and 4 refreshes.
//  * A spinner that has just appeared turns at about 30 frames a second for a few seconds, when somebody is
//    most likely watching it; one that has been there a while (an agent working in a tab) turns at about 15.
//    The arc's angle comes from a clock either way, so the speed never changes, only how finely it is drawn.
// A window behind others doesn't turn them at all, and neither does one with "Reduce motion" on.

use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Time between frames of a spinner that has just appeared, and of one that has been turning a while.
const FAST: Duration = Duration::from_millis(32);
const SLOW: Duration = Duration::from_millis(66);
/// How long a new spinner turns at `FAST`; each new one extends it.
const FAST_FOR: Duration = Duration::from_secs(8);
/// A frame is taken as due this much before its time, so one landing just short of it isn't passed over.
const SLACK: Duration = Duration::from_millis(4);
/// Waits are spent on a timer until about this long before a frame is due, then frame by frame.
const LEAD: Duration = Duration::from_millis(20);

/// What one window has going: the spinners painted since the last wake-up, and when the next is due.
#[derive(Default)]
struct Turn {
    /// Something is waking this window's spinners.
    armed: bool,
    /// Tells the wake-ups of the current way of waking from an older one's, which stands down when it finds a newer.
    epoch: u32,
    /// The views that painted a spinner since the last wake-up.
    hosts: HashSet<gpui::EntityId>,
    /// Where spinners were painted since the last wake-up, and before it: one that wasn't in either is new.
    seen: HashSet<u64>,
    before: HashSet<u64>,
    last: Option<Instant>,
    fast_until: Option<Instant>,
}

/// What a spinner being painted asks of the driver.
#[derive(Debug, PartialEq)]
enum Paint {
    /// Nothing: a wake-up is already coming.
    Nothing,
    /// It is the first of a run: start waking them.
    Start,
    /// It is a new one while the others turn slowly: wake them quicker for a while.
    Quicken,
}

/// What a wake-up does.
enum Plan {
    /// Not time yet.
    Wait,
    /// Redraw these views.
    Fire(Vec<gpui::EntityId>),
    /// Nothing was painted since the last one, or the window is behind others: stop.
    Stop,
}

fn next_epoch() -> u32 {
    static EPOCH: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
    EPOCH.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1
}

impl Turn {
    fn fast(&self, now: Instant) -> bool { self.fast_until.is_some_and(|t| now < t) }

    /// How long until the next frame is due.
    fn due(&self, now: Instant) -> Duration {
        let since = self.last.map_or(Duration::ZERO, |l| now.saturating_duration_since(l));
        (if self.fast(now) { FAST } else { SLOW }).saturating_sub(since)
    }

    /// A spinner was painted at `place` inside the view `host`.
    fn paint(&mut self, host: gpui::EntityId, place: u64, now: Instant) -> Paint {
        self.hosts.insert(host);
        let new = !self.seen.contains(&place) && !self.before.contains(&place);
        self.seen.insert(place);
        if !self.armed {
            self.armed = true;
            self.epoch = next_epoch();
            self.last = Some(now);
            self.fast_until = Some(now + FAST_FOR);
            return Paint::Start;
        }
        if !new { return Paint::Nothing; }
        let was_fast = self.fast(now);
        self.fast_until = Some(now + FAST_FOR);
        if was_fast { return Paint::Nothing; }
        self.epoch = next_epoch();
        Paint::Quicken
    }

    /// A wake-up at `now`; `on` is whether this window should be turning spinners at all.
    fn plan(&mut self, now: Instant, on: bool) -> Plan {
        if !on { return Plan::Stop; }
        if self.due(now) > SLACK { return Plan::Wait; }
        if self.seen.is_empty() { return Plan::Stop; }
        self.before = std::mem::take(&mut self.seen);
        self.last = Some(now);
        Plan::Fire(self.hosts.drain().collect())
    }
}

thread_local! { static TURNS: std::cell::RefCell<std::collections::HashMap<gpui::WindowId, Turn>> = Default::default(); }

/// A spinner was painted: remember where and in which view, and see that something is waking them.
fn turning(bounds: &gpui::Bounds<gpui::Pixels>, window: &mut gpui::Window, cx: &mut gpui::App) {
    use std::hash::{Hash, Hasher};
    if !window.is_window_active() { return; }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    ((f32::from(bounds.origin.x) * 2.).round() as i32, (f32::from(bounds.origin.y) * 2.).round() as i32, f32::from(bounds.size.width).round() as i32).hash(&mut h);
    let (id, host, place) = (window.window_handle().window_id(), window.current_view(), h.finish());
    let ask = TURNS.with(|t| t.borrow_mut().entry(id).or_default().paint(host, place, Instant::now()));
    if ask != Paint::Nothing { drive(window, cx); }
}

/// Arranges the next wake-up of this window's spinners: a timer for most of the wait, then the display's beat.
fn drive(window: &gpui::Window, cx: &gpui::App) {
    let id = window.window_handle().window_id();
    let now = Instant::now();
    let Some((epoch, due)) = TURNS.with(|t| t.borrow().get(&id).map(|s| (s.epoch, s.due(now)))) else { return };
    let wait = due.saturating_sub(LEAD);
    if wait < Duration::from_millis(2) {
        window.on_next_frame(move |window, cx| wake(window, cx, epoch));
    } else {
        window.spawn(cx, async move |cx| {
            cx.background_executor().timer(wait).await;
            let _ = cx.update(|window, cx| wake(window, cx, epoch));
        }).detach();
    }
}

fn wake(window: &mut gpui::Window, cx: &mut gpui::App, epoch: u32) {
    let id = window.window_handle().window_id();
    let on = window.is_window_active() && !cx.reduce_motion();
    let plan = TURNS.with(|t| {
        let mut t = t.borrow_mut();
        let s = t.get_mut(&id)?;
        if s.epoch != epoch { return None; }
        let plan = s.plan(Instant::now(), on);
        if matches!(plan, Plan::Stop) { t.remove(&id); }
        Some(plan)
    });
    match plan {
        None | Some(Plan::Stop) => {}
        Some(Plan::Wait) => drive(window, cx),
        Some(Plan::Fire(hosts)) => { wake_hosts(window, cx, hosts); drive(window, cx); }
    }
}

/// Redraws the views that held a spinner. A workspace's own chrome is woken through the window's root view (the
/// workspace itself is a child of it and is rebuilt either way, but notifying it would also redraw the cached
/// panels that observe it); any other view (a panel, the chat, a popup) is notified itself.
fn wake_hosts(window: &gpui::Window, cx: &mut gpui::App, hosts: Vec<gpui::EntityId>) {
    let workspaces: Vec<gpui::EntityId> = cx.try_global::<super::Windows>().map(|w| w.0.iter().map(|w| w.entity_id()).collect()).unwrap_or_default();
    let mut chrome = vec![];
    for h in hosts { if workspaces.contains(&h) { chrome.push(h); } else { cx.notify(h); } }
    if chrome.is_empty() { return; }
    match window.root::<gpui_component::Root>().flatten() {
        Some(root) => cx.notify(root.entity_id()),
        None => for h in chrome { cx.notify(h); },
    }
}

#[cfg(test)]
mod turn_tests {
    use super::*;
    fn view(n: u64) -> gpui::EntityId { gpui::EntityId::from(n) }
    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    #[test]
    fn the_first_spinner_starts_the_run_and_a_repeat_of_it_asks_for_nothing() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        assert_eq!(t.paint(view(1), 10, t0), Paint::Start);
        assert_eq!(t.paint(view(1), 10, t0 + ms(5)), Paint::Nothing);
        assert_eq!(t.paint(view(2), 11, t0 + ms(5)), Paint::Nothing, "a new one while the run is quick changes nothing");
    }

    #[test]
    fn a_new_spinner_quickens_a_slow_run_once() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        let late = t0 + FAST_FOR + ms(500);
        assert!(!t.fast(late));
        let epoch = t.epoch;
        assert_eq!(t.paint(view(2), 11, late), Paint::Quicken);
        assert_ne!(t.epoch, epoch, "the slower way of waking stands down");
        assert!(t.fast(late + ms(1)));
        assert_eq!(t.paint(view(3), 12, late + ms(1)), Paint::Nothing);
    }

    #[test]
    fn a_spinner_seen_before_is_not_new_even_after_a_wake_up() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        let late = t0 + FAST_FOR + ms(500);
        assert!(matches!(t.plan(late, true), Plan::Fire(_)));
        assert_eq!(t.paint(view(1), 10, late), Paint::Nothing, "it was painted before the wake-up");
    }

    #[test]
    fn frames_wait_for_their_turn() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        assert!(matches!(t.plan(t0 + ms(10), true), Plan::Wait));
        assert!(matches!(t.plan(t0 + ms(27), true), Plan::Wait), "{:?} to go is more than the slack", t.due(t0 + ms(27)));
        let Plan::Fire(hosts) = t.plan(t0 + ms(29), true) else { panic!("due") };
        assert_eq!(hosts, vec![view(1)]);
    }

    #[test]
    fn a_long_running_spinner_is_drawn_less_often_than_a_new_one() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        let late = t0 + FAST_FOR + ms(500);
        assert!(matches!(t.plan(late, true), Plan::Fire(_)));
        t.paint(view(1), 10, late);
        assert!(matches!(t.plan(late + ms(40), true), Plan::Wait), "40 ms is quick-run timing, not slow");
        assert!(matches!(t.plan(late + ms(63), true), Plan::Fire(_)));
    }

    #[test]
    fn the_views_woken_are_the_ones_that_painted_since_the_last_wake_up() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        t.paint(view(2), 11, t0);
        let Plan::Fire(mut hosts) = t.plan(t0 + ms(40), true) else { panic!("due") };
        hosts.sort_by_key(|h| h.as_u64());
        assert_eq!(hosts, vec![view(1), view(2)]);
        // Only the second one painted again: only it is woken next time.
        t.paint(view(2), 11, t0 + ms(41));
        let Plan::Fire(hosts) = t.plan(t0 + ms(80), true) else { panic!("due") };
        assert_eq!(hosts, vec![view(2)]);
    }

    #[test]
    fn it_stops_when_nothing_was_painted_since_the_last_wake_up() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        assert!(matches!(t.plan(t0 + ms(40), true), Plan::Fire(_)));
        assert!(matches!(t.plan(t0 + ms(80), true), Plan::Stop), "the spinner is gone");
    }

    #[test]
    fn it_stops_in_a_window_that_is_behind_others_or_asks_for_less_motion() {
        let (mut t, t0) = (Turn::default(), Instant::now());
        t.paint(view(1), 10, t0);
        assert!(matches!(t.plan(t0 + ms(5), false), Plan::Stop));
    }
}

/// A still ring filled clockwise from the top to `fraction` (0..1): how much of a limit is left.
pub fn ring(size: f32, fraction: f32, color: gpui::Hsla) -> gpui::Div {
    use gpui::{Styled as _, ParentElement as _, px, point};
    let fraction = fraction.clamp(0., 1.);
    let ring = gpui::canvas(|_, _, _| {}, move |bounds, _, window, _| {
        let stroke = (size / 6.).max(2.);
        let r = f32::from(bounds.size.width.min(bounds.size.height)) / 2. - stroke / 2.;
        let c = bounds.center();
        let top = -std::f32::consts::FRAC_PI_2;
        let at = |a: f32| point(c.x + px(r * a.cos()), c.y + px(r * a.sin()));
        let rr = point(px(r), px(r));
        let mut track = gpui::PathBuilder::stroke(px(stroke));
        track.move_to(at(0.)); track.arc_to(rr, px(0.), false, true, at(std::f32::consts::PI)); track.arc_to(rr, px(0.), false, true, at(0.));
        if let Ok(path) = track.build() { window.paint_path(path, color.opacity(0.2)); }
        if fraction > 0.005 {
            let mut arc = gpui::PathBuilder::stroke(px(stroke));
            arc.move_to(at(top));
            // In halves, so a nearly full ring still draws the long way round.
            let end = top + std::f32::consts::TAU * fraction.min(0.999);
            let mid = top + std::f32::consts::PI;
            if end > mid { arc.arc_to(rr, px(0.), false, true, at(mid)); }
            arc.arc_to(rr, px(0.), false, true, at(end));
            if let Ok(path) = arc.build() { window.paint_path(path, color); }
        }
    }).size_full();
    gpui::div().size(px(size)).flex_shrink_0().child(ring)
}

pub fn file_icon(name: &str, is_dir: bool, open: bool) -> IconName {
    if is_dir { return if open { IconName::FolderOpen } else { IconName::Folder }; }
    let lower = name.to_lowercase();
    match lower.as_str() {
        "package.json" | "package-lock.json" | "composer.json" | "composer.lock" | "cargo.toml" | "cargo.lock" | "yarn.lock" | "pnpm-lock.yaml" | "bun.lockb" => return IconName::Package,
        ".gitignore" | ".gitattributes" | ".gitmodules" | ".gitkeep" => return IconName::GitBranch,
        "dockerfile" | "makefile" | ".editorconfig" | ".npmrc" | ".nvmrc" | ".prettierrc" | ".eslintrc" => return IconName::FileCog,
        "license" | "license.md" | "licence" => return IconName::FileBadge,
        _ => {}
    }
    if lower.starts_with("readme") { return IconName::BookOpen; }
    if lower.starts_with(".env") { return IconName::FileKey; }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    match ext {
        "json" | "jsonc" | "json5" => IconName::FileBraces,
        "md" | "markdown" | "txt" | "rst" => IconName::FileText,
        "rs" | "js" | "mjs" | "cjs" | "jsx" | "ts" | "tsx" | "php" | "py" | "rb" | "go" | "java" | "kt" | "swift" | "c" | "h" | "cpp" | "cs" | "html" | "htm" | "css" | "scss" | "vue" | "svelte" | "astro" => IconName::FileCode,
        "sh" | "bash" | "zsh" | "fish" | "ps1" | "bat" | "cmd" => IconName::FileTerminal,
        "yml" | "yaml" | "toml" | "ini" | "conf" | "cfg" | "xml" | "plist" => IconName::FileCog,
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico" | "bmp" | "avif" | "icns" => IconName::FileImage,
        "zip" | "gz" | "tgz" | "tar" | "rar" | "7z" | "bz2" | "xz" => IconName::FileArchive,
        "lock" => IconName::FileLock,
        "pem" | "key" | "crt" | "cer" | "p12" => IconName::FileKey,
        "csv" | "xlsx" | "xls" | "ods" => IconName::FileSpreadsheet,
        "sql" | "db" | "sqlite" => IconName::FileStack,
        "mp3" | "wav" | "flac" | "ogg" => IconName::FileMusic,
        "mp4" | "mov" | "webm" | "mkv" => IconName::FileVideoCamera,
        "ttf" | "otf" | "woff" | "woff2" => IconName::FileType,
        "diff" | "patch" => IconName::FileDiff,
        _ => IconName::File,
    }
}


/// File icon element: the colorful theme when enabled (Settings → Appearance), else the built-in icon.
pub fn file_icon_el(name: &str, is_dir: bool, open: bool, size: f32, color: gpui::Hsla) -> gpui::AnyElement {
    use gpui::{IntoElement as _, Styled as _, px};
    match super::icon_theme::icon_for(name, is_dir) {
        Some(path) => gpui::img(path).size(px(size)).flex_shrink_0().into_any_element(),
        None => gpui_component::Icon::new(file_icon(name, is_dir, open)).size(px(size)).text_color(color).into_any_element(),
    }
}


/// An installed app's own icon as a cached PNG (read from its bundle, like Finder shows it). macOS only.
pub fn app_icon_png(app: &std::path::Path) -> Option<std::path::PathBuf> {
    static CACHE: std::sync::LazyLock<std::sync::Mutex<std::collections::HashMap<std::path::PathBuf, Option<std::path::PathBuf>>>> = std::sync::LazyLock::new(Default::default);
    if let Some(hit) = CACHE.lock().ok().and_then(|c| c.get(app).cloned()) { return hit; }
    let found = app_icon_uncached(app);
    if let Ok(mut c) = CACHE.lock() { c.insert(app.to_path_buf(), found.clone()); }
    found
}

fn app_icon_uncached(app: &std::path::Path) -> Option<std::path::PathBuf> {
    if !cfg!(target_os = "macos") || !app.exists() { return None; }
    let name = app.file_stem()?.to_string_lossy().replace(' ', "-");
    let cache = crate::store::dir().join("app-icons").join(format!("{name}.png"));
    if cache.exists() { return Some(cache); }
    let plist = std::fs::read_to_string(app.join("Contents/Info.plist")).ok();
    let icon_name = plist.as_deref().and_then(|p| p.split("<key>CFBundleIconFile</key>").nth(1)).and_then(|r| r.split("<string>").nth(1)).and_then(|r| r.split("</string>").next()).map(|s| s.trim_end_matches(".icns").to_string());
    let icns = icon_name.map(|n| app.join("Contents/Resources").join(format!("{n}.icns"))).filter(|p| p.exists())
        .or_else(|| std::fs::read_dir(app.join("Contents/Resources")).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "icns")))?;
    let _ = std::fs::create_dir_all(cache.parent()?);
    let ok = std::process::Command::new("sips").args(["-s", "format", "png", "--resampleHeightWidthMax", "128"]).arg(&icns).arg("--out").arg(&cache)
        .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
    ok.then_some(cache)
}

/// Editors and file managers installed on this computer, for "Open in…": (name, app path).
pub fn open_in_apps() -> Vec<(String, std::path::PathBuf)> {
    static APPS: std::sync::OnceLock<Vec<(String, std::path::PathBuf)>> = std::sync::OnceLock::new();
    APPS.get_or_init(scan_open_in_apps).clone()
}

/// Finds the apps and converts their icons in the background, so "Open in…" opens instantly.
pub fn prewarm_open_in() {
    std::thread::spawn(|| for (_, app) in open_in_apps() { let _ = app_icon_png(&app); });
}

fn scan_open_in_apps() -> Vec<(String, std::path::PathBuf)> {
    const APPS: &[&str] = &["Antigravity IDE", "Antigravity", "Visual Studio Code", "Cursor", "Windsurf", "Zed", "Sublime Text", "Nova", "Xcode", "BBEdit", "TextEdit"];
    let mut out: Vec<(String, std::path::PathBuf)> = vec![];
    if cfg!(target_os = "macos") { out.push(("Finder".into(), "/System/Library/CoreServices/Finder.app".into())); }
    for a in APPS {
        for dir in ["/Applications", "/System/Applications"] {
            let p = std::path::PathBuf::from(format!("{dir}/{a}.app"));
            if p.exists() && !out.iter().any(|(n, _)| n == a) { out.push((a.to_string(), p)); }
        }
    }
    out
}
