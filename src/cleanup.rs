//! Disk Cleanup: what developer tools leave behind (global caches, project build output), how big it is, and
//! deleting it safely. Everything here runs off the UI thread; the page is `ui::cleanup_view`.
use std::io::Read as _;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Duration, Instant, SystemTime};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Os { Mac, Linux, Windows }

impl Os {
    pub fn current() -> Os { if cfg!(target_os = "macos") { Os::Mac } else if cfg!(windows) { Os::Windows } else { Os::Linux } }
}

/// Where a cache is.
#[derive(Clone, Debug)]
pub enum Find {
    /// A folder under the home folder, '/'-separated.
    Home(&'static str),
    /// The folder a tool prints (`brew --cache`), else `or` under the home folder.
    Tool { bin: &'static str, args: &'static [&'static str], or: &'static str },
    /// Parcel's own preview thumbnails.
    Previews,
    /// Folders in the system temp folder whose name starts with this (Metro's caches).
    Temp(&'static str),
}

/// What cleaning does.
#[derive(Clone, Debug, PartialEq)]
pub enum Wipe {
    /// Empties the folders but keeps them: tools expect them to exist.
    Empty,
    /// Deletes the folder (project build output).
    Remove,
    /// The tool's own clean command; emptying the folders when the tool isn't installed.
    Run(&'static str, &'static [&'static str]),
    /// `docker system prune -af`, with `--volumes` only when asked.
    Docker,
    /// `xcrun simctl delete unavailable`: simulators whose runtime is gone.
    Simulators,
}

/// A global cache in the catalog.
pub struct Cache { pub label: &'static str, pub note: &'static str, pub find: Vec<Find>, pub wipe: Wipe }

fn cache(label: &'static str, note: &'static str, find: Vec<Find>, wipe: Wipe) -> Cache { Cache { label, note, find, wipe } }
fn homes(rels: &[&'static str]) -> Vec<Find> { rels.iter().map(|r| Find::Home(r)).collect() }

/// The caches developer tools keep on `os`, each with what cleaning it means.
pub fn catalog(os: Os) -> Vec<Cache> {
    use Os::*;
    let (mac, win) = (os == Mac, os == Windows);
    // The per-user cache folder: ~/Library/Caches, ~/.cache, %LOCALAPPDATA%.
    let by_os = |m: &'static [&'static str], l: &'static [&'static str], w: &'static [&'static str]| homes(match os { Mac => m, Linux => l, Windows => w });
    let mut out = vec![];
    if mac {
        out.push(cache("Xcode DerivedData", "Rebuilt on the next Xcode build", homes(&["Library/Developer/Xcode/DerivedData"]), Wipe::Empty));
        out.push(cache("Xcode Archives", "Archived app builds; keep the ones you still need for crash reports", homes(&["Library/Developer/Xcode/Archives"]), Wipe::Empty));
        out.push(cache("iOS DeviceSupport", "Copied again from a device when it is connected", homes(&["Library/Developer/Xcode/iOS DeviceSupport", "Library/Developer/Xcode/watchOS DeviceSupport", "Library/Developer/Xcode/tvOS DeviceSupport", "Library/Developer/Xcode/visionOS DeviceSupport"]), Wipe::Empty));
        out.push(cache("Unavailable simulators", "Simulators whose OS version is no longer installed", vec![], Wipe::Simulators));
        out.push(cache("Xcode Previews and simulator caches", "Rebuilt when previews and simulators run", homes(&["Library/Developer/Xcode/UserData/Previews", "Library/Developer/CoreSimulator/Caches"]), Wipe::Empty));
        out.push(cache("CocoaPods cache", "Pods are downloaded again on pod install", homes(&["Library/Caches/CocoaPods"]), Wipe::Empty));
    }
    if !win {
        out.push(cache("Homebrew cache", "Downloaded bottles; fetched again when needed", vec![Find::Tool { bin: "brew", args: &["--cache"], or: if mac { "Library/Caches/Homebrew" } else { ".cache/Homebrew" } }], Wipe::Empty));
    }
    out.push(cache("npm cache", "Re-downloaded on the next install", by_os(&[".npm/_cacache"], &[".npm/_cacache"], &["AppData/Local/npm-cache/_cacache"]), Wipe::Empty));
    out.push(cache("pnpm store", "Re-downloaded on the next install", by_os(&["Library/pnpm/store", "Library/Caches/pnpm"], &[".local/share/pnpm/store", ".cache/pnpm"], &["AppData/Local/pnpm/store", "AppData/Local/pnpm-cache"]), Wipe::Empty));
    let mut yarn = by_os(&["Library/Caches/Yarn"], &[".cache/yarn"], &["AppData/Local/Yarn/Cache"]);
    yarn.push(Find::Home(".yarn/berry/cache"));
    out.push(cache("Yarn cache", "Re-downloaded on the next install", yarn, Wipe::Empty));
    out.push(cache("Bun install cache", "Re-downloaded on the next install", homes(&[".bun/install/cache"]), Wipe::Empty));
    // Not ~/.expo itself: it also holds the CLI's login and settings.
    out.push(cache("Expo caches", "Expo Go and simulator builds; Expo downloads them again when needed", homes(&[".expo/ios-simulator-app-cache", ".expo/android-apk-cache", ".expo/cache"]), Wipe::Empty));
    out.push(cache("Metro bundler cache", "React Native's transform cache in the temp folder; rebuilt on the next start", vec![Find::Temp("metro-cache"), Find::Temp("metro-"), Find::Temp("haste-map-"), Find::Temp("react-native-")], Wipe::Remove));
    out.push(cache("Cargo registry and git", "Crates are downloaded again on the next build", homes(&[".cargo/registry", ".cargo/git"]), Wipe::Empty));
    out.push(cache("rustup downloads", "Leftover toolchain downloads", homes(&[".rustup/downloads", ".rustup/tmp"]), Wipe::Empty));
    out.push(cache("Gradle caches", "Re-downloaded on the next Gradle build", homes(&[".gradle/caches", ".gradle/daemon"]), Wipe::Empty));
    out.push(cache("Maven repository", "Re-downloaded on the next Maven build", homes(&[".m2/repository"]), Wipe::Empty));
    out.push(cache("pip cache", "Re-downloaded on the next install", by_os(&["Library/Caches/pip"], &[".cache/pip"], &["AppData/Local/pip/Cache"]), Wipe::Empty));
    out.push(cache("uv cache", "Re-downloaded on the next install", by_os(&[".cache/uv"], &[".cache/uv"], &["AppData/Local/uv/cache"]), Wipe::Empty));
    // Not the whole pypoetry folder: Poetry keeps its virtualenvs there.
    out.push(cache("Poetry cache", "Re-downloaded on the next install", by_os(&["Library/Caches/pypoetry/cache", "Library/Caches/pypoetry/artifacts"], &[".cache/pypoetry/cache", ".cache/pypoetry/artifacts"], &["AppData/Local/pypoetry/Cache/cache", "AppData/Local/pypoetry/Cache/artifacts"]), Wipe::Empty));
    out.push(cache("Composer cache", "Re-downloaded on the next composer install", by_os(&["Library/Caches/composer", ".composer/cache"], &[".cache/composer", ".composer/cache"], &["AppData/Local/Composer"]), Wipe::Empty));
    out.push(cache("Go module cache", "Modules are downloaded again on the next build", vec![Find::Tool { bin: "go", args: &["env", "GOMODCACHE"], or: "go/pkg/mod" }], Wipe::Run("go", &["clean", "-modcache"])));
    out.push(cache("Go build cache", "Rebuilt on the next build", vec![Find::Tool { bin: "go", args: &["env", "GOCACHE"], or: match os { Mac => "Library/Caches/go-build", Linux => ".cache/go-build", Windows => "AppData/Local/go-build" } }], Wipe::Run("go", &["clean", "-cache"])));
    out.push(cache("Docker", "Stopped containers, unused images and build cache", vec![], Wipe::Docker));
    out.push(cache("Unity cache", "Packages are downloaded again when a project opens", by_os(&["Library/Unity/cache"], &[".config/unity3d/cache"], &["AppData/Local/Unity/cache"]), Wipe::Empty));
    out.push(cache("Unity Asset Store cache", "Downloaded again from My Assets", by_os(&["Library/Unity/Asset Store-5.x"], &[".local/share/unity3d/Asset Store-5.x"], &["AppData/Roaming/Unity/Asset Store-5.x"]), Wipe::Empty));
    out.push(cache("Android caches", "Rebuilt on the next Android build", homes(&[".android/cache", ".android/build-cache"]), Wipe::Empty));
    out.push(cache("Flutter and Dart packages", "Fetched again on pub get", by_os(&[".pub-cache/hosted", ".pub-cache/git"], &[".pub-cache/hosted", ".pub-cache/git"], &["AppData/Local/Pub/Cache/hosted", "AppData/Local/Pub/Cache/git"]), Wipe::Empty));
    out.push(cache("Deno cache", "Re-downloaded when a script runs", by_os(&["Library/Caches/deno"], &[".cache/deno"], &["AppData/Local/deno"]), Wipe::Empty));
    out.push(cache("Electron caches", "Electron and electron-builder downloads, fetched again when needed", by_os(&["Library/Caches/electron", "Library/Caches/electron-builder"], &[".cache/electron", ".cache/electron-builder"], &["AppData/Local/electron/Cache", "AppData/Local/electron-builder/Cache"]), Wipe::Empty));
    out.push(cache("VS Code cache", "Rebuilt by the editor; quit it first", by_os(&["Library/Application Support/Code/Cache", "Library/Application Support/Code/CachedData"], &[".config/Code/Cache", ".config/Code/CachedData"], &["AppData/Roaming/Code/Cache", "AppData/Roaming/Code/CachedData"]), Wipe::Empty));
    out.push(cache("Cursor cache", "Rebuilt by the editor; quit it first", by_os(&["Library/Application Support/Cursor/Cache", "Library/Application Support/Cursor/CachedData"], &[".config/Cursor/Cache", ".config/Cursor/CachedData"], &["AppData/Roaming/Cursor/Cache", "AppData/Roaming/Cursor/CachedData"]), Wipe::Empty));
    // On Windows JetBrains' local folder also holds Toolbox's installed IDEs, so it isn't listed there.
    if !win { out.push(cache("JetBrains caches", "Indexes are rebuilt when the IDE opens a project", by_os(&["Library/Caches/JetBrains"], &[".cache/JetBrains"], &[]), Wipe::Empty)); }
    out.push(cache("Playwright browsers", "Installed again with npx playwright install", by_os(&["Library/Caches/ms-playwright"], &[".cache/ms-playwright"], &["AppData/Local/ms-playwright"]), Wipe::Empty));
    out.push(cache("Puppeteer browsers", "Downloaded again on the next install", homes(&[".cache/puppeteer"]), Wipe::Empty));
    out.push(cache("Parcel previews", "Thumbnails Parcel makes again when a file is shown", vec![Find::Previews], Wipe::Empty));
    out
}

/// A folder under `home` from a '/'-separated relative path.
fn under(home: &Path, rel: &str) -> PathBuf { rel.split('/').fold(home.to_path_buf(), |p, s| p.join(s)) }

fn is_real_dir(p: &Path) -> bool { std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()) }

/// The existing folders of a cache, each once.
pub fn resolve(find: &[Find], home: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![];
    for f in find {
        let paths = match f {
            Find::Home(rel) => vec![under(home, rel)],
            Find::Tool { bin, args, or } => vec![run_tool(bin, args, Duration::from_secs(5)).ok()
                .map(|s| PathBuf::from(s.lines().next().unwrap_or("").trim())).filter(|p| p.is_absolute())
                .unwrap_or_else(|| under(home, or))],
            Find::Previews => vec![crate::store::dir().join("preview-cache")],
            Find::Temp(prefix) => std::fs::read_dir(std::env::temp_dir()).ok().into_iter().flatten().flatten()
                .filter(|e| e.file_name().to_string_lossy().starts_with(prefix)).map(|e| e.path()).collect(),
        };
        for path in paths { if is_real_dir(&path) && !out.contains(&path) { out.push(path); } }
    }
    out
}

// ───────────────────────────── project build output ─────────────────────────────

/// When a folder with a rule's name is that rule's output.
#[derive(Debug)]
pub enum When {
    Always,
    /// One of these is beside it (`target` next to Cargo.toml).
    Beside(&'static [&'static str]),
    /// A file with one of these extensions is beside it (`bin` next to a .csproj).
    BesideExt(&'static [&'static str]),
    /// Its parent folder is named this (`ios/build`).
    Parent(&'static str),
    /// It holds this file (`pyvenv.cfg` in a virtual environment).
    Holds(&'static str),
}

/// A kind of project build output.
#[derive(Debug)]
pub struct Rule { pub name: &'static str, pub when: When, pub note: &'static str, pub needed: bool }

const fn rule(name: &'static str, when: When, note: &'static str) -> Rule { Rule { name, when, note, needed: false } }

const JS: &[&str] = &["package.json"];
const UNITY: &[&str] = &["ProjectSettings"];
const DOTNET: &[&str] = &["csproj", "fsproj", "vbproj"];
const GRADLE: &[&str] = &["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"];
const MANIFESTS: &[&str] = &["package.json", "pyproject.toml", "setup.py", "Cargo.toml", "go.mod", "composer.json"];

/// What counts as build output, first match wins.
pub static RULES: &[Rule] = &[
    rule("node_modules", When::Always, "npm packages; npm install puts them back"),
    rule("target", When::Beside(&["Cargo.toml"]), "Cargo build output; cargo build makes it again"),
    rule("target", When::Beside(&["pom.xml"]), "Maven build output; mvn package makes it again"),
    rule("build", When::Parent("ios"), "iOS build output; the next build makes it again"),
    rule("build", When::Parent("android"), "Android build output; Gradle makes it again"),
    rule("build", When::Beside(GRADLE), "Gradle build output; the next Gradle build makes it again"),
    rule("build", When::Beside(JS), "Build output; the build script makes it again"),
    rule("build", When::Beside(&["pyproject.toml", "setup.py"]), "Python build output; the next build makes it again"),
    rule("dist", When::Beside(&["package.json", "pyproject.toml", "setup.py"]), "Build output; the build script makes it again"),
    rule("out", When::Beside(JS), "Build output; the build script makes it again"),
    rule(".next", When::Always, "Next.js build output; next build makes it again"),
    rule(".nuxt", When::Always, "Nuxt build output; made again on the next build"),
    rule(".svelte-kit", When::Always, "SvelteKit build output; made again on the next build"),
    rule(".astro", When::Always, "Astro's generated types; made again on the next build"),
    rule(".turbo", When::Always, "Turborepo cache; rebuilt on the next run"),
    rule(".parcel-cache", When::Always, "Parcel bundler cache; rebuilt on the next build"),
    rule(".vite", When::Always, "Vite cache; rebuilt on the next run"),
    rule(".angular", When::Always, "Angular CLI cache; rebuilt on the next build"),
    rule(".cache", When::Beside(JS), "Tool cache (Gatsby, ESLint, Babel…); rebuilt when needed"),
    rule("Pods", When::Beside(&["Podfile"]), "CocoaPods; pod install puts them back"),
    rule(".cxx", When::Beside(GRADLE), "Native (CMake) build output of an Android app; the next build makes it again"),
    rule("DerivedData", When::Always, "Xcode build output; the next build makes it again"),
    rule("Library", When::Beside(UNITY), "Unity's imported assets; reimported when the project opens"),
    rule("Temp", When::Beside(UNITY), "Unity's temporary files"),
    rule("Logs", When::Beside(UNITY), "Unity's logs"),
    rule("obj", When::Beside(UNITY), "Unity's script build output; rebuilt when the project opens"),
    rule("bin", When::BesideExt(DOTNET), ".NET build output; dotnet build makes it again"),
    rule("obj", When::BesideExt(DOTNET), ".NET build output; dotnet build makes it again"),
    rule(".gradle", When::Always, "Gradle's project cache; rebuilt on the next build"),
    rule(".venv", When::Holds("pyvenv.cfg"), "Python virtual environment; make it again and reinstall the packages"),
    rule("venv", When::Holds("pyvenv.cfg"), "Python virtual environment; make it again and reinstall the packages"),
    rule("__pycache__", When::Always, "Compiled Python; made again when the code runs"),
    rule(".pytest_cache", When::Always, "pytest cache; rebuilt on the next run"),
    rule(".mypy_cache", When::Always, "mypy cache; rebuilt on the next run"),
    rule(".ruff_cache", When::Always, "Ruff cache; rebuilt on the next run"),
    Rule { name: "vendor", when: When::Beside(&["composer.json"]), note: "Needed to run; reinstall with composer install", needed: true },
    rule(".dart_tool", When::Always, "Dart tool cache; flutter pub get makes it again"),
    rule("coverage", When::Beside(MANIFESTS), "Test coverage report; the next test run makes it again"),
    rule(".nyc_output", When::Always, "nyc coverage data; the next test run makes it again"),
    rule("storybook-static", When::Always, "Built Storybook; build-storybook makes it again"),
    rule(".expo", When::Always, "Expo's local cache; made again on the next start"),
];

/// The rule a folder named `name` in `parent` matches.
pub fn match_rule(parent: &Path, name: &str) -> Option<&'static Rule> {
    RULES.iter().filter(|r| r.name == name).find(|r| match r.when {
        When::Always => true,
        When::Beside(files) => files.iter().any(|f| parent.join(f).exists()),
        When::BesideExt(exts) => std::fs::read_dir(parent).into_iter().flatten().flatten()
            .any(|e| e.path().extension().and_then(|x| x.to_str()).is_some_and(|x| exts.contains(&x))),
        When::Parent(p) => parent.file_name().is_some_and(|n| n == p),
        When::Holds(f) => parent.join(name).join(f).is_file(),
    })
}

/// Build output in a project, `depth` levels down at most. Hidden folders other than the known ones and
/// symlinks are skipped; nothing inside a match is looked at.
pub fn find_junk(root: &Path, depth: usize, cancel: &AtomicBool) -> Vec<(PathBuf, &'static Rule)> {
    let mut out = vec![];
    let mut stack = vec![(root.to_path_buf(), 1usize)];
    while let Some((dir, level)) = stack.pop() {
        if cancel.load(Ordering::Relaxed) { break; }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut entries: Vec<_> = rd.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink())).collect();
        entries.sort_by_key(|e| e.file_name());
        for e in entries.into_iter().rev() {
            let name = e.file_name().to_string_lossy().into_owned();
            if let Some(r) = match_rule(&dir, &name) { out.push((e.path(), r)); continue; }
            if name.starts_with('.') { continue; }
            if level < depth { stack.push((e.path(), level + 1)); }
        }
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

// ───────────────────────────── items and sizes ─────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section { Caches, Projects }

/// Something that can be cleaned: a cache or a project's build output.
#[derive(Clone, Debug)]
pub struct Item {
    pub key: String,
    pub section: Section,
    pub label: String,
    /// Shown under the label: the folder, or the project and folder.
    pub detail: String,
    pub paths: Vec<PathBuf>,
    pub note: String,
    pub wipe: Wipe,
    /// Needed to run (PHP's vendor): listed, but marked.
    pub needed: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Size { pub bytes: u64, pub used: Option<SystemTime> }

/// Bytes under `path` and the newest modification in it. Symlinks are not followed.
pub fn dir_size(path: &Path, cancel: &AtomicBool) -> Size {
    let mut size = Size::default();
    if !is_real_dir(path) { return size; }
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        if cancel.load(Ordering::Relaxed) { break; }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() { continue; }
            if t.is_dir() { stack.push(e.path()); continue; }
            if let Ok(m) = e.metadata() {
                size.bytes += m.len();
                if let Ok(t) = m.modified() { if size.used.is_none_or(|u| t > u) { size.used = Some(t); } }
            }
        }
    }
    size
}

/// "1.2GB (45%)" from `docker system df`, in bytes (Docker counts in thousands).
pub fn parse_docker_size(s: &str) -> Option<u64> {
    let s = s.split(" (").next()?.trim();
    let split = s.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
    let (num, unit) = s.split_at(split);
    let n: f64 = num.parse().ok()?;
    let mult = match unit.trim().to_ascii_lowercase().as_str() { "b" => 1e0, "kb" => 1e3, "mb" => 1e6, "gb" => 1e9, "tb" => 1e12, _ => return None };
    Some((n * mult).round() as u64)
}

/// Simulators whose runtime is gone, from `simctl list -j devices`: their folders.
pub fn unavailable_simulators(json: &str, home: &Path) -> Vec<PathBuf> {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(json) else { return vec![] };
    let Some(devices) = v.get("devices").and_then(|d| d.as_object()) else { return vec![] };
    devices.values().filter_map(|l| l.as_array()).flatten()
        .filter(|d| d.get("isAvailable").and_then(|a| a.as_bool()) == Some(false))
        .filter_map(|d| d.get("udid").and_then(|u| u.as_str()))
        .filter(|u| !u.is_empty() && !u.contains(['/', '\\', '.']))
        .map(|u| under(home, "Library/Developer/CoreSimulator/Devices").join(u)).collect()
}

/// How much cleaning `item` would free now.
pub fn measure(item: &Item, home: &Path, cancel: &AtomicBool) -> Result<Size, String> {
    match item.wipe {
        Wipe::Docker => {
            let out = run_tool("docker", &["system", "df", "--format", "{{.Reclaimable}}"], Duration::from_secs(20)).map_err(|_| "Docker isn't running".to_string())?;
            Ok(Size { bytes: out.lines().filter_map(parse_docker_size).sum(), used: None })
        }
        Wipe::Simulators => {
            let out = run_tool("xcrun", &["simctl", "list", "-j", "devices"], Duration::from_secs(20))?;
            Ok(unavailable_simulators(&out, home).iter().fold(Size::default(), |acc, p| add(acc, dir_size(p, cancel))))
        }
        _ => Ok(item.paths.iter().fold(Size::default(), |acc, p| add(acc, dir_size(p, cancel)))),
    }
}

fn add(a: Size, b: Size) -> Size { Size { bytes: a.bytes + b.bytes, used: a.used.max(b.used) } }

// ───────────────────────────── scanning ─────────────────────────────

/// The volume the home folder is on, in bytes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Disk { pub total: u64, pub free: u64 }

/// `df -Pk` output: the line's numbers before the capacity column (names and mount points may have spaces).
pub fn parse_df(out: &str) -> Option<Disk> {
    let line = out.lines().nth(1)?;
    let f: Vec<&str> = line.split_whitespace().collect();
    let cap = f.iter().position(|s| s.ends_with('%'))?;
    if cap < 3 { return None; }
    let total: u64 = f[cap - 3].parse().ok()?;
    let free: u64 = f[cap - 1].parse().ok()?;
    Some(Disk { total: total * 1024, free: free * 1024 })
}

/// "<used> <free>" in bytes, as the PowerShell line in `disk` prints it.
pub fn parse_used_free(out: &str) -> Option<Disk> {
    let mut it = out.split_whitespace().map(|s| s.parse::<u64>());
    let (used, free) = (it.next()?.ok()?, it.next()?.ok()?);
    Some(Disk { total: used + free, free })
}

pub fn disk(home: &Path) -> Option<Disk> {
    if cfg!(windows) {
        let letter = home.components().find_map(|c| match c {
            Component::Prefix(p) => match p.kind() { std::path::Prefix::Disk(d) | std::path::Prefix::VerbatimDisk(d) => Some(d as char), _ => None },
            _ => None,
        }).unwrap_or('C');
        let script = format!("$d = Get-PSDrive -Name {letter}; Write-Output \"$($d.Used) $($d.Free)\"");
        run_tool("powershell", &["-NoProfile", "-NonInteractive", "-Command", &script], Duration::from_secs(10)).ok().and_then(|s| parse_used_free(&s))
    } else {
        let home = home.to_string_lossy();
        run_tool("df", &["-Pk", &home], Duration::from_secs(10)).ok().and_then(|s| parse_df(&s))
    }
}

/// What a scan finds, as it finds it.
pub enum Event { Disk(Disk), Item(Item), Listed(Section), Size(String, Result<Size, String>) }

/// Scans in the background: the disk, the caches and each project's build output, then each one's size, a few
/// at a time. The channel closes when everything is measured or `cancel` is set.
pub fn scan(home: PathBuf, roots: Vec<(String, PathBuf)>, cancel: Arc<AtomicBool>) -> mpsc::Receiver<Event> {
    let (tx, rx) = mpsc::channel();
    let (jobs, queue) = mpsc::channel::<Item>();
    let queue = Arc::new(Mutex::new(queue));
    let workers = std::thread::available_parallelism().map_or(2, |n| n.get()).clamp(2, 4);
    for _ in 0..workers {
        let (queue, tx, cancel, home) = (queue.clone(), tx.clone(), cancel.clone(), home.clone());
        std::thread::spawn(move || loop {
            let Some(item) = queue.lock().ok().and_then(|q| q.recv().ok()) else { break };
            if cancel.load(Ordering::Relaxed) { break; }
            let size = measure(&item, &home, &cancel);
            if cancel.load(Ordering::Relaxed) || tx.send(Event::Size(item.key, size)).is_err() { break; }
        });
    }
    {
        let (tx, home) = (tx.clone(), home.clone());
        std::thread::spawn(move || { if let Some(d) = disk(&home) { let _ = tx.send(Event::Disk(d)); } });
    }
    {
        let (tx, jobs, cancel, home) = (tx.clone(), jobs.clone(), cancel.clone(), home.clone());
        std::thread::spawn(move || {
            for c in catalog(Os::current()) {
                if cancel.load(Ordering::Relaxed) { return; }
                let paths = resolve(&c.find, &home);
                let present = match c.wipe {
                    Wipe::Docker => crate::deploy::find_bin("docker").is_some(),
                    Wipe::Simulators => crate::deploy::find_bin("xcrun").is_some() && is_real_dir(&under(&home, "Library/Developer/CoreSimulator/Devices")),
                    _ => !paths.is_empty(),
                };
                if !present { continue; }
                let detail = match c.wipe {
                    Wipe::Docker => "docker system df".to_string(),
                    Wipe::Simulators => "xcrun simctl".to_string(),
                    _ => paths.iter().map(|p| tilde(p, &home)).collect::<Vec<_>>().join(", "),
                };
                let item = Item { key: format!("cache:{}", c.label), section: Section::Caches, label: c.label.into(), detail, paths, note: c.note.into(), wipe: c.wipe, needed: false };
                if tx.send(Event::Item(item.clone())).is_err() { return; }
                let _ = jobs.send(item);
            }
            let _ = tx.send(Event::Listed(Section::Caches));
        });
    }
    std::thread::spawn(move || {
        for (name, root) in roots {
            if cancel.load(Ordering::Relaxed) { return; }
            for (path, r) in find_junk(&root, 4, &cancel) {
                let rel = path.strip_prefix(&root).map(|p| p.display().to_string()).unwrap_or_else(|_| path.display().to_string());
                let item = Item { key: format!("junk:{}", path.display()), section: Section::Projects, label: r.name.into(), detail: format!("{name} · {rel}"), paths: vec![path], note: r.note.into(), wipe: Wipe::Remove, needed: r.needed };
                if tx.send(Event::Item(item.clone())).is_err() { return; }
                let _ = jobs.send(item);
            }
        }
        let _ = tx.send(Event::Listed(Section::Projects));
    });
    rx
}

/// `~/Library/Caches/pip` for a folder under home.
pub fn tilde(p: &Path, home: &Path) -> String {
    match p.strip_prefix(home) { Ok(rest) if !rest.as_os_str().is_empty() => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()), _ => p.display().to_string() }
}

// ───────────────────────────── safety ─────────────────────────────

/// Whether `path` may be deleted from, by its name alone: absolute, no `..`, deep enough, strictly inside the
/// home folder or a project, and not the home folder, a project or a folder holding either.
pub fn check_path(path: &Path, home: &Path, roots: &[PathBuf]) -> Result<(), String> {
    let shown = path.display();
    if !path.is_absolute() { return Err(format!("{shown} isn't a full path")); }
    if path.components().any(|c| matches!(c, Component::ParentDir | Component::CurDir)) { return Err(format!("{shown} has relative parts")); }
    // Depth guards paths that aren't inside a trusted root (a project, the temp folder): /tmp/metro-cache is fine.
    let inside_root = roots.iter().any(|r| path.starts_with(r) && path != r);
    if !inside_root && path.components().filter(|c| matches!(c, Component::Normal(_))).count() < 3 { return Err(format!("{shown} is too close to the top of the disk")); }
    if path == home { return Err("That is the home folder".into()); }
    if roots.iter().any(|r| r == path) { return Err(format!("{shown} is a project folder")); }
    if home.starts_with(path) || roots.iter().any(|r| r.starts_with(path)) { return Err(format!("{shown} holds the home folder or a project")); }
    if !(path.starts_with(home) || roots.iter().any(|r| path.starts_with(r))) { return Err(format!("{shown} is outside the home folder and the projects")); }
    Ok(())
}

/// `check_path`, then on disk: not a symlink, and still inside after resolving links in its parents.
pub fn check(path: &Path, home: &Path, roots: &[PathBuf]) -> Result<(), String> {
    check_path(path, home, roots)?;
    let meta = std::fs::symlink_metadata(path).map_err(|_| format!("{} is gone", path.display()))?;
    if meta.file_type().is_symlink() { return Err(format!("{} is a link", path.display())); }
    let real = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let roots: Vec<PathBuf> = roots.iter().map(|r| real(r)).collect();
    check_path(&real(path), &real(home), &roots)
}

// ───────────────────────────── cleaning ─────────────────────────────

/// What cleaning did: bytes freed, what is left, and what went wrong.
#[derive(Debug, Default)]
pub struct Cleaned { pub freed: u64, pub left: Size, pub errors: Vec<String> }

/// Cleans `item`. Every folder is checked first (see `check`); folders are emptied or deleted, or the tool's
/// own command runs.
pub fn clean(item: &Item, home: &Path, roots: &[PathBuf], volumes: bool) -> Cleaned {
    // The temp folder is a trusted root too: Metro's caches live there.
    let mut roots = roots.to_vec();
    roots.push(std::env::temp_dir());
    let roots = roots.as_slice();
    let never = AtomicBool::new(false);
    let before = measure(item, home, &never).map(|s| s.bytes).unwrap_or(0);
    let mut errors = vec![];
    let empty = |errors: &mut Vec<String>| for p in &item.paths {
        if let Err(e) = check(p, home, roots) { errors.push(e); continue; }
        if let Err(e) = empty_dir(p) { errors.push(e); }
    };
    match &item.wipe {
        Wipe::Empty => empty(&mut errors),
        Wipe::Remove => for p in &item.paths {
            match check(p, home, roots) { Ok(()) => if let Err(e) = remove_dir(p) { errors.push(e) }, Err(e) => errors.push(e) }
        },
        Wipe::Run(bin, args) => if crate::deploy::find_bin(bin).is_some() {
            if let Err(e) = run_tool(bin, args, Duration::from_secs(600)) { errors.push(e); }
        } else { empty(&mut errors) },
        Wipe::Docker => {
            let mut args = vec!["system", "prune", "-af"];
            if volumes { args.push("--volumes"); }
            if let Err(e) = run_tool("docker", &args, Duration::from_secs(1800)) { errors.push(e); }
        }
        Wipe::Simulators => if let Err(e) = run_tool("xcrun", &["simctl", "delete", "unavailable"], Duration::from_secs(600)) { errors.push(e); },
    }
    let left = measure(item, home, &never).unwrap_or_default();
    Cleaned { freed: before.saturating_sub(left.bytes), left, errors }
}

/// Deletes what is inside `dir`, keeping `dir`. Links inside are removed, never followed.
fn empty_dir(dir: &Path) -> Result<(), String> {
    let rd = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let mut first = None;
    for e in rd.flatten() {
        let p = e.path();
        let r = match e.file_type() { Ok(t) if t.is_dir() => remove_dir(&p), _ => std::fs::remove_file(&p).map_err(|e| format!("{}: {e}", p.display())) };
        if let Err(e) = r { first.get_or_insert(e); }
    }
    first.map_or(Ok(()), Err)
}

/// `remove_dir_all`, once more after making the tree writable (Go's module cache is read-only).
fn remove_dir(p: &Path) -> Result<(), String> {
    if std::fs::remove_dir_all(p).is_ok() || !p.exists() { return Ok(()); }
    make_writable(p);
    std::fs::remove_dir_all(p).map_err(|e| format!("{}: {e}", p.display()))
}

fn make_writable(root: &Path) {
    let mut stack = vec![root.to_path_buf()];
    while let Some(p) = stack.pop() {
        let Ok(m) = std::fs::symlink_metadata(&p) else { continue };
        if m.file_type().is_symlink() { continue; }
        let mut perm = m.permissions();
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt as _; if m.is_dir() { perm.set_mode(perm.mode() | 0o700); } else { perm.set_mode(perm.mode() | 0o200); } }
        #[cfg(not(unix))] { #[allow(clippy::permissions_set_readonly_false)] perm.set_readonly(false); }
        let _ = std::fs::set_permissions(&p, perm);
        if m.is_dir() { stack.extend(std::fs::read_dir(&p).into_iter().flatten().flatten().map(|e| e.path())); }
    }
}

// ───────────────────────────── tools ─────────────────────────────

/// Runs a command-line tool (found the way `deploy::find_bin` finds it) and returns what it printed, stopping it
/// after `timeout`.
pub fn run_tool(bin: &str, args: &[&str], timeout: Duration) -> Result<String, String> {
    let exe = crate::deploy::find_bin(bin).ok_or_else(|| format!("{bin} isn't installed"))?;
    let mut cmd = Command::new(exe);
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)] { use std::os::unix::process::CommandExt as _; cmd.process_group(0); }
    #[cfg(windows)] { use std::os::windows::process::CommandExt as _; cmd.creation_flags(0x0800_0000); }
    let mut child = cmd.spawn().map_err(|e| format!("Couldn't start {bin}: {e}"))?;
    let read = |pipe: Option<Box<dyn std::io::Read + Send>>| std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(mut p) = pipe { let _ = p.read_to_string(&mut s); }
        s
    });
    let out = read(child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let err = read(child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                #[cfg(unix)] { let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", child.id())]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
                #[cfg(windows)] { let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
                let _ = child.kill(); let _ = child.wait();
                return Err(format!("{bin} took too long and was stopped"));
            }
        }
    };
    let (out, err) = (out.join().unwrap_or_default(), err.join().unwrap_or_default());
    if status.success() { Ok(out) } else {
        let msg = err.lines().chain(out.lines()).map(str::trim).find(|l| !l.is_empty()).unwrap_or("failed").to_string();
        Err(format!("{bin}: {msg}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    struct Tmp(PathBuf);
    impl Tmp {
        fn new(tag: &str) -> Self {
            let p = std::env::temp_dir().join(format!("parcel-cleanup-{tag}-{}-{}", std::process::id(), uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&p).unwrap();
            Tmp(std::fs::canonicalize(&p).unwrap())
        }
        fn dir(&self, rel: &str) -> PathBuf { let p = under(&self.0, rel); std::fs::create_dir_all(&p).unwrap(); p }
        fn file(&self, rel: &str, bytes: usize) -> PathBuf { let p = under(&self.0, rel); std::fs::create_dir_all(p.parent().unwrap()).unwrap(); std::fs::write(&p, vec![b'x'; bytes]).unwrap(); p }
    }
    impl Drop for Tmp { fn drop(&mut self) { make_writable(&self.0); let _ = std::fs::remove_dir_all(&self.0); } }

    fn found(root: &Path) -> Vec<String> {
        find_junk(root, 4, &AtomicBool::new(false)).iter().map(|(p, _)| p.strip_prefix(root).unwrap().to_string_lossy().replace('\\', "/")).collect()
    }

    #[test]
    fn catalog_labels_are_unique_on_every_os() {
        for os in [Os::Mac, Os::Linux, Os::Windows] {
            let c = catalog(os);
            let mut seen = HashSet::new();
            for e in &c { assert!(seen.insert(e.label), "{os:?}: {} twice", e.label); }
            assert!(c.iter().all(|e| !e.note.is_empty()));
            assert!(c.iter().all(|e| !e.find.is_empty() || matches!(e.wipe, Wipe::Docker | Wipe::Simulators)), "{os:?}: a cache with no folder");
        }
        assert!(catalog(Os::Mac).iter().any(|e| e.label == "Xcode DerivedData"));
        assert!(!catalog(Os::Windows).iter().any(|e| e.label.starts_with("Xcode") || e.label == "JetBrains caches"));
    }

    #[test]
    fn finds_project_junk_by_its_rule() {
        let t = Tmp::new("junk");
        t.file("web/package.json", 2);
        t.file("web/node_modules/a/index.js", 10);
        t.file("web/node_modules/b/node_modules/c.js", 10);
        t.dir("web/dist");
        t.file("rust/Cargo.toml", 2);
        t.dir("rust/target/release");
        t.dir("notes/target");
        t.dir("game/ProjectSettings");
        t.dir("game/Library");
        t.dir("game/Temp");
        t.dir("plain/Library");
        t.dir("app/.hidden/node_modules");
        t.dir("app/.next");
        t.file("py/.venv/pyvenv.cfg", 1);
        t.dir("py/venv");
        t.dir("a/b/c/node_modules");
        t.dir("a/b/c/d/node_modules");
        let got = found(&t.0);
        for want in ["web/node_modules", "web/dist", "rust/target", "game/Library", "game/Temp", "app/.next", "py/.venv", "a/b/c/node_modules"] {
            assert!(got.contains(&want.to_string()), "{want} missing from {got:?}");
        }
        for not in ["notes/target", "plain/Library", "app/.hidden/node_modules", "web/node_modules/b/node_modules", "py/venv", "a/b/c/d/node_modules"] {
            assert!(!got.contains(&not.to_string()), "{not} shouldn't be in {got:?}");
        }
        let rule = find_junk(&t.0, 4, &AtomicBool::new(false)).into_iter().find(|(p, _)| p.ends_with("rust/target")).unwrap().1;
        assert!(rule.note.contains("cargo build"));
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_are_skipped() {
        let t = Tmp::new("links");
        let outside = t.dir("outside/node_modules");
        t.dir("proj");
        std::os::unix::fs::symlink(&outside, t.0.join("proj/node_modules")).unwrap();
        std::os::unix::fs::symlink(t.0.join("outside"), t.0.join("proj/linked")).unwrap();
        let got = found(&t.0.join("proj"));
        assert!(got.is_empty(), "{got:?}");
        assert!(check(&t.0.join("proj/node_modules"), &t.0, &[t.0.join("proj")]).is_err());
    }

    #[test]
    fn safety_rules() {
        let home = if cfg!(windows) { PathBuf::from(r"C:\Users\me") } else { PathBuf::from("/Users/me") };
        let h = |rel: &str| under(&home, rel);
        let project = h("dev/app");
        let roots = vec![project.clone()];
        assert!(check_path(&home, &home, &roots).is_err());
        assert!(check_path(&project, &home, &roots).is_err());
        assert!(check_path(&h("dev"), &home, &roots).is_err(), "holds a project");
        assert!(check_path(home.parent().unwrap(), &home, &roots).is_err());
        let outside = if cfg!(windows) { PathBuf::from(r"C:\Windows\Temp\x") } else { PathBuf::from("/var/tmp/x/y") };
        assert!(check_path(&outside, &home, &roots).is_err(), "outside home");
        let short = if cfg!(windows) { PathBuf::from(r"C:\x\y") } else { PathBuf::from("/x/y") };
        assert!(check_path(&short, &home, &[]).is_err(), "too short");
        assert!(check_path(&h("dev/app/../app/node_modules"), &home, &roots).is_err());
        assert!(check_path(Path::new("relative/a/b"), &home, &roots).is_err());
        assert!(check_path(&h("dev/app/node_modules"), &home, &roots).is_ok());
        assert!(check_path(&h("dev/app/web/.next"), &home, &roots).is_ok());
        assert!(check_path(&h(".cargo/registry"), &home, &roots).is_ok());
        // A project outside the home folder: its build output, not its neighbours.
        let ext = if cfg!(windows) { PathBuf::from(r"D:\work\app") } else { PathBuf::from("/Volumes/work/app") };
        assert!(check_path(&ext.join("target"), &home, &[ext.clone()]).is_ok());
        assert!(check_path(&ext.parent().unwrap().join("other/target"), &home, &[ext.clone()]).is_err());
        // The temp folder as a trusted root (Metro's caches): shallow paths inside it pass, the root itself doesn't.
        let temp = if cfg!(windows) { PathBuf::from(r"C:\Temp") } else { PathBuf::from("/tmp") };
        assert!(check_path(&temp.join("metro-cache"), &home, &[temp.clone()]).is_ok());
        assert!(check_path(&temp, &home, &[temp.clone()]).is_err());
    }

    #[test]
    fn cleaning_removes_and_empties() {
        let t = Tmp::new("clean");
        let home = t.0.clone();
        let root = t.dir("dev/app");
        t.file("dev/app/node_modules/a/b.js", 1000);
        let junk = Item { key: "j".into(), section: Section::Projects, label: "node_modules".into(), detail: String::new(), paths: vec![root.join("node_modules")], note: String::new(), wipe: Wipe::Remove, needed: false };
        let r = clean(&junk, &home, &[root.clone()], false);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!((r.freed, r.left.bytes), (1000, 0));
        assert!(!root.join("node_modules").exists());

        let reg = t.dir(".cargo/registry");
        t.file(".cargo/registry/cache/x.crate", 500);
        let ro = t.dir(".cargo/registry/src/ro");
        t.file(".cargo/registry/src/ro/f", 10);
        #[cfg(unix)] { use std::os::unix::fs::PermissionsExt as _; std::fs::set_permissions(&ro, std::fs::Permissions::from_mode(0o555)).unwrap(); }
        let cache = Item { key: "c".into(), section: Section::Caches, label: "Cargo".into(), detail: String::new(), paths: vec![reg.clone()], note: String::new(), wipe: Wipe::Empty, needed: false };
        let r = clean(&cache, &home, &[root.clone()], false);
        assert!(r.errors.is_empty(), "{:?}", r.errors);
        assert_eq!(r.freed, 510);
        assert!(reg.is_dir() && std::fs::read_dir(&reg).unwrap().next().is_none(), "emptied, kept");

        // The project folder itself is refused, and nothing in it goes.
        t.file("dev/app/src/main.rs", 5);
        let bad = Item { paths: vec![root.clone()], ..junk };
        let r = clean(&bad, &home, &[root.clone()], false);
        assert!(!r.errors.is_empty());
        assert!(root.join("src/main.rs").exists());
    }

    #[test]
    fn sizes_and_parsing() {
        let t = Tmp::new("size");
        t.file("a/one", 1024);
        t.file("a/b/two", 2048);
        let s = dir_size(&t.0.join("a"), &AtomicBool::new(false));
        assert_eq!(s.bytes, 3072);
        assert!(s.used.is_some());
        assert_eq!(crate::transfer::human_size(s.bytes), "3.0 KB");
        assert_eq!(crate::transfer::human_size(5 * 1024 * 1024 * 1024 + 512 * 1024 * 1024), "5.5 GB");
        assert_eq!(crate::transfer::human_size(0), "0 B");

        assert_eq!(parse_docker_size("1.234GB (45%)"), Some(1_234_000_000));
        assert_eq!(parse_docker_size("0B (0%)"), Some(0));
        assert_eq!(parse_docker_size("512.5kB"), Some(512_500));
        assert_eq!(parse_docker_size("n/a"), None);

        let df = "Filesystem 1024-blocks Used Available Capacity Mounted on\n/dev/disk3s5 971350180 800000000 171350180 83% /System/Volumes/Data\n";
        assert_eq!(parse_df(df), Some(Disk { total: 971350180 * 1024, free: 171350180 * 1024 }));
        let spaced = "Filesystem 1024-blocks Used Available Capacity Mounted on\nmap auto home 100 40 60 40% /Volumes/My Disk\n";
        assert_eq!(parse_df(spaced), Some(Disk { total: 100 * 1024, free: 60 * 1024 }));
        assert_eq!(parse_used_free("300 700\r\n"), Some(Disk { total: 1000, free: 700 }));

        let json = r#"{"devices":{"com.apple.CoreSimulator.SimRuntime.iOS-16-0":[{"udid":"AAA-1","isAvailable":false},{"udid":"BBB","isAvailable":true}],"x":[{"udid":"../evil","isAvailable":false}]}}"#;
        let sims = unavailable_simulators(json, Path::new("/Users/me"));
        assert_eq!(sims, vec![under(Path::new("/Users/me"), "Library/Developer/CoreSimulator/Devices/AAA-1")]);
    }
}
