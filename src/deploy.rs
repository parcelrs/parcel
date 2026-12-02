//! Deploy targets found in a project (Cloudflare Wrangler, Vercel, Netlify, Firebase, Fly.io, Render,
//! Railway, Heroku, Supabase, Convex, Docker Compose) and its build/dev tools (Cargo, package.json with Expo / Tauri / Electron / Prisma, Laravel,
//! CodeIgniter, Symfony, WordPress, PHP, Python, Go, Xcode, Flutter, Rails, .NET, Maven, Gradle, Elixir, Deno,
//! Docker, Scripts; Prisma and Drizzle join the package.json target).
use serde_json::Value;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Wrangler,
    WranglerPages,
    Vercel,
    Netlify,
    Firebase,
    Fly,
    Render,
    Compose,
    Laravel,
    Php,
    Cargo,
    Node,
    Python,
    Go,
    Xcode,
    Scripts,
    WordPress,
    CodeIgniter,
    Symfony,
    Rails,
    DotNet,
    Maven,
    Gradle,
    Elixir,
    Deno,
    Flutter,
    Docker,
    Supabase,
    Railway,
    Heroku,
    Convex,
    Unity,
    Godot,
    Unreal,
}

impl Kind {
    pub fn label(self) -> &'static str {
        match self {
            Kind::Wrangler => "Cloudflare Workers",
            Kind::WranglerPages => "Cloudflare Pages",
            Kind::Vercel => "Vercel",
            Kind::Netlify => "Netlify",
            Kind::Firebase => "Firebase",
            Kind::Fly => "Fly.io",
            Kind::Render => "Render",
            Kind::Compose => "Docker Compose",
            Kind::Laravel => "Laravel",
            Kind::Php => "PHP",
            Kind::Cargo => "Cargo",
            Kind::Node => "package.json",
            Kind::Python => "Python",
            Kind::Go => "Go",
            Kind::Xcode => "Xcode",
            Kind::Scripts => "Scripts",
            Kind::WordPress => "WordPress",
            Kind::CodeIgniter => "CodeIgniter",
            Kind::Symfony => "Symfony",
            Kind::Rails => "Rails",
            Kind::DotNet => ".NET",
            Kind::Maven => "Maven",
            Kind::Gradle => "Gradle",
            Kind::Elixir => "Elixir",
            Kind::Deno => "Deno",
            Kind::Flutter => "Flutter",
            Kind::Docker => "Docker",
            Kind::Supabase => "Supabase",
            Kind::Railway => "Railway",
            Kind::Heroku => "Heroku",
            Kind::Convex => "Convex",
            Kind::Unity => "Unity",
            Kind::Godot => "Godot",
            Kind::Unreal => "Unreal Engine",
        }
    }

    /// True for deployment/hosting platforms, false for local build/runtime toolchains.
    pub fn is_platform(self) -> bool {
        matches!(
            self,
            Kind::Wrangler
                | Kind::WranglerPages
                | Kind::Vercel
                | Kind::Netlify
                | Kind::Firebase
                | Kind::Fly
                | Kind::Render
                | Kind::Compose
                | Kind::Supabase
                | Kind::Railway
                | Kind::Heroku
                | Kind::Convex
        )
    }

    /// The kind's logo in the bundled Symbol Icons theme (`icons/files/<name>.svg`). None for Node and Scripts,
    /// whose logo is the folder's framework (`stack::detect`), and for platforms the theme has no logo for.
    pub fn logo(self) -> Option<&'static str> {
        use Kind::*;
        Some(match self {
            Wrangler | WranglerPages => "cloudflare-workers", Vercel => "vercel", Netlify => "netlify", Firebase => "firebase",
            Compose | Docker => "docker", Cargo => "rust", Laravel => "laravel", Python => "python", Go => "go", Xcode => "swift",
            // No WordPress, CodeIgniter or Symfony logo in the theme: they are PHP.
            Php | WordPress | CodeIgniter | Symfony => "php",
            Rails => "ruby", DotNet => "csharp", Maven => "java", Gradle => "gradle", Elixir => "elixir", Deno => "deno", Flutter => "flutter", Supabase => "supabase",
            // Game engines and these two platforms: logos added to the bundle (assets/symbols/ADDED-ICONS.md).
            Fly => "fly", Render => "render", Unity => "unity", Godot => "godot", Unreal => "unreal",
            // No logo in the theme: the icon below.
            Node | Scripts | Railway | Heroku | Convex => return None,
        })
    }

    /// Lucide icon to draw when there is no logo: "cloud", "triangle", "hexagon", "flame", "plane", "box",
    /// "container", "smartphone", "square-terminal", "gamepad" (game engines) or "hammer" (toolchains).
    pub fn icon_hint(self) -> &'static str {
        use Kind::*;
        match self {
            Wrangler | WranglerPages | Supabase | Railway | Heroku | Convex => "cloud", Vercel => "triangle", Netlify => "hexagon", Firebase => "flame", Fly => "plane", Render => "box",
            Compose | Docker => "container", Xcode | Flutter => "smartphone", Scripts => "square-terminal",
            Unity | Godot | Unreal => "gamepad",
            Cargo | Node | Laravel | Php | Python | Go | WordPress | CodeIgniter | Symfony | Rails | DotNet | Maven | Gradle | Elixir | Deno => "hammer",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Command {
    pub label: String,
    pub command: String,
    pub production: bool,
    pub primary: bool,
}

#[derive(Clone, Debug)]
pub struct Target {
    pub id: String,
    pub kind: Kind,
    pub stack: Option<crate::stack::Stack>,
    pub name: String,
    /// Folder the commands run in.
    pub dir: PathBuf,
    pub file: PathBuf,
    pub details: Vec<(String, String)>,
    pub environments: Vec<String>,
    pub commands: Vec<Command>,
    pub dashboard: Option<String>,
}

/// The target's commands for one of its environments: Wrangler `--env`, Firebase `--project`,
/// Netlify `--context`, Vercel production `--prod`. Deploys to an environment named like production
/// count as production (they ask before running). `None` keeps the default environment.
pub fn with_env(t: &Target, env: Option<&str>) -> Target {
    let Some(env) = env.filter(|e| t.environments.iter().any(|x| x == e)) else { return t.clone() };
    let prod = env.contains("prod");
    let mut out = t.clone();
    let flag = match t.kind {
        Kind::Wrangler => Some(format!("--env {env}")),
        Kind::Firebase => Some(format!("--project {env}")),
        // Netlify's own contexts by name; any other [context.x] in netlify.toml is a branch.
        Kind::Netlify if matches!(env, "production" | "deploy-preview" | "branch-deploy" | "dev") => Some(format!("--context {env}")),
        Kind::Netlify => Some(format!("--context branch:{env}")),
        _ => None,
    };
    out.commands = t.commands.iter().filter_map(|c| {
        let mut c = c.clone();
        match t.kind {
            // Vercel has a button per environment already: the chosen one becomes the main one.
            Kind::Vercel => { if c.label.starts_with("Deploy ") { c.primary = c.label.to_lowercase().ends_with(env); } }
            _ => {
                if c.command.contains(" --env ") { return None; } // per-environment buttons give way to the picker
                // D1 migrations follow the environment too: its database binding can differ per --env.
                // (`netlify status` takes no --context.)
                let applies = ["deploy", "dev", "tail", "logs", "emulators", "deployments", "d1 migrations"].iter().any(|w| c.command.contains(w));
                if let (true, Some(f)) = (applies, &flag) {
                    c.command = format!("{} {f}", c.command);
                    // Netlify's --prod publishes to production whatever --context builds with, so it keeps asking.
                    if c.command.contains("deploy") && !c.command.contains("deployments") { c.production = prod || c.command.contains("--prod"); }
                }
            }
        }
        Some(c)
    }).collect();
    out
}

fn cmd(label: &str, command: impl Into<String>, production: bool, primary: bool) -> Command {
    Command { label: label.into(), command: command.into(), production, primary }
}

const SKIP: &[&str] = &[
    "node_modules", ".git", "target", "vendor", "dist", "build", ".next", ".wrangler", ".vercel",
    ".netlify", ".cache", "scripts", "assets", "docs", "tests", "public", "storage", "backups",
    "migrations", "uploads", "wp-admin", "wp-includes",
];

/// Scans the project and up to two folder levels below it (monorepos: apps/*, workers/*, packages/*).
pub fn detect(root: &Path) -> Vec<Target> {
    let mut out = vec![];
    let mut dirs = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = dirs.pop() {
        detect_dir(root, &dir, &mut out);
        // Three levels: monorepos like apps/web/site or services/api/worker are found too.
        if depth >= 3 {
            continue;
        }
        let skip = skipped_children(&dir);
        if let Ok(rd) = std::fs::read_dir(&dir) {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                // Unity's Library/Temp/Logs hold thousands of generated folders: not worth walking.
                let unity_junk = matches!(name.as_str(), "Library" | "Temp" | "Logs" | "obj" | "UserSettings") && dir.join("ProjectSettings/ProjectVersion.txt").is_file();
                if e.file_type().map(|t| t.is_dir()).unwrap_or(false)
                    && !name.starts_with('.') && !unity_junk
                    && !name.ends_with(".xcodeproj")
                    && !name.ends_with(".xcworkspace")
                    && !SKIP.contains(&name.as_str())
                    && !skip(&name)
                {
                    dirs.push((e.path(), depth + 1));
                }
            }
        }
    }
    out.sort_by(|a, b| a.dir.cmp(&b.dir).then_with(|| b.kind.is_platform().cmp(&a.kind.is_platform())).then(a.name.cmp(&b.name)));
    out
}

/// Subfolders of `dir` that are part of the app in `dir` rather than apps of their own: the native shells of
/// Flutter (android, ios, macos…), Capacitor (ios, android) and Expo / React Native (android) projects, which
/// their own commands open; Tauri's src-tauri; the stock plugins and themes WordPress ships; an SVN plugin's
/// tags/ and branches/ copies of trunk/.
fn skipped_children(dir: &Path) -> impl Fn(&str) -> bool {
    let has = |f: &str| dir.join(f).exists();
    let pkg = std::fs::read_to_string(dir.join("package.json")).unwrap_or_default();
    let flutter = is_flutter(dir);
    let capacitor = pkg.contains("\"@capacitor/") || ["capacitor.config.ts", "capacitor.config.json", "capacitor.config.js"].iter().any(|f| has(f));
    let node = !pkg.is_empty();
    let tauri = has("src-tauri/tauri.conf.json") || has("src-tauri/tauri.conf.json5") || has("src-tauri/Tauri.toml");
    let svn = has("trunk");
    // Supabase's and Convex's own folders (migrations, edge functions, backend functions): their CLIs deploy them.
    let supabase = has("supabase/config.toml");
    let convex = has("convex.json") || has("convex/_generated");
    let wp_stock = matches!(dir.file_name().and_then(|n| n.to_str()), Some("plugins" | "themes"))
        && dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "wp-content");
    move |name: &str| {
        (flutter && matches!(name, "android" | "ios" | "macos" | "linux" | "windows" | "web"))
            || (capacitor && matches!(name, "ios" | "android"))
            || (node && name == "android")
            || (tauri && name == "src-tauri")
            || (svn && matches!(name, "tags" | "branches"))
            || (supabase && name == "supabase") || (convex && name == "convex")
            || (wp_stock && (matches!(name, "akismet" | "hello-dolly" | "sodium_compat") || name.starts_with("twenty")))
    }
}

/// Whether a command-line tool is installed: on PATH, or in the folders a macOS app started from the Dock
/// doesn't have on its PATH but the terminal does (Homebrew, ~/.local/bin, Composer's global bin).
fn on_path(bin: &str) -> bool { find_bin(bin).is_some() }

/// Where a command-line tool is (see `on_path`), for running it from an app started from the Dock.
pub(crate) fn find_bin(bin: &str) -> Option<PathBuf> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        dirs.extend([home.join(".local/bin"), home.join(".composer/vendor/bin"), home.join(".config/composer/vendor/bin")]);
    }
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    let exts: &[&str] = if cfg!(windows) { &[".exe", ".cmd", ".bat", ""] } else { &[""] };
    dirs.iter().flat_map(|d| exts.iter().map(move |e| d.join(format!("{bin}{e}")))).find(|p| p.is_file())
}

/// The first `limit` bytes of a file as text (headers of PHP and CSS files), lossily decoded.
fn head(path: &Path, limit: u64) -> String {
    use std::io::Read;
    let mut buf = Vec::new();
    if let Ok(f) = std::fs::File::open(path) { let _ = f.take(limit).read_to_end(&mut buf); }
    String::from_utf8_lossy(&buf).into_owned()
}

/// Files in `dir` (not below it) with extension `ext`, sorted, at most `limit`.
fn files_with_ext(dir: &Path, ext: &str, limit: usize) -> Vec<PathBuf> {
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().and_then(|x| x.to_str()) == Some(ext)).collect();
    files.sort();
    files.truncate(limit);
    files
}

fn dir_name(dir: &Path, fallback: &str) -> String {
    dir.file_name().and_then(|n| n.to_str()).unwrap_or(fallback).to_string()
}

fn rel(root: &Path, dir: &Path) -> String {
    let r = dir.strip_prefix(root).unwrap_or(dir).display().to_string();
    if r.is_empty() { ".".into() } else { r }
}

fn read_toml(path: &Path) -> Option<Value> {
    let raw = std::fs::read_to_string(path).ok()?;
    let v: toml::Value = toml::from_str(&raw).ok()?;
    serde_json::to_value(v).ok()
}

fn read_jsonc(path: &Path) -> Option<Value> {
    serde_json::from_str(&crate::config::strip_jsonc(&std::fs::read_to_string(path).ok()?)).ok()
}

fn names(v: &Value, key: &str, field: &str) -> Vec<String> {
    v[key].as_array().into_iter().flatten().filter_map(|x| x[field].as_str().map(String::from)).collect()
}

/// Deletes folders from the terminal. Windows' default shell is cmd.exe (COMSPEC), which has no Remove-Item:
/// PowerShell is called explicitly, with nothing in the line that either shell would expand.
fn remove_dirs(dirs: &[&str]) -> String {
    if cfg!(windows) {
        let list: Vec<String> = dirs.iter().map(|d| format!("'{d}'")).collect();
        format!("powershell -NoProfile -Command \"Remove-Item -Recurse -Force -LiteralPath {}\"", list.join(","))
    } else { format!("rm -rf {}", dirs.join(" ")) }
}

/// Opens a URL in the default browser from the terminal (`explorer` works from cmd.exe and PowerShell alike).
fn open_url(url: &str) -> String {
    if cfg!(target_os = "macos") { format!("open {url}") } else if cfg!(windows) { format!("explorer {url}") } else { format!("xdg-open {url}") }
}

/// Whether `package` is a dependency of the package.json in `dir` or one above it up to `root` (workspaces).
fn has_npm_dep(root: &Path, dir: &Path, package: &str) -> bool {
    std::iter::successors(Some(dir), |d| if *d == root { None } else { d.parent() })
        .filter_map(|d| read_jsonc(&d.join("package.json")))
        .any(|v| ["dependencies", "devDependencies"].iter().any(|k| v[k].get(package).is_some()))
}

/// How to run an npm-distributed CLI (`bin` from `package`) in `dir`: the project's own copy through its package
/// manager when it depends on it, else a global install, else a one-off `npx --yes` (plain `npx` stops to ask
/// before installing, and `npx firebase` would pick the SDK package, which has no CLI).
fn npm_tool(root: &Path, dir: &Path, bin: &str, package: &str) -> String {
    if has_npm_dep(root, dir, package) {
        return match detect_pm(root, dir) { "pnpm" => format!("pnpm exec {bin}"), "bun" => format!("bunx {bin}"), "yarn" => format!("yarn {bin}"), _ => format!("npx {bin}") };
    }
    if on_path(bin) { bin.to_string() } else { format!("npx --yes {package}") }
}

/// `<pm> install && ` when `dir` has a package.json but no node_modules yet: for tools that load the project's
/// own modules (Wrangler bundles them, Netlify builds before deploying, Prisma/Drizzle/Convex are dependencies),
/// so a fresh checkout doesn't fail or run a fetched copy of another version.
fn install_first(root: &Path, dir: &Path) -> String {
    if dir.join("package.json").exists() && !dir.join("node_modules").is_dir() { format!("{} install && ", detect_pm(root, dir)) } else { String::new() }
}

/// Walks from `dir` up to `root` to detect the active Node package manager (`pnpm`, `yarn`, `bun`, or `npm`):
/// the `packageManager` field of a package.json first (Corepack's, what the project asks for), then lockfiles.
fn detect_pm(root: &Path, dir: &Path) -> &'static str {
    let up = || std::iter::successors(Some(dir), |d| if *d == root { None } else { d.parent() });
    for d in up() {
        let Some(v) = read_jsonc(&d.join("package.json")) else { continue };
        if let Some(pm) = v["packageManager"].as_str().and_then(|s| s.split('@').next()) {
            if let Some(pm) = ["pnpm", "yarn", "bun", "npm"].into_iter().find(|p| *p == pm) { return pm; }
        }
    }
    for d in up() {
        if d.join("pnpm-lock.yaml").exists() || d.join("pnpm-workspace.yaml").exists() {
            return "pnpm";
        }
        if d.join("bun.lockb").exists() || d.join("bun.lock").exists() {
            return "bun";
        }
        if d.join("yarn.lock").exists() {
            return "yarn";
        }
        if d.join("package-lock.json").exists() {
            return "npm";
        }
    }
    "npm"
}

/// package.json scripts that aren't buttons: npm's lifecycle hooks (`prebuild` before `build`, `postinstall`,
/// `prepare`…), which run on their own, and `eject`, which can't be undone.
fn is_lifecycle_script(k: &str, scripts: &[(String, String)]) -> bool {
    const HOOKED: &[&str] = &["install", "uninstall", "publish", "pack", "version", "test", "start", "stop", "restart", "shrinkwrap"];
    let hook_of = |rest: &str| HOOKED.contains(&rest) || scripts.iter().any(|(s, _)| s == rest);
    matches!(k, "prepare" | "prepublish" | "prepublishOnly" | "vscode:prepublish" | "eject")
        || k.strip_prefix("pre").is_some_and(hook_of)
        || k.strip_prefix("post").is_some_and(hook_of)
}

/// Scripts that publish or change something shared (a store release, a registry, a production database):
/// deploy*, release*, publish*, *:reset, db:push, prisma / migrate deploys. Staging, checks and dry runs don't.
fn is_production_script(k: &str) -> bool {
    let k = k.to_lowercase();
    if k.contains("staging") || k.contains("check") || k.contains("dry") { return false; }
    k.starts_with("deploy") || k.starts_with("release") || k.starts_with("publish") || k.ends_with(":reset") || k == "db:push"
        || k == "prisma:deploy" || (k.contains("migrate") && k.contains("deploy"))
}

/// `php -l` over the folder's PHP files, leaving out Composer's vendor/ and the `skip` folders.
fn php_lint(skip: &[&str]) -> String {
    if cfg!(windows) {
        let skip: String = std::iter::once("vendor").chain(skip.iter().copied()).map(|d| format!(" -and $_.FullName -notmatch '\\\\{d}\\\\'")).collect();
        let script = format!("Get-ChildItem -Recurse -Filter *.php | Where-Object {{ $true{skip} }} | ForEach-Object {{ php -l $_.FullName }}");
        // Encoded, so `$_` survives whichever shell (cmd.exe or PowerShell) the terminal starts.
        use base64::Engine;
        let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
        format!("powershell -NoProfile -EncodedCommand {}", base64::engine::general_purpose::STANDARD.encode(utf16))
    } else {
        let skip: String = std::iter::once("vendor").chain(skip.iter().copied()).map(|d| format!(" -not -path './{d}/*'")).collect();
        format!("find . -name '*.php'{skip} -print0 | xargs -0 -n1 php -l")
    }
}

/// composer.json scripts (no pre-/post- hooks) as buttons, then Install.
fn composer_commands(dir: &Path, v: &Value) -> Vec<Command> {
    if !dir.join("composer.json").exists() { return vec![]; }
    let mut out: Vec<Command> = v["scripts"].as_object().into_iter().flat_map(|m| m.keys())
        .filter(|k| !k.starts_with("post-") && !k.starts_with("pre-")).take(12)
        .map(|k| cmd(&humanize(k), format!("composer run-script {k}"), false, false)).collect();
    out.push(cmd("Install", "composer install", false, false));
    out
}

/// Whether a Go file in `dir` (tests aside) is `package main`.
fn has_go_main(dir: &Path) -> bool {
    files_with_ext(dir, "go", 200).iter().filter(|f| !f.to_string_lossy().ends_with("_test.go"))
        .any(|f| head(f, 16 * 1024).lines().any(|l| l.trim() == "package main"))
}

fn is_flutter(dir: &Path) -> bool {
    std::fs::read_to_string(dir.join("pubspec.yaml")).is_ok_and(|t| t.contains("sdk: flutter") || t.lines().any(|l| l.trim_end() == "flutter:"))
}

/// A WordPress plugin or theme in `dir`: a top-level PHP file whose header has `Plugin Name:`, or a style.css
/// with `Theme Name:`. Returns (plugin?, name, version, header file).
fn wp_header(dir: &Path) -> Option<(bool, String, Option<String>, PathBuf)> {
    let field = |text: &str, key: &str| text.lines().find_map(|l| l.split_once(key).map(|(_, v)| v.trim().trim_end_matches("*/").trim().to_string())).filter(|v| !v.is_empty());
    for f in files_with_ext(dir, "php", 40) {
        let text = head(&f, 8 * 1024);
        if let Some(name) = field(&text, "Plugin Name:") { return Some((true, name, field(&text, "Version:"), f)); }
    }
    let css = dir.join("style.css");
    let text = head(&css, 8 * 1024);
    field(&text, "Theme Name:").map(|name| (false, name, field(&text, "Version:"), css))
}

fn script_rank(k: &str) -> usize {
    let k = k.to_lowercase();
    if k == "dev" || k == "start" || k == "serve" || k == "run" { 0 }
    else if k == "setup" || k == "install" || k == "bootstrap" || k == "init" { 1 }
    else if k.starts_with("dev:") || k.starts_with("start:") { 1 }
    else if k == "build" { 2 }
    else if k.starts_with("build:") { 3 }
    else if k == "preview" { 4 }
    else if k == "deploy" || k.starts_with("deploy:") { 5 }
    else if k == "migrate" || k.starts_with("migrate:") || k.starts_with("db:") { 6 }
    else if k.starts_with("sync:") { 7 }
    else if k == "test" || k.starts_with("test:") { 8 }
    else if k == "typecheck" || k.starts_with("typecheck:") || k == "check" { 9 }
    else if k == "lint" || k.starts_with("lint:") || k == "format" { 10 }
    else { 50 }
}

/// Whether a found command starts or builds something (start.sh, bin/dev, make, a Procfile process…), as
/// opposed to a one-off maintenance script. A subfolder needs one of these to count as an app.
fn is_launcher(file: &Path, command: &str) -> bool {
    let name = file.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
    if matches!(name.as_str(), "makefile" | "gnumakefile" | "justfile" | ".justfile" | "procfile" | "taskfile.yml" | "taskfile.yaml" | "deno.json" | "deno.jsonc") { return true; }
    let stem = file.file_stem().and_then(|n| n.to_str()).unwrap_or_default().to_lowercase();
    let _ = command;
    ["start", "dev", "run", "serve", "server", "setup", "install", "build", "deploy", "release", "bundle", "up"].iter().any(|w| stem == *w || stem.starts_with(&format!("{w}-")) || stem.starts_with(&format!("{w}_")))
        && !provisions_server(file)
}

/// Whether a script sets up a server rather than this machine (apt-get, systemctl, useradd, writes under
/// /etc/): install-asterisk.sh in a backend's deploy/ folder is meant to be copied there, not run here.
/// Reads at most 64 KB; unreadable or non-UTF-8 files don't match.
fn provisions_server(file: &Path) -> bool {
    use std::io::Read;
    let mut buf = Vec::new();
    let Ok(f) = std::fs::File::open(file) else { return false };
    if f.take(64 * 1024).read_to_end(&mut buf).is_err() { return false; }
    let Ok(text) = std::str::from_utf8(&buf) else { return false };
    text.lines().map(str::trim).filter(|l| !l.starts_with('#')).any(|l| {
        ["apt-get", "apt install", "systemctl", "useradd", "ldconfig", "www-data", "/var/www", "nginx -t", "/etc/nginx", "/etc/php"].iter().any(|w| l.contains(w))
            || (l.contains("/etc/") && (l.contains('>') || l.contains("tee ") || ["cp ", "mv ", "ln ", "mkdir ", "install ", "sed -i"].iter().any(|w| l.starts_with(w))))
    })
}

/// A folder of server configuration: systemd units, nginx.conf, sudoers, or a postfix/dovecot/fail2ban/rspamd
/// subfolder. Shallow and cheap: one directory listing.
fn is_server_config_folder(dir: &Path) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    rd.flatten().take(200).any(|e| {
        let name = e.file_name().to_string_lossy().to_lowercase();
        let unit = name.ends_with(".service") || name.ends_with(".timer") || name.ends_with(".path") || name.ends_with(".socket");
        unit || matches!(name.as_str(), "nginx.conf" | "sudoers" | "sudoers.d" | "postfix" | "dovecot" | "fail2ban" | "rspamd" | "systemd" | "ansible" | "terraform")
    })
}

/// A command without its runner, install step or package alias: `pnpm install && pnpm exec wrangler deploy`,
/// `npx --yes firebase-tools deploy` and `firebase deploy` all come out as the tool's own command.
fn bare_command(c: &str) -> String {
    let mut c = c.rsplit("&& ").next().unwrap_or(c).trim();
    while let Some(rest) = ["npx --yes ", "npx -y ", "npx ", "pnpm exec ", "pnpm dlx ", "bunx ", "bun x ", "yarn dlx ", "yarn "].iter().find_map(|p| c.strip_prefix(p)) { c = rest.trim_start(); }
    let c = c.split_whitespace().collect::<Vec<_>>().join(" ");
    for (pkg, bin) in [("firebase-tools", "firebase"), ("netlify-cli", "netlify"), ("eas-cli", "eas"), ("@railway/cli", "railway"), ("flyctl", "fly")] {
        if let Some(rest) = c.strip_prefix(pkg).filter(|r| r.is_empty() || r.starts_with(' ')) { return format!("{bin}{rest}"); }
    }
    c
}

/// Drops package.json scripts that repeat a platform button of the same folder (see the caller). A deploy-like
/// script (deploy*, release*, publish*) that is one call to the platform's CLI goes whatever its flags; any other
/// script only when it is exactly a platform command.
fn dedupe_platform_scripts(dir: &Path, targets: &mut [Target]) {
    let platform: Vec<String> = targets.iter().filter(|t| t.kind.is_platform()).flat_map(|t| t.commands.iter().map(|c| bare_command(&c.command))).collect();
    if platform.is_empty() { return; }
    // git (Heroku's push) and docker do many other things: only an exact match counts for those.
    let tools: Vec<&str> = platform.iter().filter_map(|c| c.split(' ').next()).filter(|t| !matches!(*t, "git" | "docker" | "open" | "xdg-open" | "explorer")).collect();
    let Some(v) = read_jsonc(&dir.join("package.json")) else { return };
    let Some(scripts) = v["scripts"].as_object() else { return };
    let same: Vec<&String> = scripts.iter().filter(|(k, body)| {
        let Some(body) = body.as_str() else { return false };
        let b = bare_command(body);
        let single = !body.contains("&&") && !body.contains(';') && !body.contains('|');
        let deploy_like = single && (script_rank(k) == 5 || is_production_script(k));
        (single && platform.contains(&b)) || (deploy_like && b.split(' ').next().is_some_and(|t| tools.contains(&t)))
    }).map(|(k, _)| k).collect();
    for t in targets.iter_mut().filter(|t| t.kind == Kind::Node) {
        t.commands.retain(|c| !same.iter().any(|k| c.label == **k && c.command.ends_with(&format!(" run {k}"))));
    }
}

/// "bundle-macos" → "Bundle macos".
fn humanize(name: &str) -> String {
    let s = name.replace(['-', '_', ':'], " ");
    let mut c = s.trim().chars();
    match c.next() { Some(f) => f.to_uppercase().collect::<String>() + c.as_str(), None => String::new() }
}

/// The project's own runnable things, found rather than guessed: shell scripts in the folder, `scripts/`
/// and `bin/` (Rails-style `bin/setup`, `bin/dev`), Makefile targets, justfile recipes, Taskfile tasks,
/// Procfile processes and deno.json tasks. Ordered run / setup / build / … like package.json scripts.
fn discover_scripts(dir: &Path) -> Vec<(PathBuf, Command)> {
    let mut found: Vec<(usize, PathBuf, Command)> = vec![];
    let mut add = |raw: &str, file: &Path, command: String, label: String| {
        let lower = raw.to_lowercase();
        let prod = ["release", "deploy", "publish", "store"].iter().any(|w| lower.contains(w));
        if found.iter().any(|(_, _, c)| c.command == command) { return; }
        // Two buttons with one name (./start.sh and ./scripts/start.sh): the higher ranked one, else the first found
        // (the folder's own before scripts/ and bin/).
        let rank = script_rank(raw);
        if let Some(i) = found.iter().position(|(_, _, c)| c.label.eq_ignore_ascii_case(&label)) {
            if rank >= found[i].0 { return; }
            found.remove(i);
        }
        found.push((rank, file.to_path_buf(), cmd(&label, command, prod, false)));
    };
    // Shell scripts.
    for sub in ["", "scripts", "bin"] {
        let folder = if sub.is_empty() { dir.to_path_buf() } else { dir.join(sub) };
        let Ok(rd) = std::fs::read_dir(&folder) else { continue };
        let mut files: Vec<PathBuf> = rd.flatten().map(|e| e.path()).filter(|p| p.is_file()).collect();
        files.sort();
        for f in files.into_iter().take(40) {
            let name = f.file_name().and_then(|n| n.to_str()).unwrap_or_default().to_string();
            if name.starts_with('.') { continue; }
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
            let script = matches!(ext, "sh" | "bash" | "zsh" | "command");
            #[cfg(unix)] let exec_bin = sub == "bin" && ext.is_empty() && { use std::os::unix::fs::PermissionsExt; std::fs::metadata(&f).is_ok_and(|m| m.permissions().mode() & 0o111 != 0) };
            #[cfg(not(unix))] let exec_bin = false;
            if !script && !exec_bin { continue; }
            let stem = f.file_stem().and_then(|n| n.to_str()).unwrap_or(&name).to_string();
            let rel = if sub.is_empty() { name.clone() } else { format!("{sub}/{name}") };
            let label = humanize(&stem);
            add(&stem, &f, format!("./{rel}"), label);
        }
    }
    // Makefile targets (plain names; no patterns, variables or dot-targets).
    for mf in ["Makefile", "makefile", "GNUmakefile"] {
        let path = dir.join(mf);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for line in text.lines().filter(|l| !l.starts_with(['\t', ' ', '#', '.'])) {
            let Some((target, rest)) = line.split_once(':') else { continue };
            if rest.starts_with('=') || target.contains(['%', '$', '=', ' ', '/']) || target.is_empty() { continue; }
            add(target, &path, format!("make {target}"), format!("{} (make)", humanize(target)));
        }
        break;
    }
    // justfile recipes.
    for jf in ["justfile", "Justfile", ".justfile"] {
        let path = dir.join(jf);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        for line in text.lines().filter(|l| !l.starts_with([' ', '\t', '#', '@', '['])) {
            let Some((head, rest)) = line.split_once(':') else { continue };
            if rest.starts_with('=') { continue; }
            let name = head.split_whitespace().next().unwrap_or_default();
            if name.is_empty() || ["set", "alias", "export", "import", "mod"].contains(&name) || !name.chars().all(|c| c.is_alphanumeric() || c == '-' || c == '_') { continue; }
            add(name, &path, format!("just {name}"), format!("{} (just)", humanize(name)));
        }
        break;
    }
    // Taskfile tasks: keys two spaces under `tasks:`.
    for tf in ["Taskfile.yml", "Taskfile.yaml", "taskfile.yml"] {
        let path = dir.join(tf);
        let Ok(text) = std::fs::read_to_string(&path) else { continue };
        let mut in_tasks = false;
        for line in text.lines() {
            if !line.starts_with(' ') { in_tasks = line.trim_end() == "tasks:"; continue; }
            if !in_tasks || line.starts_with("   ") { continue; }
            if let Some(name) = line.trim().strip_suffix(':') { if !name.contains(' ') { add(name, &path, format!("task {name}"), format!("{} (task)", humanize(name))); } }
        }
        break;
    }
    // Procfile processes.
    let procfile = dir.join("Procfile");
    if let Ok(text) = std::fs::read_to_string(&procfile) {
        for line in text.lines().filter(|l| !l.trim_start().starts_with('#')) {
            if let Some((name, command)) = line.split_once(':') { if !command.trim().is_empty() { add(name.trim(), &procfile, command.trim().to_string(), format!("{} (Procfile)", humanize(name.trim()))); } }
        }
    }
    // Deno tasks.
    for df in ["deno.json", "deno.jsonc"] {
        let path = dir.join(df);
        if let Some(v) = read_jsonc(&path) {
            for k in v["tasks"].as_object().into_iter().flat_map(|m| m.keys()) { add(k, &path, format!("deno task {k}"), humanize(k)); }
        }
    }
    found.sort_by_key(|(rank, _, _)| *rank);
    found.into_iter().take(40).map(|(_, f, c)| (f, c)).collect()
}

fn detect_dir(root: &Path, dir: &Path, out: &mut Vec<Target>) {
    let id = |kind: Kind| format!("{}:{:?}", dir.display(), kind);
    let folder = rel(root, dir);
    let stack = crate::stack::detect(dir);
    let start_idx = out.len();

    // Rust (Cargo.toml): build, run, test, and clean as "clear cache". Run only for crates with a binary
    // (src/main.rs, src/bin/, [[bin]]); a [workspace] root runs each binary member with -p and checks them all,
    // and its member crates are folded into it.
    let cargo = dir.join("Cargo.toml");
    if cargo.exists() {
        let v = read_toml(&cargo).unwrap_or(Value::Null);
        let package = v["package"]["name"].as_str().map(String::from);
        let name = package.clone().unwrap_or_else(|| dir_name(dir, "crate"));
        let bins: Vec<String> = v["bin"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str().map(String::from)).collect();
        let has_bin = |d: &Path, bins: &[String]| d.join("src/main.rs").exists() || d.join("src/bin").is_dir() || !bins.is_empty();
        let runnable = package.is_some() && has_bin(dir, &bins);
        let workspace = v["workspace"].is_object();
        // A member of a workspace found above is built, tested and run (-p) from there: one program, one app.
        // Its platform configs (wrangler.toml…) are targets of their own below and stay.
        let folded = !workspace && out[..start_idx].iter().any(|t| t.kind == Kind::Cargo && dir.starts_with(&t.dir) && t.details.iter().any(|(k, _)| k == "Workspace members"));
        if !folded {
            let mut members: Vec<PathBuf> = vec![];
            for m in v["workspace"]["members"].as_array().into_iter().flatten().filter_map(|m| m.as_str()) {
                // Globs like crates/* (a `*` in the last segment) are expanded; deeper globs aren't.
                let (parent, last) = m.rsplit_once('/').unwrap_or(("", m));
                if let Some((pre, post)) = last.split_once('*') {
                    let mut found: Vec<PathBuf> = std::fs::read_dir(dir.join(parent)).into_iter().flatten().flatten().map(|e| e.path())
                        .filter(|p| p.join("Cargo.toml").is_file() && p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with(pre) && n.ends_with(post))).collect();
                    found.sort();
                    members.extend(found);
                } else { members.push(dir.join(m)); }
            }
            let bin_members: Vec<String> = members.iter().filter_map(|m| {
                let mv = read_toml(&m.join("Cargo.toml"))?;
                let mbins: Vec<String> = mv["bin"].as_array().into_iter().flatten().filter_map(|b| b["name"].as_str().map(String::from)).collect();
                has_bin(m, &mbins).then(|| mv["package"]["name"].as_str().map(String::from)).flatten()
            }).collect();
            let mut details = vec![("Manifest".to_string(), format!("{folder}/Cargo.toml"))];
            if let Some(ver) = v["package"]["version"].as_str() { details.push(("Version".into(), ver.into())); }
            if let Some(ed) = v["package"]["edition"].as_str() { details.push(("Edition".into(), ed.into())); }
            if !bins.is_empty() { details.push(("Binaries".into(), bins.join(", "))); }
            if workspace {
                let names: Vec<String> = members.iter().map(|m| m.strip_prefix(dir).unwrap_or(m).display().to_string()).collect();
                details.push(("Workspace members".into(), names.join(", ")));
            }
            let ws = if workspace { " --workspace" } else { "" };
            let mut commands = vec![];
            if runnable { commands.push(cmd("Run", "cargo run", false, false)); }
            for b in &bin_members { commands.push(cmd(&format!("Run {b}"), format!("cargo run -p {b}"), false, false)); }
            commands.extend([
                cmd("Build", "cargo build", false, false),
                cmd("Release build", "cargo build --release", false, false),
                cmd("Test", format!("cargo test{ws}"), false, false),
                cmd("Check", format!("cargo check{ws}"), false, false),
                cmd("Clippy", format!("cargo clippy{ws}"), false, false),
                cmd("Format", "cargo fmt", false, false),
                // Rewrites Cargo.lock for every crate in the workspace: asks first.
                cmd("Update dependencies", "cargo update", true, false),
                cmd("Clear cache", "cargo clean", false, false),
            ]);
            out.push(Target { id: id(Kind::Cargo), kind: Kind::Cargo, stack, name, dir: dir.into(), file: cargo, details, environments: vec![], commands, dashboard: None });
        }
    }

    // Node (package.json): scripts, run with the workspace's package manager. Expo (expo dependency or app.json
    // `expo`; eas.json for EAS), Tauri (src-tauri/tauri.conf.json), Electron (electron-builder), Capacitor and
    // Prisma (prisma/schema.prisma) add their CLIs to the same target.
    let package_json = dir.join("package.json");
    if package_json.exists() {
        let v = read_jsonc(&package_json).unwrap_or(Value::Null);
        let pm = detect_pm(root, dir);
        let dep = |name: &str| ["dependencies", "devDependencies"].iter().any(|k| v[k].get(name).is_some());
        let all_scripts: Vec<(String, String)> = v["scripts"]
            .as_object()
            .map(|m| m.iter().filter_map(|(k, c)| Some((k.clone(), c.as_str()?.to_string()))).collect())
            .unwrap_or_default();
        let has_capacitor = v["dependencies"]["@capacitor/core"].is_string() || v["devDependencies"]["@capacitor/cli"].is_string();
        // app.json's `expo` alone can be left over from a move to Capacitor: then it isn't Expo any more.
        let expo = dep("expo") || (!has_capacitor && read_jsonc(&dir.join("app.json")).is_some_and(|a| a["expo"].is_object()));
        let tauri = ["src-tauri/tauri.conf.json", "src-tauri/tauri.conf.json5", "src-tauri/Tauri.toml"].iter().any(|f| dir.join(f).exists());
        let electron = dep("electron-builder") || ["json", "json5", "yml", "yaml", "js", "cjs", "mjs", "ts", "toml"].iter().any(|e| dir.join(format!("electron-builder.{e}")).exists());
        // Prisma: the classic prisma/schema.prisma, a multi-file prisma/schema/ folder, or prisma.config.ts (Prisma 6.6+).
        let prisma = dir.join("prisma/schema.prisma").exists() || dir.join("prisma/schema").is_dir() || ["prisma.config.ts", "prisma.config.js", "prisma.config.mjs"].iter().any(|f| dir.join(f).exists());
        let drizzle = ["ts", "js", "mjs", "cjs", "mts", "json"].iter().map(|e| dir.join(format!("drizzle.config.{e}"))).find(|p| p.exists());
        // Tauri's bare `tauri` script only prints help; Dev / Build (Tauri) below run it properly.
        let mut scripts: Vec<(String, String)> = all_scripts.iter().filter(|(k, _)| !is_lifecycle_script(k, &all_scripts) && !(tauri && k == "tauri")).cloned().collect();
        scripts.sort_by_key(|(k, _)| (script_rank(k), k.clone()));
        let name = v["name"].as_str().map(String::from).unwrap_or_else(|| dir_name(dir, "package"));
        let mut details = vec![("Manifest".to_string(), format!("{folder}/package.json")), ("Package manager".into(), pm.into())];
        if let Some(ver) = v["version"].as_str() { details.push(("Version".into(), ver.into())); }
        if has_capacitor { details.push(("Mobile runtime".into(), "Capacitor (iOS / Android)".into())); }
        if expo { details.push(("Framework".into(), "Expo".into())); }
        if tauri { details.push(("Desktop".into(), "Tauri".into())); }
        if electron { details.push(("Desktop".into(), "Electron".into())); }
        if prisma { details.push(("Database".into(), "Prisma".into())); }
        if drizzle.is_some() { details.push(("Database".into(), "Drizzle".into())); }
        let mut commands = vec![cmd("Install", format!("{pm} install"), false, false)];
        // Always `<pm> run <script>`: bare `pnpm deploy`, `bun build`, `yarn publish` are the tools' own commands.
        // A fresh checkout (no node_modules) installs before the dev server, a build or a preview, so Dev
        // doesn't end in "next: command not found". Deploys and database scripts are left as they are.
        let installed = dir.join("node_modules").is_dir();
        let needs_modules = |k: &str| { let r = script_rank(k); r == 0 || (r == 1 && (k.starts_with("dev:") || k.starts_with("start:"))) || (2..=4).contains(&r) };
        for (k, _) in scripts.iter().take(28) {
            let run = if installed || !needs_modules(k) { format!("{pm} run {k}") } else { format!("{pm} install && {pm} run {k}") };
            commands.push(cmd(k, run, is_production_script(k), false));
        }
        // A tool command already wrapped by a script (`"start": "expo start"`) isn't offered twice.
        let scripted = |c: &str| all_scripts.iter().any(|(_, body)| body.trim() == c || body.trim().starts_with(&format!("{c} ")));
        let mut extra = vec![];
        if expo {
            if !scripted("expo start") { extra.push(cmd("Start (Expo)", "npx expo start", false, true)); }
            if !scripted("expo run:ios") { extra.push(cmd("Run iOS", "npx expo run:ios", false, false)); }
            if !scripted("expo run:android") { extra.push(cmd("Run Android", "npx expo run:android", false, false)); }
            if !scripted("expo prebuild") { extra.push(cmd("Prebuild (Expo)", "npx expo prebuild", false, false)); }
            if dir.join("eas.json").exists() {
                // eas-cli is meant to be installed globally; without it, a one-off npx.
                let eas = npm_tool(root, dir, "eas", "eas-cli");
                extra.push(cmd("Build iOS (EAS)", format!("{eas} build --platform ios"), false, false));
                extra.push(cmd("Build Android (EAS)", format!("{eas} build --platform android"), false, false));
                extra.push(cmd("Submit (EAS)", format!("{eas} submit"), true, false));
            }
        }
        if tauri {
            let t = if all_scripts.iter().any(|(k, _)| k == "tauri") { format!("{pm} run tauri") } else { "npx tauri".into() };
            extra.push(cmd("Dev (Tauri)", format!("{t} dev"), false, false));
            extra.push(cmd("Build (Tauri)", format!("{t} build"), false, false));
        }
        // Database CLIs are the project's dependencies: installed first on a fresh checkout. Whatever writes to the
        // database DATABASE_URL points at without a migration history (db push, migrate deploy) asks first.
        let prep = install_first(root, dir);
        if prisma {
            let px = format!("{prep}{}", npm_tool(root, dir, "prisma", "prisma"));
            // A seed is configured in package.json (`prisma.seed`) or prisma.config.ts (`migrations.seed`).
            let seed = v["prisma"]["seed"].is_string() || ["prisma.config.ts", "prisma.config.js", "prisma.config.mjs"].iter().any(|f| head(&dir.join(f), 16 * 1024).contains("seed"));
            for (label, sub, prod, on) in [("Generate (Prisma)", "generate", false, true), ("Migrate dev (Prisma)", "migrate dev", false, true), ("Studio (Prisma)", "studio", false, true),
                ("DB push (Prisma)", "db push", true, true), ("Seed (Prisma)", "db seed", false, seed), ("Migrate deploy (Prisma)", "migrate deploy", true, true)] {
                if on && !scripted(&format!("prisma {sub}")) { extra.push(cmd(label, format!("{px} {sub}"), prod, false)); }
            }
        }
        if drizzle.is_some() {
            let dk = format!("{prep}{}", npm_tool(root, dir, "drizzle-kit", "drizzle-kit"));
            for (label, sub, prod) in [("Generate (Drizzle)", "generate", false), ("Migrate (Drizzle)", "migrate", true), ("Push (Drizzle)", "push", true), ("Studio (Drizzle)", "studio", false)] {
                if !scripted(&format!("drizzle-kit {sub}")) { extra.push(cmd(label, format!("{dk} {sub}"), prod, false)); }
            }
        }
        if has_capacitor {
            if dir.join("ios").exists() { extra.push(cmd("Open iOS (Xcode)", "npx cap open ios", false, false)); }
            if dir.join("android").exists() { extra.push(cmd("Open Android", "npx cap open android", false, false)); }
        }
        let caches: Vec<&str> = ["node_modules/.cache", ".next", ".nuxt", ".svelte-kit", ".astro", ".turbo", ".parcel-cache", ".vite", ".angular/cache", ".expo"]
            .into_iter().filter(|c| dir.join(c).exists()).collect();
        if !caches.is_empty() { extra.push(cmd("Clear cache", remove_dirs(&caches), false, false)); }
        if !scripts.is_empty() || !extra.is_empty() {
            commands.extend(extra);
            out.push(Target { id: id(Kind::Node), kind: Kind::Node, stack, name, dir: dir.into(), file: package_json, details, environments: vec![], commands, dashboard: None });
        }
    }

    // PHP. The first that matches owns the folder; composer.json scripts and Install join it.
    let composer = dir.join("composer.json");
    let cv = read_jsonc(&composer).unwrap_or(Value::Null);
    let php_target = |kind: Kind, name: String, file: PathBuf, details: Vec<(String, String)>, commands: Vec<Command>| Target {
        id: id(kind), kind, stack, name, dir: dir.into(), file, details, environments: vec![], commands, dashboard: None,
    };
    // CodeIgniter 3's core: next to the app, or from Composer (codeigniter/framework), or wherever index.php's
    // $system_path points.
    let ci3_core = [dir.join("system/core/CodeIgniter.php"), dir.join("vendor/codeigniter/framework/system/core/CodeIgniter.php")]
        .into_iter().find(|p| p.exists())
        .or_else(|| {
            let index = head(&dir.join("index.php"), 16_000);
            let line = index.lines().find(|l| l.contains("$system_path") && l.contains('='))?;
            let path = line.split(['\'', '"']).nth(1)?;
            let core = dir.join(path.trim_end_matches('/')).join("core/CodeIgniter.php");
            core.exists().then_some(core)
        })
        .unwrap_or_else(|| dir.join("system/core/CodeIgniter.php"));
    let composer_text = std::fs::read_to_string(&composer).unwrap_or_default();
    // CodeIgniter 4: app/Config/App.php with spark, its system folder, or the framework from Composer.
    let ci4 = dir.join("app/Config/App.php").exists() && (dir.join("spark").exists() || dir.join("system/CodeIgniter.php").exists()
        || dir.join("vendor/codeigniter4/framework").is_dir() || composer_text.contains("codeigniter4/framework") || composer_text.contains("codeigniter4/appstarter"));
    let wp_version = dir.join("wp-includes/version.php");
    // A plugin or theme counts once: not the wp-content/plugins folder itself (single-file plugins live there),
    // not a block or extension inside a plugin found above, and inside a site only the ones being worked on
    // (git, Composer, npm) rather than the site's third-party plugins. One inside another kind of app (a
    // manager's deploy/ folder) is part of that app.
    let in_wp = |site: bool| out[..start_idx].iter().any(|t| t.kind == Kind::WordPress && dir.starts_with(&t.dir) && (t.details.iter().any(|(_, v)| v == "WordPress")) == site);
    let in_other_app = out[..start_idx].iter().any(|t| !t.kind.is_platform() && !matches!(t.kind, Kind::Scripts | Kind::WordPress) && dir.starts_with(&t.dir));
    let worked_on = [".git", "composer.json", "package.json"].iter().any(|f| dir.join(f).exists());
    let wp_header = wp_header(dir).filter(|_| {
        !dir.parent().and_then(|p| p.file_name()).is_some_and(|n| n == "wp-content") && !in_wp(false) && !in_other_app && (!in_wp(true) || worked_on)
    });
    if dir.join("artisan").exists() {
        // Laravel: artisan.
        let fallback = dir_name(dir, "app");
        let raw_name = cv["name"].as_str().unwrap_or(&fallback);
        let name = if raw_name == "laravel/laravel" { fallback.clone() } else { raw_name.to_string() };
        let mut details = vec![("Framework".to_string(), "Laravel (artisan)".into())];
        if composer.exists() { details.push(("Manifest".into(), format!("{folder}/composer.json"))); }
        if let Some(php_v) = cv["require"]["php"].as_str() { details.push(("PHP".into(), php_v.into())); }
        let mut commands = vec![
            cmd("Serve", "php artisan serve", false, false),
            cmd("Queue listen", "php artisan queue:listen", false, false),
            cmd("Tinker", "php artisan tinker", false, false),
            cmd("Test", "php artisan test", false, false),
            cmd("Route list", "php artisan route:list", false, false),
            cmd("Migrate status", "php artisan migrate:status", false, false),
            // Runs against whatever database .env points at, production included: asks first.
            cmd("Migrate", "php artisan migrate", true, false),
            cmd("Clear cache", "php artisan optimize:clear", false, false),
            cmd("Install", "composer install", false, false),
        ];
        // composer.json scripts (Laravel 11 ships "setup" and "dev").
        for k in cv["scripts"].as_object().into_iter().flat_map(|m| m.keys()).filter(|k| !k.starts_with("post-") && !k.starts_with("pre-")).take(12) {
            commands.insert(0, cmd(&humanize(k), format!("composer run-script {k}"), false, false));
        }
        commands.sort_by_key(|c| script_rank(c.command.rsplit(' ').next().unwrap_or_default()));
        out.push(php_target(Kind::Laravel, name, if composer.exists() { composer.clone() } else { dir.join("artisan") }, details, commands));
    } else if ci4 {
        // CodeIgniter 4: spark + app/Config/App.php.
        let mut details = vec![("Framework".to_string(), "CodeIgniter 4".into())];
        if let Some(php_v) = cv["require"]["php"].as_str() { details.push(("PHP".into(), php_v.into())); }
        let mut commands = vec![
            cmd("Serve", "php spark serve", false, false),
            cmd("Migrate", "php spark migrate", true, false),
            cmd("Migrate status", "php spark migrate:status", false, false),
            cmd("Routes", "php spark routes", false, false),
            cmd("Clear cache", "php spark cache:clear", false, false),
            cmd("Test", "vendor/bin/phpunit", false, false),
        ];
        commands.extend(composer_commands(dir, &cv));
        let file = if dir.join("spark").exists() { dir.join("spark") } else { dir.join("app/Config/App.php") };
        out.push(php_target(Kind::CodeIgniter, dir_name(dir, "app"), file, details, commands));
    } else if dir.join("application/config/config.php").exists() && (ci3_core.exists() || composer_text.contains("codeigniter/framework")) {
        // CodeIgniter 3: system/core/CodeIgniter.php + application/config/config.php. The built-in server falls back
        // to index.php for /controller/method paths. No `composer update`: old sites pin what still runs on their PHP.
        let mut details = vec![("Framework".to_string(), "CodeIgniter 3".into())];
        let core = head(&ci3_core, 16 * 1024);
        if let Some(ver) = core.lines().find(|l| l.contains("CI_VERSION") && (l.contains("const ") || l.contains("define"))).and_then(|l| l.split(['\'', '"']).nth(if l.contains("define") { 3 } else { 1 })) {
            details.push(("Version".into(), ver.into()));
        }
        let mut commands = vec![cmd("Serve", "php -S 127.0.0.1:8000 -t .", false, false), cmd("Lint", php_lint(&["system"]), false, false)];
        commands.extend(composer_commands(dir, &cv));
        out.push(php_target(Kind::CodeIgniter, dir_name(dir, "app"), ci3_core.clone(), details, commands));
    } else if dir.join("bin/console").exists() && (dir.join("symfony.lock").exists() || cv["require"]["symfony/framework-bundle"].is_string()) {
        // Symfony: bin/console + symfony.lock (or symfony/framework-bundle).
        let serve = if on_path("symfony") { "symfony serve" } else { "php -S 127.0.0.1:8000 -t public" };
        let mut commands = vec![
            cmd("Serve", serve, false, false),
            cmd("Clear cache", "php bin/console cache:clear", false, false),
            cmd("Migrate", "php bin/console doctrine:migrations:migrate", true, false),
            cmd("Test", if dir.join("bin/phpunit").exists() { "php bin/phpunit" } else { "vendor/bin/phpunit" }, false, false),
        ];
        commands.extend(composer_commands(dir, &cv));
        out.push(php_target(Kind::Symfony, cv["name"].as_str().map(String::from).unwrap_or_else(|| dir_name(dir, "app")), composer.clone(), vec![("Framework".into(), "Symfony".into())], commands));
    } else if (dir.join("wp-config.php").exists() || dir.join("wp-load.php").exists()) && wp_version.exists() {
        // WordPress site: wp-config.php or wp-load.php + wp-includes/version.php. WP-CLI when it's installed.
        let mut details = vec![("Framework".to_string(), "WordPress".into())];
        let ver = head(&wp_version, 8 * 1024);
        if let Some(v) = ver.lines().find(|l| l.trim_start().starts_with("$wp_version")).and_then(|l| l.split('\'').nth(1)) { details.push(("Version".into(), v.into())); }
        let wp = on_path("wp");
        let mut commands = vec![cmd("Serve", if wp { "wp server --port=8000" } else { "php -S 127.0.0.1:8000" }, false, false)];
        if wp {
            commands.extend([
                cmd("Core version", "wp core version", false, false),
                cmd("Plugin list", "wp plugin list", false, false),
                cmd("Flush cache", "wp cache flush", false, false),
                cmd("Export database", "wp db export backup.sql", false, false),
            ]);
        } else { details.push(("WP-CLI".into(), "not installed (wp-cli.org)".into())); }
        out.push(php_target(Kind::WordPress, dir_name(dir, "site"), wp_version.clone(), details, commands));
    } else if let Some((plugin, name, version, file)) = wp_header {
        // WordPress plugin (a PHP header with `Plugin Name:`) or theme (style.css with `Theme Name:`).
        let mut details = vec![("Framework".to_string(), if plugin { "WordPress plugin" } else { "WordPress theme" }.into())];
        if let Some(v) = version { details.push(("Version".into(), v)); }
        let mut commands = vec![cmd("Lint", php_lint(&["node_modules"]), false, false)];
        commands.extend(composer_commands(dir, &cv));
        out.push(php_target(Kind::WordPress, name, file, details, commands));
    } else if composer.exists() {
        // Composer project.
        let fallback = dir_name(dir, "app");
        let name = cv["name"].as_str().map(String::from).unwrap_or(fallback);
        let mut details = vec![("Manifest".to_string(), format!("{folder}/composer.json"))];
        if let Some(php_v) = cv["require"]["php"].as_str() { details.push(("PHP".into(), php_v.into())); }
        let mut commands = composer_commands(dir, &cv);
        if dir.join("index.php").exists() { commands.insert(0, cmd("Serve", "php -S 127.0.0.1:8000", false, false)); }
        commands.push(cmd("Dump autoload", "composer dump-autoload -o", false, false));
        // Moves every dependency to its newest allowed version: asks first.
        commands.push(cmd("Update dependencies", "composer update", true, false));
        out.push(php_target(Kind::Php, name, composer.clone(), details, commands));
    }

    // Python: pyproject.toml (uv, poetry), requirements.txt, Pipfile, setup.py; Django (manage.py), FastAPI.
    let pyproject = dir.join("pyproject.toml");
    let manifest = ["pyproject.toml", "requirements.txt", "Pipfile", "setup.py", "manage.py"].iter().map(|f| dir.join(f)).find(|p| p.is_file());
    if let Some(manifest_path) = manifest {
        let v = read_toml(&pyproject).unwrap_or(Value::Null);
        let name = v["project"]["name"].as_str().or(v["tool"]["poetry"]["name"].as_str()).unwrap_or_else(|| dir.file_name().and_then(|n| n.to_str()).unwrap_or("python")).to_string();
        // A root uv.lock covers this folder only when it is a uv workspace member (has its own pyproject.toml).
        let has_uv = dir.join("uv.lock").exists() || (pyproject.exists() && root.join("uv.lock").exists());
        let poetry = dir.join("poetry.lock").exists();
        let pipenv = dir.join("Pipfile").exists();
        let venv = [".venv", "venv", "env"].iter().map(|v| dir.join(v).join(if cfg!(windows) { "Scripts/python.exe" } else { "bin/python" })).find(|p| p.exists());
        let py = if has_uv { "uv run python".to_string() } else if poetry { "poetry run python".into() } else if pipenv { "pipenv run python".into() }
            else if let Some(v) = &venv { format!("./{}", v.strip_prefix(dir).unwrap_or(v).display()) } else { "python3".into() };
        let runner = format!("{py} -m");
        let mut details = vec![("Manifest".to_string(), format!("{folder}/{}", manifest_path.file_name().and_then(|n| n.to_str()).unwrap_or_default()))];
        if has_uv { details.push(("Package manager".into(), "uv".into())); } else if poetry { details.push(("Package manager".into(), "Poetry".into())); } else if pipenv { details.push(("Package manager".into(), "Pipenv".into())); }
        if let Some(v) = &venv { details.push(("Virtualenv".into(), v.parent().and_then(|p| p.parent()).map(|p| p.display().to_string()).unwrap_or_default())); }
        if let Some(req) = v["project"]["requires-python"].as_str() { details.push(("Python".into(), req.into())); }
        let deps = [std::fs::read_to_string(&pyproject).unwrap_or_default(), std::fs::read_to_string(dir.join("requirements.txt")).unwrap_or_default(), std::fs::read_to_string(dir.join("Pipfile")).unwrap_or_default()].concat().to_lowercase();
        let mut commands = vec![];
        if dir.join("manage.py").exists() {
            details.push(("Framework".into(), "Django".into()));
            commands.push(cmd("Run server", format!("{py} manage.py runserver"), false, false));
            // Runs against whatever database settings point at: asks first.
            commands.push(cmd("Migrate", format!("{py} manage.py migrate"), true, false));
            commands.push(cmd("Make migrations", format!("{py} manage.py makemigrations"), false, false));
            commands.push(cmd("Shell", format!("{py} manage.py shell"), false, false));
        } else if deps.contains("fastapi") || deps.contains("uvicorn") {
            let module = ["app/main.py", "src/main.py", "main.py", "app.py"].iter().find(|f| dir.join(f).is_file()).map(|f| f.trim_end_matches(".py").replace('/', "."));
            if let Some(m) = module { details.push(("Framework".into(), "FastAPI".into())); commands.push(cmd("Dev", format!("{runner} uvicorn {m}:app --reload"), false, false)); }
        } else if deps.contains("flask") {
            details.push(("Framework".into(), "Flask".into()));
            commands.push(cmd("Dev", format!("{runner} flask run --debug"), false, false));
        }
        if let Some(scripts) = v["project"]["scripts"].as_object() {
            let entry_names: Vec<String> = scripts.keys().cloned().collect();
            if !entry_names.is_empty() { details.push(("Entrypoints".into(), entry_names.join(", "))); }
            for k in entry_names.iter().take(6) {
                let run_cmd = if has_uv { format!("uv run {k}") } else if dir.join(".venv/bin").join(k).exists() { format!("./.venv/bin/{k}") } else { k.clone() };
                commands.push(cmd(&format!("Run {k}"), run_cmd, false, false));
            }
        }
        if deps.contains("pytest") || dir.join("tests").is_dir() || dir.join("pytest.ini").exists() { commands.push(cmd("Test", format!("{runner} pytest"), false, false)); }
        let reqs = if dir.join("requirements.txt").exists() { "-r requirements.txt" } else { "-e ." };
        commands.push(if has_uv { cmd("Install", "uv sync", false, false) } else if poetry { cmd("Install", "poetry install", false, false) } else if pipenv { cmd("Install", "pipenv install", false, false) }
            else if venv.is_some() { cmd("Install", format!("{runner} pip install {reqs}"), false, false) }
            // No environment yet: make one in the folder rather than installing into the system Python.
            else if cfg!(windows) { cmd("Install", format!("python -m venv .venv && .venv\\Scripts\\pip install {reqs}"), false, false) }
            else { cmd("Install", format!("python3 -m venv .venv && .venv/bin/pip install {reqs}"), false, false) });
        out.push(Target { id: id(Kind::Python), kind: Kind::Python, stack, name, dir: dir.into(), file: manifest_path, details, environments: vec![], commands, dashboard: None });
    }

    // Go (go.mod)
    let gomod = dir.join("go.mod");
    if gomod.exists() {
        let raw = std::fs::read_to_string(&gomod).unwrap_or_default();
        let module = raw.lines().find_map(|l| l.strip_prefix("module ").map(|m| m.trim().to_string())).unwrap_or_else(|| "app".into());
        let go_ver = raw.lines().find_map(|l| l.strip_prefix("go ").map(|v| v.trim().to_string()));
        let name = module.rsplit('/').next().unwrap_or(&module).to_string();
        let mut details = vec![("Module".to_string(), module), ("Manifest".into(), format!("{folder}/go.mod"))];
        if let Some(gv) = go_ver { details.push(("Go version".into(), gv)); }
        // `go run .` needs a main package here; cmd/ layouts have one per program (cmd/<name>, or cmd itself).
        let mut mains: Vec<(String, String)> = vec![];
        if has_go_main(&dir.join("cmd")) { mains.push((name.clone(), "./cmd".into())); }
        let mut subs: Vec<PathBuf> = std::fs::read_dir(dir.join("cmd")).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        subs.sort();
        for sub in subs.iter().filter(|p| has_go_main(p)) {
            let n = dir_name(sub, "main");
            mains.push((n.clone(), format!("./cmd/{n}")));
        }
        let mut commands = vec![];
        if has_go_main(dir) { commands.push(cmd("Run", "go run .", false, false)); }
        let exe = if cfg!(windows) { ".exe" } else { "" };
        for (n, path) in &mains { commands.push(cmd(&format!("Run {n}"), format!("go run {path}"), false, false)); }
        for (n, path) in &mains { commands.push(cmd(&format!("Build {n}"), format!("go build -o bin/{n}{exe} {path}"), false, false)); }
        commands.extend([
            cmd("Build", "go build ./...", false, false),
            cmd("Test", "go test ./...", false, false),
            cmd("Vet", "go vet ./...", false, false),
            cmd("Update dependencies", "go mod tidy", false, false),
        ]);
        out.push(Target { id: id(Kind::Go), kind: Kind::Go, stack, name, dir: dir.into(), file: gomod, details, environments: vec![], commands, dashboard: None });
    }

    // Xcode (*.xcodeproj; CocoaPods' *.xcworkspace beside it is what builds) or a Swift package (Package.swift).
    let in_dir = |ext: &str| std::fs::read_dir(dir).ok().into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.extension().and_then(|x| x.to_str()) == Some(ext));
    let xcodeproj = in_dir("xcodeproj");
    let swift_pkg = dir.join("Package.swift");
    if let Some(xc) = xcodeproj {
        let proj_file = xc.file_name().and_then(|n| n.to_str()).unwrap_or("Project.xcodeproj").to_string();
        let stem = xc.file_stem().and_then(|n| n.to_str()).unwrap_or("XcodeApp").to_string();
        let spec = std::fs::read_to_string(dir.join("project.yml")).unwrap_or_default();
        let workspace = in_dir("xcworkspace").and_then(|w| w.file_name().and_then(|n| n.to_str()).map(String::from));
        // Scheme: XcodeGen's first target, else a shared scheme named like the project, else the project's name.
        let mut in_targets = false;
        let yml_target = spec.lines().find_map(|l| {
            if !l.starts_with(' ') { in_targets = l.trim_end() == "targets:"; return None; }
            let key = l.strip_prefix("  ").filter(|k| in_targets && !k.starts_with(' ') && !k.starts_with('#'))?;
            key.trim_end().strip_suffix(':').map(|k| k.trim_matches(['"', '\'']).to_string())
        });
        let shared: Vec<String> = std::fs::read_dir(xc.join("xcshareddata/xcschemes")).into_iter().flatten().flatten()
            .filter_map(|e| e.path().file_stem().and_then(|n| n.to_str()).map(String::from)).collect();
        let scheme = yml_target.unwrap_or_else(|| if shared.is_empty() || shared.contains(&stem) { stem.clone() } else { shared[0].clone() });
        // iOS builds go to the simulator: a device build needs signing.
        let pbx = std::fs::read_to_string(xc.join("project.pbxproj")).unwrap_or_default();
        let ios = spec.contains("platform: iOS") || spec.contains("platform: [iOS") || pbx.contains("SDKROOT = iphoneos") || pbx.contains("UIDeviceFamily")
            || dir.file_name().is_some_and(|n| n == "ios");
        let dest = if ios { "generic/platform=iOS Simulator" } else { "platform=macOS" };
        let container = match &workspace { Some(w) => format!("-workspace '{w}'"), None => format!("-project '{proj_file}'") };
        let base = format!("xcodebuild {container} -scheme '{scheme}' -destination '{dest}'");
        let mut details = vec![("Xcode project".to_string(), format!("{folder}/{proj_file}")), ("Scheme".into(), scheme.clone()), ("Destination".into(), dest.into())];
        if let Some(w) = &workspace { details.push(("Workspace".into(), format!("{folder}/{w}"))); }
        if !spec.is_empty() { details.push(("Generator".into(), "XcodeGen (project.yml)".into())); }
        let mut commands = vec![];
        // XcodeGen projects are generated from project.yml: regenerate before building.
        if !spec.is_empty() { commands.push(cmd("Generate project", "xcodegen generate", false, false)); }
        commands.extend([
            cmd("Open in Xcode", "xed .", false, false),
            cmd("Build", format!("{base} -configuration Debug build"), false, false),
            cmd("Release build", format!("{base} -configuration Release build"), false, false),
            cmd("Clean", format!("xcodebuild {container} -scheme '{scheme}' clean"), false, false),
        ]);
        let cfg_file = if !spec.is_empty() { dir.join("project.yml") } else { xc.join("project.pbxproj") };
        out.push(Target { id: id(Kind::Xcode), kind: Kind::Xcode, stack, name: stem, dir: dir.into(), file: cfg_file, details, environments: vec![], commands, dashboard: None });
    } else if swift_pkg.exists() {
        // A package whose products are all libraries (Capacitor's CapApp-SPM) has nothing to run: below the
        // project root it isn't an app; at the root it keeps build and test.
        let manifest = std::fs::read_to_string(&swift_pkg).unwrap_or_default();
        let library = manifest.contains(".library(") && !manifest.contains(".executable(") && !manifest.contains("executableTarget(");
        if !library || dir == root {
            let name = dir_name(dir, "SwiftPackage");
            let details = vec![("Manifest".to_string(), format!("{folder}/Package.swift"))];
            let mut commands = vec![cmd("Open in Xcode", "xed .", false, false)];
            if !library { commands.push(cmd("Run", "swift run", false, false)); }
            commands.extend([
                cmd("Build", "swift build", false, false),
                cmd("Test", "swift test", false, false),
                cmd("Clear cache", "swift package clean", false, false),
            ]);
            out.push(Target { id: id(Kind::Xcode), kind: Kind::Xcode, stack, name, dir: dir.into(), file: swift_pkg, details, environments: vec![], commands, dashboard: None });
        }
    }

    // A project whose package.json has a `dev` script runs its dev server through that script (the Node target
    // above); the platform's `vercel dev` / `netlify dev` / `wrangler dev` wrapper would be a second Dev button,
    // and one that fails on a fresh checkout.
    let has_dev_script = read_jsonc(&dir.join("package.json")).is_some_and(|v| v["scripts"]["dev"].is_string());
    // Tools that bundle or build the project's own modules locally install them first on a fresh checkout.
    let prep = install_first(root, dir);

    // Cloudflare Wrangler (Workers or Pages). Wrangler reads wrangler.json, then wrangler.jsonc, then wrangler.toml.
    for file in ["wrangler.json", "wrangler.jsonc", "wrangler.toml"] {
        let path = dir.join(file);
        if !path.exists() { continue; }
        let v = if file.ends_with(".toml") { read_toml(&path) } else { read_jsonc(&path) }.unwrap_or(Value::Null);
        let name = v["name"].as_str().unwrap_or("worker").to_string();
        let pages = v["pages_build_output_dir"].as_str().map(String::from);
        let assets_dir = v["assets"]["directory"].as_str().map(String::from);
        let mut envs: Vec<String> = v["env"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
        let wx = npm_tool(root, dir, "wrangler", "wrangler");
        let mut details = vec![("Config".to_string(), format!("{folder}/{file}"))];
        if let Some(m) = v["main"].as_str() { details.push(("Entry".into(), m.into())); }
        if let Some(ad) = &assets_dir { details.push(("Static assets".into(), ad.clone())); }
        if let Some(bc) = v["build"]["command"].as_str() { details.push(("Build command".into(), bc.into())); }
        if let Some(d) = v["compatibility_date"].as_str() { details.push(("Compatibility date".into(), d.into())); }
        let routes: Vec<String> = v["routes"].as_array().into_iter().flatten().filter_map(|r| r.as_str().map(String::from).or_else(|| r["pattern"].as_str().map(String::from)))
            .chain(v["route"].as_str().map(String::from)).collect();
        if !routes.is_empty() { details.push(("Routes".into(), routes.join(", "))); }
        let crons: Vec<String> = v["triggers"]["crons"].as_array().into_iter().flatten().filter_map(|c| c.as_str().map(String::from)).collect();
        if !crons.is_empty() { details.push(("Cron triggers".into(), crons.join(", "))); }
        if v["workers_dev"].as_bool() == Some(true) { details.push(("workers.dev".into(), "enabled".into())); }
        for (key, field, label) in [("d1_databases", "database_name", "D1"), ("kv_namespaces", "binding", "KV"), ("r2_buckets", "bucket_name", "R2"), ("queues.producers", "queue", "Queues")] {
            let found = if key == "queues.producers" { v["queues"]["producers"].as_array().into_iter().flatten().filter_map(|x| x[field].as_str().map(String::from)).collect() } else { names(&v, key, field) };
            if !found.is_empty() { details.push((label.into(), found.join(", "))); }
        }
        if let Some(acc) = v["account_id"].as_str() { details.push(("Account".into(), acc.into())); }
        let mut commands = vec![];
        let kind = if let Some(out_dir) = &pages {
            details.push(("Build output".into(), out_dir.clone()));
            // Pages picks production or preview by branch (`--branch`), not `--env`, which it rejects: no picker.
            envs.clear();
            commands.push(cmd("Deploy", format!("{prep}{wx} pages deploy {out_dir}"), true, true));
            commands.push(cmd("Dev", format!("{prep}{wx} pages dev {out_dir}"), false, false));
            commands.push(cmd("Deployments", format!("{wx} pages deployment list"), false, false));
            Kind::WranglerPages
        } else {
            commands.push(cmd("Deploy", format!("{prep}{wx} deploy"), true, true));
            for e in &envs { commands.push(cmd(&format!("Deploy {e}"), format!("{prep}{wx} deploy --env {e}"), e.contains("prod"), false)); }
            if !has_dev_script { commands.push(cmd("Dev", format!("{prep}{wx} dev"), false, false)); }
            commands.push(cmd("Tail logs", format!("{wx} tail"), false, false));
            commands.push(cmd("Deployments", format!("{wx} deployments list"), false, false));
            Kind::Wrangler
        };
        let d1_names = names(&v, "d1_databases", "database_name");
        if let Some(first_db) = d1_names.first() {
            commands.push(cmd("D1 list", format!("{wx} d1 list"), false, false));
            commands.push(cmd("D1 migrate (local)", format!("{wx} d1 migrations apply {first_db} --local"), false, false));
            commands.push(cmd("D1 migrate (remote)", format!("{wx} d1 migrations apply {first_db} --remote"), true, false));
        }
        commands.push(cmd("Who am I", format!("{wx} whoami"), false, false));
        out.push(Target { id: id(kind), kind, stack, name, dir: dir.into(), file: path, details, environments: envs, commands, dashboard: Some("https://dash.cloudflare.com/".into()) });
        break;
    }

    // Vercel: vercel.json, the programmatic vercel.ts (or .js/.mjs/.cjs/.mts), or a folder `vercel link`ed
    // (.vercel/project.json). Vercel builds remotely, so nothing installs first.
    let vercel_cfg = ["vercel.json", "vercel.ts", "vercel.mts", "vercel.js", "vercel.mjs", "vercel.cjs", ".vercel/project.json"].iter().map(|f| dir.join(f)).find(|p| p.exists());
    if let Some(file) = vercel_cfg {
        let v = read_jsonc(&dir.join("vercel.json")).unwrap_or(Value::Null);
        let p = read_jsonc(&dir.join(".vercel/project.json")).unwrap_or(Value::Null);
        let name = v["name"].as_str().or(p["projectName"].as_str()).unwrap_or_else(|| dir.file_name().and_then(|n| n.to_str()).unwrap_or("project")).to_string();
        let mut details = vec![("Config".to_string(), format!("{folder}/{}", file.strip_prefix(dir).unwrap_or(&file).display()))];
        if let Some(f) = v["framework"].as_str() { details.push(("Framework".into(), f.into())); }
        if let Some(r) = v["regions"].as_array() { details.push(("Regions".into(), r.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", "))); }
        let vx = npm_tool(root, dir, "vercel", "vercel");
        out.push(Target { id: id(Kind::Vercel), kind: Kind::Vercel, stack, name, dir: dir.into(), file, details, environments: vec!["preview".into(), "production".into()],
            commands: [Some(cmd("Deploy preview", vx.clone(), false, true)), Some(cmd("Deploy production", format!("{vx} --prod"), true, false)), (!has_dev_script).then(|| cmd("Dev", format!("{vx} dev"), false, false)),
                Some(cmd("Logs", format!("{vx} logs"), false, false)), Some(cmd("Deployments", format!("{vx} ls"), false, false))].into_iter().flatten().collect(),
            dashboard: Some("https://vercel.com/dashboard".into()) });
    }

    // Netlify: netlify.toml, or a folder `netlify link`ed (.netlify/state.json). `netlify deploy` builds locally first.
    let netlify = ["netlify.toml", ".netlify/state.json"].iter().map(|f| dir.join(f)).find(|p| p.exists());
    if let Some(file) = netlify {
        let v = read_toml(&dir.join("netlify.toml")).unwrap_or(Value::Null);
        let mut details = vec![("Config".to_string(), format!("{folder}/{}", file.strip_prefix(dir).unwrap_or(&file).display()))];
        if let Some(c) = v["build"]["command"].as_str() { details.push(("Build command".into(), c.into())); }
        if let Some(p) = v["build"]["publish"].as_str() { details.push(("Publish".into(), p.into())); }
        let envs: Vec<String> = v["context"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
        // The CLI is the netlify-cli package (`netlify` is its shim).
        let nx = npm_tool(root, dir, "netlify", "netlify-cli");
        out.push(Target { id: id(Kind::Netlify), kind: Kind::Netlify, stack, name: dir.file_name().and_then(|n| n.to_str()).unwrap_or("site").into(), dir: dir.into(), file, details, environments: envs,
            commands: [Some(cmd("Deploy draft", format!("{prep}{nx} deploy"), false, true)), Some(cmd("Deploy production", format!("{prep}{nx} deploy --prod"), true, false)), (!has_dev_script).then(|| cmd("Dev", format!("{prep}{nx} dev"), false, false)), Some(cmd("Status", format!("{nx} status"), false, false))].into_iter().flatten().collect(),
            dashboard: Some("https://app.netlify.com/".into()) });
    }

    // Firebase: a deploy button per configured product people deploy on their own (Hosting, App Hosting, Functions).
    let firebase = dir.join("firebase.json");
    if firebase.exists() {
        let v = read_jsonc(&firebase).unwrap_or(Value::Null);
        let rc = read_jsonc(&dir.join(".firebaserc")).unwrap_or(Value::Null);
        let services: Vec<String> = v.as_object().map(|m| m.keys().filter(|k| !k.starts_with('$')).cloned().collect()).unwrap_or_default();
        let project = rc["projects"]["default"].as_str().unwrap_or("firebase").to_string();
        let envs: Vec<String> = rc["projects"].as_object().map(|m| m.keys().cloned().collect()).unwrap_or_default();
        // The CLI is firebase-tools; the `firebase` package is the web SDK and has no command.
        let fx = npm_tool(root, dir, "firebase", "firebase-tools");
        let mut commands = vec![cmd("Deploy", format!("{fx} deploy"), true, true)];
        for (key, label) in [("hosting", "Deploy hosting"), ("apphosting", "Deploy App Hosting"), ("functions", "Deploy functions")] {
            if services.iter().any(|s| s == key) { commands.push(cmd(label, format!("{fx} deploy --only {key}"), true, false)); }
        }
        commands.push(cmd("Emulators", format!("{fx} emulators:start"), false, false));
        out.push(Target { id: id(Kind::Firebase), kind: Kind::Firebase, stack, name: project.clone(), dir: dir.into(), file: firebase,
            details: vec![("Config".into(), format!("{folder}/firebase.json")), ("Services".into(), services.join(", "))], environments: envs, commands,
            dashboard: Some(format!("https://console.firebase.google.com/project/{project}")) });
    }

    // Fly.io. Its installer puts `fly` and `flyctl` on PATH; some setups only have `flyctl`.
    let fly = dir.join("fly.toml");
    if fly.exists() {
        let v = read_toml(&fly).unwrap_or(Value::Null);
        let app = v["app"].as_str().unwrap_or("app").to_string();
        let mut details = vec![("Config".to_string(), format!("{folder}/fly.toml"))];
        if let Some(r) = v["primary_region"].as_str() { details.push(("Region".into(), r.into())); }
        let fx = if !on_path("fly") && on_path("flyctl") { "flyctl" } else { "fly" };
        out.push(Target { id: id(Kind::Fly), kind: Kind::Fly, stack, name: app.clone(), dir: dir.into(), file: fly, details, environments: vec![],
            commands: vec![cmd("Deploy", format!("{fx} deploy"), true, true), cmd("Status", format!("{fx} status"), false, false), cmd("Logs", format!("{fx} logs"), false, false), cmd("SSH console", format!("{fx} ssh console"), false, false)],
            dashboard: Some(format!("https://fly.io/apps/{app}")) });
    }

    // Render (render.yaml Blueprint). The CLI picks the service interactively when none is given.
    let render = dir.join("render.yaml");
    if render.exists() {
        out.push(Target { id: id(Kind::Render), kind: Kind::Render, stack, name: dir.file_name().and_then(|n| n.to_str()).unwrap_or("services").into(), dir: dir.into(), file: render,
            details: vec![("Config".into(), format!("{folder}/render.yaml")), ("Deploys".into(), "Render deploys from Git pushes to the linked branch; the commands use the Render CLI.".into())], environments: vec![],
            commands: vec![cmd("Deploy", "render deploys create", true, true), cmd("Services", "render services", false, false), cmd("Logs", "render logs", false, false),
                cmd("Validate blueprint", "render blueprints validate render.yaml", false, false), cmd("Sign in", "render login", false, false)],
            dashboard: Some("https://dashboard.render.com/".into()) });
    }

    // Railway (railway.json / railway.toml). `railway up` uploads and deploys this folder to the linked service.
    if let Some(file) = ["railway.json", "railway.toml"].iter().map(|f| dir.join(f)).find(|p| p.exists()) {
        let rx = npm_tool(root, dir, "railway", "@railway/cli");
        out.push(Target { id: id(Kind::Railway), kind: Kind::Railway, stack, name: dir_name(dir, "service"), dir: dir.into(), file: file.clone(),
            details: vec![("Config".into(), format!("{folder}/{}", file.file_name().and_then(|n| n.to_str()).unwrap_or_default()))], environments: vec![],
            commands: vec![cmd("Deploy", format!("{rx} up"), true, true), cmd("Logs", format!("{rx} logs"), false, false), cmd("Status", format!("{rx} status"), false, false),
                cmd("Open", format!("{rx} open"), false, false), cmd("Link", format!("{rx} link"), false, false)],
            dashboard: Some("https://railway.com/dashboard".into()) });
    }

    // Heroku: a `heroku` git remote, or a Procfile with a Heroku app.json (Expo's app.json has an `expo` key).
    // Deploying is a push of the current branch to the remote's main, so it needs the remote.
    let git_config = std::fs::read_to_string(dir.join(".git/config")).unwrap_or_default();
    let heroku_remote = git_config.lines().position(|l| l.trim() == "[remote \"heroku\"]")
        .and_then(|i| git_config.lines().skip(i + 1).take_while(|l| !l.trim_start().starts_with('[')).find_map(|l| l.trim().strip_prefix("url = ").map(String::from)));
    let app_json = read_jsonc(&dir.join("app.json")).filter(|a| a.is_object() && !a["expo"].is_object());
    if heroku_remote.is_some() || (dir.join("Procfile").exists() && app_json.is_some()) {
        let hx = npm_tool(root, dir, "heroku", "heroku");
        let app = heroku_remote.as_deref().and_then(|u| u.rsplit('/').next()).map(|a| a.trim_end_matches(".git").to_string())
            .or_else(|| app_json.as_ref().and_then(|a| a["name"].as_str().map(String::from))).unwrap_or_else(|| dir_name(dir, "app"));
        let mut commands = vec![];
        if heroku_remote.is_some() { commands.push(cmd("Deploy", "git push heroku HEAD:main", true, true)); }
        commands.extend([cmd("Logs", format!("{hx} logs --tail"), false, false), cmd("Open", format!("{hx} open"), false, false), cmd("Console", format!("{hx} run bash"), false, false), cmd("Releases", format!("{hx} releases"), false, false)]);
        let file = if dir.join("app.json").exists() { dir.join("app.json") } else { dir.join("Procfile") };
        out.push(Target { id: id(Kind::Heroku), kind: Kind::Heroku, stack, name: app.clone(), dir: dir.into(), file,
            details: vec![("App".into(), app.clone())], environments: vec![], commands,
            dashboard: Some(if heroku_remote.is_some() { format!("https://dashboard.heroku.com/apps/{app}") } else { "https://dashboard.heroku.com/apps".into() }) });
    }

    // Supabase (supabase/config.toml): the local stack, migrations, edge functions and the linked project.
    // CLI 2 and 3 both accept these flags (`--linked` / `--local` are deprecated in 3, where the default target
    // became local, and removed in 4); `db push` and `functions deploy` change the linked project and ask first.
    let supabase = dir.join("supabase/config.toml");
    if supabase.exists() {
        let v = read_toml(&supabase).unwrap_or(Value::Null);
        let sx = npm_tool(root, dir, "supabase", "supabase");
        let studio = v["studio"]["port"].as_i64().unwrap_or(54323);
        let linked = std::fs::read_to_string(dir.join("supabase/.temp/project-ref")).ok().map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
        let mut details = vec![("Config".to_string(), format!("{folder}/supabase/config.toml"))];
        if let Some(r) = &linked { details.push(("Linked project".into(), r.clone())); }
        let mut commands = vec![
            cmd("Start", format!("{sx} start"), false, true), cmd("Stop", format!("{sx} stop"), false, false), cmd("Status", format!("{sx} status"), false, false),
            cmd("Studio", open_url(&format!("http://127.0.0.1:{studio}")), false, false),
            cmd("New migration", format!("{sx} migration new new_migration"), false, false), cmd("Migrations", format!("{sx} migration list"), false, false),
            cmd("DB reset (local)", format!("{sx} db reset"), false, false), cmd("DB push (remote)", format!("{sx} db push --linked"), true, false),
            cmd("Generate types", format!("{sx} gen types --lang typescript --local > database.types.ts"), false, false),
        ];
        if dir.join("supabase/functions").is_dir() { commands.push(cmd("Deploy functions", format!("{sx} functions deploy"), true, false)); }
        commands.push(cmd("Link", format!("{sx} link"), false, false));
        out.push(Target { id: id(Kind::Supabase), kind: Kind::Supabase, stack, name: v["project_id"].as_str().map(String::from).unwrap_or_else(|| dir_name(dir, "supabase")), dir: dir.into(), file: supabase,
            details, environments: vec![], commands,
            dashboard: Some(linked.map(|r| format!("https://supabase.com/dashboard/project/{r}")).unwrap_or_else(|| "https://supabase.com/dashboard".into())) });
    }

    // Convex (convex.json, or a convex/ folder with its generated code). Dev pushes to the personal dev deployment.
    if dir.join("convex.json").exists() || dir.join("convex/_generated").is_dir() {
        let cx = format!("{prep}{}", npm_tool(root, dir, "convex", "convex"));
        let scripted = read_jsonc(&dir.join("package.json")).and_then(|v| v["scripts"].as_object().cloned()).is_some_and(|m| m.values().any(|b| b.as_str().is_some_and(|b| b.contains("convex dev"))));
        let mut commands = vec![];
        if !scripted { commands.push(cmd("Dev", format!("{cx} dev"), false, true)); }
        commands.push(cmd("Deploy", format!("{cx} deploy"), true, scripted));
        commands.push(cmd("Dashboard", format!("{cx} dashboard"), false, false));
        let file = if dir.join("convex.json").exists() { dir.join("convex.json") } else { dir.join("convex") };
        out.push(Target { id: id(Kind::Convex), kind: Kind::Convex, stack, name: dir_name(dir, "convex"), dir: dir.into(), file,
            details: vec![("Functions".into(), format!("{folder}/convex"))], environments: vec![], commands, dashboard: Some("https://dashboard.convex.dev/".into()) });
    }

    // Docker Compose
    for file in ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"] {
        let path = dir.join(file);
        if !path.exists() { continue; }
        out.push(Target { id: id(Kind::Compose), kind: Kind::Compose, stack, name: dir.file_name().and_then(|n| n.to_str()).unwrap_or("stack").into(), dir: dir.into(), file: path,
            details: vec![("Config".into(), format!("{folder}/{file}"))], environments: vec![],
            commands: vec![cmd("Up", "docker compose up -d", false, true), cmd("Logs", "docker compose logs -f --tail 200", false, false), cmd("Status", "docker compose ps", false, false),
                // Stops and removes the stack's containers (and with them anything not in a volume): asks first.
                cmd("Down", "docker compose down", true, false)],
            dashboard: None });
        break;
    }

    // A package.json script that only runs a platform's own command (`"deploy": "wrangler deploy"`, `"dev":
    // "wrangler dev"`) is the same button twice: the platform's stays. A script that does more (builds first,
    // other flags on a non-deploy command) stays too.
    dedupe_platform_scripts(dir, &mut out[start_idx..]);

    // Flutter (pubspec.yaml with the flutter SDK) or a Dart package (pubspec.yaml).
    let pubspec = dir.join("pubspec.yaml");
    if pubspec.exists() {
        let text = std::fs::read_to_string(&pubspec).unwrap_or_default();
        let field = |k: &str| text.lines().find_map(|l| l.strip_prefix(k).map(|v| v.trim().trim_matches(['"', '\'']).to_string())).filter(|v| !v.is_empty());
        let flutter = is_flutter(dir);
        let mut details = vec![("Manifest".to_string(), format!("{folder}/pubspec.yaml")), ("Framework".into(), if flutter { "Flutter" } else { "Dart" }.into())];
        if let Some(v) = field("version:") { details.push(("Version".into(), v)); }
        let commands = if flutter {
            let mut c = vec![
                cmd("Run", "flutter run", false, false),
                cmd("Build APK", "flutter build apk", false, false),
                cmd("Build iOS", "flutter build ios", false, false),
                cmd("Build web", "flutter build web", false, false),
                cmd("Test", "flutter test", false, false),
                cmd("Install", "flutter pub get", false, false),
                cmd("Clean", "flutter clean", false, false),
            ];
            // The Runner projects aren't apps of their own (see skipped_children): open them from here.
            if dir.join("ios").is_dir() { c.push(cmd("Open iOS (Xcode)", "xed ios", false, false)); }
            c
        } else {
            vec![cmd("Run", "dart run", false, false), cmd("Test", "dart test", false, false), cmd("Install", "dart pub get", false, false)]
        };
        out.push(Target { id: id(Kind::Flutter), kind: Kind::Flutter, stack, name: field("name:").unwrap_or_else(|| dir_name(dir, "app")), dir: dir.into(), file: pubspec, details, environments: vec![], commands, dashboard: None });
    }

    // Unity (ProjectSettings/ProjectVersion.txt + Assets): opened in the editor of the project's version when
    // Unity Hub has it installed, else in Unity Hub; edit-mode tests run headless with that editor.
    let unity_version = dir.join("ProjectSettings/ProjectVersion.txt");
    if unity_version.is_file() && dir.join("Assets").is_dir() {
        let text = std::fs::read_to_string(&unity_version).unwrap_or_default();
        let version = text.lines().find_map(|l| l.strip_prefix("m_EditorVersion:")).map(|v| v.trim().to_string()).unwrap_or_default();
        let editor = if version.is_empty() { None } else {
            let candidates = if cfg!(target_os = "macos") { vec![format!("/Applications/Unity/Hub/Editor/{version}/Unity.app/Contents/MacOS/Unity")] }
                else if cfg!(windows) { vec![format!("C:\\Program Files\\Unity\\Hub\\Editor\\{version}\\Editor\\Unity.exe")] }
                else { dirs::home_dir().map(|h| h.join(format!("Unity/Hub/Editor/{version}/Editor/Unity")).display().to_string()).into_iter().collect() };
            candidates.into_iter().find(|c| Path::new(c).is_file())
        };
        let mut details = vec![("Project".to_string(), format!("{folder}/ProjectSettings")), ("Unity".into(), if version.is_empty() { "unknown version".into() } else { version.clone() })];
        if editor.is_none() && !version.is_empty() { details.push(("Editor".into(), "not installed in Unity Hub".into())); }
        let hub = if cfg!(target_os = "macos") { "open -a 'Unity Hub'" } else if cfg!(windows) { "start \"\" \"Unity Hub\"" } else { "unityhub" };
        let mut commands = match &editor {
            Some(e) => vec![cmd("Open in Unity", format!("'{e}' -projectPath ."), false, false),
                cmd("Test (Edit mode)", format!("'{e}' -batchmode -nographics -runTests -testPlatform EditMode -projectPath . -logFile -"), false, false),
                cmd("Test (Play mode)", format!("'{e}' -batchmode -runTests -testPlatform PlayMode -projectPath . -logFile -"), false, false)],
            None => vec![cmd("Open Unity Hub", hub, false, false)],
        };
        commands.push(cmd("Clear cache", remove_dirs(&["Library/ScriptAssemblies", "Library/Bee", "Temp", "Logs"]), false, false));
        let name = std::fs::read_to_string(dir.join("ProjectSettings/ProjectSettings.asset")).ok()
            .and_then(|t| t.lines().find_map(|l| l.trim().strip_prefix("productName:").map(|v| v.trim().to_string()))).filter(|n| !n.is_empty())
            .unwrap_or_else(|| dir_name(dir, "game"));
        out.push(Target { id: id(Kind::Unity), kind: Kind::Unity, stack, name, dir: dir.into(), file: unity_version, details, environments: vec![], commands, dashboard: None });
    }

    // Godot (project.godot): the editor binary is `godot` on PATH or the app bundle on macOS.
    let godot_cfg = dir.join("project.godot");
    if godot_cfg.is_file() {
        let text = std::fs::read_to_string(&godot_cfg).unwrap_or_default();
        let name = text.lines().find_map(|l| l.strip_prefix("config/name=")).map(|v| v.trim().trim_matches('"').to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| dir_name(dir, "game"));
        let godot = if on_path("godot") { "godot".to_string() } else if cfg!(target_os = "macos") && Path::new("/Applications/Godot.app").exists() { "/Applications/Godot.app/Contents/MacOS/Godot".into() } else { "godot".into() };
        let mut details = vec![("Project".to_string(), format!("{folder}/project.godot"))];
        if let Some(f) = text.lines().find_map(|l| l.strip_prefix("config/features=")) { details.push(("Godot".into(), f.trim_matches(|c| c == '[' || c == ']' || c == '"').replace("\", \"", ", "))); }
        let commands = vec![
            cmd("Run", format!("{godot} --path ."), false, false),
            cmd("Open editor", format!("{godot} --path . --editor"), false, false),
            cmd("Export (release)", format!("{godot} --headless --path . --export-release"), true, false),
        ];
        out.push(Target { id: id(Kind::Godot), kind: Kind::Godot, stack, name, dir: dir.into(), file: godot_cfg, details, environments: vec![], commands, dashboard: None });
    }

    // Unreal Engine (*.uproject): opened with the engine the file is associated with; builds live in the editor.
    let uproject = std::fs::read_dir(dir).ok().into_iter().flatten().flatten().map(|e| e.path()).find(|p| p.extension().and_then(|x| x.to_str()) == Some("uproject"));
    if let Some(up) = uproject {
        let file = up.file_name().and_then(|n| n.to_str()).unwrap_or("Game.uproject").to_string();
        let name = up.file_stem().and_then(|n| n.to_str()).unwrap_or("game").to_string();
        let mut details = vec![("Project".to_string(), format!("{folder}/{file}"))];
        if let Some(v) = read_jsonc(&up).and_then(|v| v["EngineAssociation"].as_str().map(String::from)) { details.push(("Engine".into(), v)); }
        let open = if cfg!(target_os = "macos") { format!("open '{file}'") } else if cfg!(windows) { format!("start \"\" \"{file}\"") } else { format!("xdg-open '{file}'") };
        let commands = vec![cmd("Open in Unreal Editor", open, false, false), cmd("Clear cache", remove_dirs(&["Intermediate", "DerivedDataCache", "Saved/Logs"]), false, false)];
        out.push(Target { id: id(Kind::Unreal), kind: Kind::Unreal, stack, name, dir: dir.into(), file: up, details, environments: vec![], commands, dashboard: None });
    }

    // Rails: Gemfile + config/application.rb.
    if dir.join("Gemfile").exists() && dir.join("config/application.rb").exists() {
        let commands = vec![
            cmd("Serve", "bin/rails server", false, false),
            cmd("Console", "bin/rails console", false, false),
            cmd("Migrate", "bin/rails db:migrate", true, false),
            cmd("Test", "bin/rails test", false, false),
            cmd("Install", "bundle install", false, false),
        ];
        out.push(Target { id: id(Kind::Rails), kind: Kind::Rails, stack, name: dir_name(dir, "app"), dir: dir.into(), file: dir.join("Gemfile"), details: vec![("Framework".into(), "Rails".into())], environments: vec![], commands, dashboard: None });
    }

    // .NET: a *.csproj / *.fsproj (runnable) or a *.sln.
    let project = ["csproj", "fsproj"].iter().find_map(|e| files_with_ext(dir, e, 1).pop());
    if let Some(file) = project.clone().or_else(|| files_with_ext(dir, "sln", 1).pop()) {
        let mut commands = vec![];
        if project.is_some() { commands.push(cmd("Run", "dotnet run", false, false)); }
        commands.extend([cmd("Build", "dotnet build", false, false), cmd("Test", "dotnet test", false, false), cmd("Install", "dotnet restore", false, false)]);
        let name = file.file_stem().and_then(|n| n.to_str()).unwrap_or("app").to_string();
        out.push(Target { id: id(Kind::DotNet), kind: Kind::DotNet, stack, name, details: vec![("Project".into(), format!("{folder}/{}", file.file_name().and_then(|n| n.to_str()).unwrap_or_default()))], dir: dir.into(), file, environments: vec![], commands, dashboard: None });
    }

    // Maven (pom.xml), with the wrapper when there is one.
    let pom = dir.join("pom.xml");
    if pom.exists() {
        let text = std::fs::read_to_string(&pom).unwrap_or_default();
        let mvn = if dir.join("mvnw").exists() { if cfg!(windows) { ".\\mvnw.cmd" } else { "./mvnw" } } else { "mvn" };
        let mut commands = vec![];
        if text.contains("spring-boot") { commands.push(cmd("Run", format!("{mvn} spring-boot:run"), false, false)); }
        commands.extend([cmd("Build", format!("{mvn} package"), false, false), cmd("Test", format!("{mvn} test"), false, false), cmd("Clean", format!("{mvn} clean"), false, false)]);
        let name = text.split("<artifactId>").nth(text.find("</parent>").map_or(1, |_| 2)).and_then(|t| t.split('<').next()).map(String::from).unwrap_or_else(|| dir_name(dir, "app"));
        out.push(Target { id: id(Kind::Maven), kind: Kind::Maven, stack, name, dir: dir.into(), file: pom, details: vec![("Manifest".into(), format!("{folder}/pom.xml"))], environments: vec![], commands, dashboard: None });
    }

    // Gradle (build.gradle(.kts) / settings.gradle(.kts)); modules below a Gradle root are built from there.
    let gradle = ["build.gradle.kts", "build.gradle", "settings.gradle.kts", "settings.gradle"].iter().map(|f| dir.join(f)).find(|p| p.exists());
    let nested_gradle = out[..start_idx].iter().any(|t| t.kind == Kind::Gradle && dir.starts_with(&t.dir));
    if let (Some(file), false) = (gradle, nested_gradle) {
        let text: String = ["build.gradle.kts", "build.gradle", "app/build.gradle.kts", "app/build.gradle"].iter().filter_map(|f| std::fs::read_to_string(dir.join(f)).ok()).collect();
        let gw = if dir.join("gradlew").exists() { if cfg!(windows) { ".\\gradlew.bat" } else { "./gradlew" } } else { "gradle" };
        let mut commands = vec![];
        if text.contains("com.android.application") {
            commands.push(cmd("Build debug APK", format!("{gw} assembleDebug"), false, false));
            commands.push(cmd("Install debug", format!("{gw} installDebug"), false, false));
        }
        if text.contains("org.springframework.boot") { commands.push(cmd("Run", format!("{gw} bootRun"), false, false)); }
        else if text.contains("application") && (text.contains("mainClass") || text.contains("id 'application'") || text.contains("id(\"application\")")) { commands.push(cmd("Run", format!("{gw} run"), false, false)); }
        commands.extend([cmd("Build", format!("{gw} build"), false, false), cmd("Test", format!("{gw} test"), false, false), cmd("Clean", format!("{gw} clean"), false, false)]);
        out.push(Target { id: id(Kind::Gradle), kind: Kind::Gradle, stack, name: dir_name(dir, "app"), details: vec![("Manifest".into(), format!("{folder}/{}", file.file_name().and_then(|n| n.to_str()).unwrap_or_default()))], dir: dir.into(), file, environments: vec![], commands, dashboard: None });
    }

    // Elixir (mix.exs); Phoenix when it depends on :phoenix.
    let mix = dir.join("mix.exs");
    if mix.exists() {
        let text = std::fs::read_to_string(&mix).unwrap_or_default();
        let phoenix = text.contains("{:phoenix,");
        let commands = if phoenix {
            vec![cmd("Serve", "mix phx.server", false, false), cmd("Migrate", "mix ecto.migrate", true, false), cmd("Test", "mix test", false, false), cmd("Install", "mix deps.get", false, false)]
        } else {
            vec![cmd("Run", "iex -S mix", false, false), cmd("Build", "mix compile", false, false), cmd("Test", "mix test", false, false), cmd("Install", "mix deps.get", false, false)]
        };
        let name = text.lines().find_map(|l| l.trim().strip_prefix("app: :").map(|a| a.trim_end_matches(',').to_string())).unwrap_or_else(|| dir_name(dir, "app"));
        out.push(Target { id: id(Kind::Elixir), kind: Kind::Elixir, stack, name, dir: dir.into(), file: mix, details: vec![("Framework".into(), if phoenix { "Phoenix" } else { "Elixir" }.into())], environments: vec![], commands, dashboard: None });
    }

    // Deno without tasks (deno.json(c) + main.ts): its tasks, when there are some, come with the scripts below.
    if let Some(df) = ["deno.json", "deno.jsonc"].iter().map(|f| dir.join(f)).find(|p| p.exists()) {
        let tasks = read_jsonc(&df).is_some_and(|v| v["tasks"].as_object().is_some_and(|m| !m.is_empty()));
        if !tasks && dir.join("main.ts").exists() {
            let commands = vec![cmd("Run", "deno run -A main.ts", false, false), cmd("Test", "deno test -A", false, false), cmd("Lint", "deno lint", false, false), cmd("Format", "deno fmt", false, false)];
            out.push(Target { id: id(Kind::Deno), kind: Kind::Deno, stack, name: dir_name(dir, "app"), dir: dir.into(), file: df, details: vec![("Entry".into(), "main.ts".into())], environments: vec![], commands, dashboard: None });
        }
    }

    // Plain PHP: index.php in a folder nothing else claimed and that isn't inside an app found above it
    // (WordPress and CodeIgniter keep index.php files in their subfolders). "Silence is golden" stubs don't count.
    let index = dir.join("index.php");
    let php_family = |k: Kind| matches!(k, Kind::Php | Kind::Laravel | Kind::WordPress | Kind::CodeIgniter | Kind::Symfony);
    // An app found above this folder (a build's dist-ssr/, a docker/ folder): what's here belongs to it. A root
    // that is only a folder of scripts doesn't count.
    let inside_app = |t: &Target| !t.kind.is_platform() && t.kind != Kind::Scripts && t.dir != dir;
    if index.exists() && !out[start_idx..].iter().any(|t| !t.kind.is_platform())
        && !out[..start_idx].iter().any(|t| (php_family(t.kind) || inside_app(t)) && dir.starts_with(&t.dir))
        && std::fs::metadata(&index).is_ok_and(|m| m.len() > 20) && !head(&index, 1024).to_lowercase().contains("silence is golden")
    {
        let mut commands = vec![cmd("Serve", "php -S 127.0.0.1:8000", false, false), cmd("Lint", php_lint(&[]), false, false)];
        if dir.join("tests").is_dir() { commands.push(cmd("Test", "vendor/bin/phpunit", false, false)); }
        out.push(Target { id: id(Kind::Php), kind: Kind::Php, stack, name: dir_name(dir, "site"), dir: dir.into(), file: index, details: vec![("Entry".into(), format!("{folder}/index.php"))], environments: vec![], commands, dashboard: None });
    }

    // Toolchain add-ons: they join the folder's app when it has one, or stand alone.
    let add_on = |out: &mut Vec<Target>, kind: Kind, file: PathBuf, commands: Vec<Command>| {
        if let Some(t) = out[start_idx..].iter_mut().find(|t| !t.kind.is_platform()) { t.commands.extend(commands); }
        else if out[..start_idx].iter().any(|t| inside_app(t) && dir.starts_with(&t.dir)) {}
        else { out.push(Target { id: id(kind), kind, stack, name: dir_name(dir, "app"), dir: dir.into(), file, details: vec![], environments: vec![], commands, dashboard: None }); }
    };
    // Docker: a Dockerfile without a compose file (that one is Docker Compose above).
    let compose = ["compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"].iter().any(|f| dir.join(f).exists());
    if dir.join("Dockerfile").exists() && !compose {
        // Image names are lowercase letters, digits and . _ -.
        let tag: String = dir_name(dir, "app").to_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') { c } else { '-' }).collect();
        add_on(out, Kind::Docker, dir.join("Dockerfile"), vec![
            cmd("Build image", format!("docker build -t {tag} ."), false, false),
            cmd("Run container", format!("docker run --rm -p 8080:8080 {tag}"), false, false),
        ]);
    }

    // Project shell scripts & Makefile in this folder: merge into existing toolchain target if present,
    // or create a single clean target so projects with just a start.sh or a Makefile work out of the box.
    let mut script_cmds: Vec<(PathBuf, Command)> = discover_scripts(dir);
    // A start.sh whose usage line lists subcommands ("Usage: ./start.sh [all|vite|server…]") gets them as their own commands.
    if let Ok(raw) = std::fs::read_to_string(dir.join("start.sh")) {
        if raw.contains("Usage: ./start.sh [all|vite|server") {
            let sp = dir.join("start.sh");
            script_cmds.push((sp.clone(), cmd("Start vite", "./start.sh vite", false, false)));
            script_cmds.push((sp.clone(), cmd("Start server", "./start.sh server", false, false)));
            script_cmds.push((sp, cmd("Stop", "./start.sh stop", false, false)));
        }
    }

    if !script_cmds.is_empty() {
        // Attach to the first non-platform target in this folder if one exists (e.g. Cargo, Node, Python, Xcode, Go)
        if let Some(existing) = out[start_idx..].iter_mut().find(|t| !t.kind.is_platform()) {
            for (_, sc) in script_cmds {
                if !existing.commands.iter().any(|c| c.label.eq_ignore_ascii_case(&sc.label)) {
                    existing.commands.push(sc);
                }
            }
        } else if dir != root && !script_cmds.iter().any(|(file, c)| is_launcher(file, &c.command)) {
            // A subfolder of loose maintenance scripts (backup.sh, mysql-check.sh…) is not an app.
        } else if dir != root && out[..start_idx].iter().any(|t| !t.kind.is_platform() && t.dir != root && dir.starts_with(&t.dir)) {
            // Nor is a script folder inside an app already found above it (backend/deploy beside backend's
            // go.mod): those scripts belong to that app. Parents are walked before children, so `out` has them.
            // The root is the project itself, so a nested script app under a root toolchain still gets its row.
        } else if dir != root && is_server_config_folder(dir) {
            // Nor a folder that carries server configuration (systemd units, nginx.conf, sudoers, postfix/…):
            // its scripts are copied to a server, not run here, whatever they are called.
        } else {
            let first_file = script_cmds[0].0.clone();
            let kind = Kind::Scripts;
            let name = dir.file_name().and_then(|n| n.to_str()).unwrap_or("project").to_string();
            let details = vec![(
                "Launcher".to_string(),
                script_cmds.iter().map(|(_, c)| c.command.clone()).collect::<Vec<_>>().join(", "),
            )];
            let commands = script_cmds.into_iter().map(|(_, c)| c).collect();
            out.push(Target { id: id(kind), kind, stack, name, dir: dir.into(), file: first_file, details, environments: vec![], commands, dashboard: None });
        }
    }

    // GitHub Actions (.github/workflows at the project root): workflow and run lists on the root's app, with gh.
    if dir == root && dir.join(".github/workflows").is_dir() && on_path("gh") {
        if let Some(t) = out[start_idx..].iter_mut().find(|t| !t.kind.is_platform()) {
            t.commands.push(cmd("Workflows (GitHub)", "gh workflow list", false, false));
            t.commands.push(cmd("Runs (GitHub)", "gh run list", false, false));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn python_without_pyproject_and_django() {
        let d = std::env::temp_dir().join(format!("parcel-py-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        std::fs::write(d.join("manage.py"), "").unwrap();
        std::fs::write(d.join("requirements.txt"), "Django==5.1\npytest\n").unwrap();
        let t = detect(&d).into_iter().find(|t| t.kind == Kind::Python).expect("python target");
        let cmds: Vec<&str> = t.commands.iter().map(|c| c.command.as_str()).collect();
        assert!(cmds.contains(&"python3 manage.py runserver"), "{cmds:?}");
        #[cfg(unix)] assert!(cmds.contains(&"python3 -m venv .venv && .venv/bin/pip install -r requirements.txt"), "{cmds:?}");
        assert!(t.commands.iter().any(|c| c.label == "Migrate" && c.production), "migrate asks first");
        assert!(cmds.contains(&"python3 -m pytest"), "{cmds:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn environment_picks_flags() {
        let t = Target { id: "x".into(), kind: Kind::Wrangler, stack: None, name: "api".into(), dir: "/tmp".into(), file: "/tmp/wrangler.toml".into(), details: vec![],
            environments: vec!["staging".into(), "production".into()],
            commands: vec![cmd("Deploy", "npx wrangler deploy", true, true), cmd("Deploy staging", "npx wrangler deploy --env staging", false, false), cmd("Dev", "npx wrangler dev", false, false), cmd("Who am I", "npx wrangler whoami", false, false)], dashboard: None };
        let s = with_env(&t, Some("staging"));
        let cmds: Vec<&str> = s.commands.iter().map(|c| c.command.as_str()).collect();
        assert_eq!(cmds, ["npx wrangler deploy --env staging", "npx wrangler dev --env staging", "npx wrangler whoami"]);
        assert!(!s.commands[0].production);
        assert!(with_env(&t, Some("production")).commands[0].production);
        assert_eq!(with_env(&t, None).commands.len(), 4);
    }

    #[test]
    fn loose_maintenance_scripts_are_not_an_app() {
        let d = std::env::temp_dir().join(format!("parcel-extras-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("extras")).unwrap();
        std::fs::create_dir_all(d.join("tenant")).unwrap();
        std::fs::write(d.join("extras/backup.sh"), "#!/bin/sh").unwrap();
        std::fs::write(d.join("extras/mysql-check.sh"), "#!/bin/sh").unwrap();
        std::fs::write(d.join("tenant/start.sh"), "#!/bin/sh").unwrap();
        let found = detect(&d);
        assert!(!found.iter().any(|t| t.dir.ends_with("extras")), "extras is not an app");
        assert!(found.iter().any(|t| t.dir.ends_with("tenant")), "a folder with start.sh is");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn game_engines() {
        let d = std::env::temp_dir().join(format!("parcel-games-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("shooter/ProjectSettings")).unwrap();
        std::fs::create_dir_all(d.join("shooter/Assets")).unwrap();
        std::fs::create_dir_all(d.join("shooter/Library/PackageCache/some.pkg")).unwrap();
        std::fs::write(d.join("shooter/ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.0.23f1\n").unwrap();
        std::fs::write(d.join("shooter/ProjectSettings/ProjectSettings.asset"), "PlayerSettings:\n  productName: Space Shooter\n").unwrap();
        std::fs::write(d.join("shooter/Library/PackageCache/some.pkg/package.json"), "{\"name\":\"junk\",\"scripts\":{\"build\":\"x\"}}").unwrap();
        std::fs::create_dir_all(d.join("platformer")).unwrap();
        std::fs::write(d.join("platformer/project.godot"), "[application]\nconfig/name=\"Platformer\"\nconfig/features=PackedStringArray(\"4.3\")\n").unwrap();
        std::fs::create_dir_all(d.join("racer")).unwrap();
        std::fs::write(d.join("racer/Racer.uproject"), "{ \"EngineAssociation\": \"5.4\" }").unwrap();
        let found = detect(&d);
        let unity = found.iter().find(|t| t.kind == Kind::Unity).expect("unity");
        assert_eq!(unity.name, "Space Shooter");
        assert!(unity.details.iter().any(|(_, v)| v == "6000.0.23f1"));
        assert!(!found.iter().any(|t| t.dir.to_string_lossy().contains("Library")), "Unity's Library is not walked");
        assert_eq!(found.iter().find(|t| t.kind == Kind::Godot).map(|t| t.name.as_str()), Some("Platformer"));
        let unreal = found.iter().find(|t| t.kind == Kind::Unreal).expect("unreal");
        assert_eq!(unreal.name, "Racer");
        assert!(unreal.details.iter().any(|(k, v)| k == "Engine" && v == "5.4"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn scripts_inside_an_app_are_not_another_app() {
        let d = std::env::temp_dir().join(format!("parcel-nested-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("backend/deploy")).unwrap();
        std::fs::write(d.join("backend/go.mod"), "module example.com/backend\n\ngo 1.22\n").unwrap();
        std::fs::write(d.join("backend/main.go"), "package main\n\nfunc main() {}\n").unwrap();
        std::fs::write(d.join("backend/deploy/install-asterisk.sh"), "#!/bin/bash\napt-get install -y foo\n").unwrap();
        let found = detect(&d);
        assert!(found.iter().any(|t| t.dir.ends_with("backend")), "backend is a Go app");
        assert!(!found.iter().any(|t| t.dir.ends_with("deploy")), "backend/deploy is not an app");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn server_scripts_are_not_launchers() {
        let d = std::env::temp_dir().join(format!("parcel-ops-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("ops")).unwrap();
        std::fs::create_dir_all(d.join("tenant")).unwrap();
        std::fs::write(d.join("ops/install.sh"), "set -e\nsystemctl restart nginx\n").unwrap();
        std::fs::write(d.join("tenant/start.sh"), "#!/bin/sh\nnpm run dev\n").unwrap();
        let found = detect(&d);
        assert!(!found.iter().any(|t| t.dir.ends_with("ops")), "server provisioning is not an app");
        assert!(found.iter().any(|t| t.dir.ends_with("tenant")), "a folder with start.sh is");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn discovers_scripts_make_just_task_and_procfile() {
        let d = std::env::temp_dir().join(format!("parcel-scripts-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("scripts")).unwrap();
        std::fs::write(d.join("setup.sh"), "#!/bin/sh").unwrap();
        std::fs::write(d.join("scripts/release.sh"), "#!/bin/sh").unwrap();
        std::fs::write(d.join("Makefile"), ".PHONY: build\nVAR := 1\nbuild: deps\n\tcc x\n%.o: %.c\n\tcc\nrun:\n\t./x\n").unwrap();
        std::fs::write(d.join("justfile"), "set shell := [\"bash\"]\ntest arg='x':\n  cargo test\n").unwrap();
        std::fs::write(d.join("Procfile"), "web: bin/rails server\n").unwrap();
        let cmds: Vec<String> = discover_scripts(&d).into_iter().map(|(_, c)| c.command).collect();
        for want in ["./setup.sh", "./scripts/release.sh", "make build", "make run", "just test", "bin/rails server"] {
            assert!(cmds.contains(&want.to_string()), "{want} missing from {cmds:?}");
        }
        assert!(!cmds.iter().any(|c| c.contains('%') || c.contains("VAR") || c == "just set"));
        // Run comes before setup, setup before the rest.
        assert!(cmds.iter().position(|c| c == "make run") < cmds.iter().position(|c| c == "./setup.sh"));
        let _ = std::fs::remove_dir_all(&d);
    }
    #[test]
    fn finds_wrangler_and_vercel_in_monorepo() {
        let root = std::env::temp_dir().join(format!("sc-deploy-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(root.join("workers/api")).unwrap();
        std::fs::write(root.join("workers/api/wrangler.toml"), "name = \"api\"\nmain = \"src/index.ts\"\nroutes = [{ pattern = \"api.example.com/*\" }]\n[[d1_databases]]\nbinding = \"DB\"\ndatabase_name = \"main\"\n[env.production]\nname = \"api-prod\"\n").unwrap();
        std::fs::write(root.join("vercel.json"), "{ \"framework\": \"nextjs\", }").unwrap();
        let t = detect(&root);
        assert_eq!(t.len(), 2);
        let w = t.iter().find(|t| t.kind == Kind::Wrangler).unwrap();
        assert_eq!(w.name, "api");
        assert_eq!(w.environments, vec!["production"]);
        assert!(w.details.iter().any(|(k, v)| k == "Routes" && v.contains("api.example.com")));
        // No package.json: a global wrangler, else a one-off npx that doesn't stop to ask.
        assert!(w.commands.iter().any(|c| (c.command == "wrangler deploy --env production" || c.command == "npx --yes wrangler deploy --env production") && c.production));
        assert!(t.iter().any(|t| t.kind == Kind::Vercel));
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn next_on_vercel_has_one_dev_button_that_installs_first() {
        let d = tree(&[("package.json", r#"{"name":"site","scripts":{"dev":"next dev","build":"next build"},"dependencies":{"next":"15"}}"#), ("vercel.json", "{}")]);
        let t = detect(&d);
        let vercel = t.iter().find(|t| t.kind == Kind::Vercel).unwrap();
        assert!(!vercel.commands.iter().any(|c| c.label == "Dev"), "the dev script is the dev server; `vercel dev` would be a second button");
        let node = t.iter().find(|t| t.kind == Kind::Node).unwrap();
        let dev = node.commands.iter().find(|c| c.label == "dev").unwrap();
        assert_eq!(dev.command, "npm install && npm run dev");
        std::fs::create_dir_all(d.join("node_modules")).unwrap();
        let t = detect(&d);
        let node = t.iter().find(|t| t.kind == Kind::Node).unwrap();
        assert_eq!(node.commands.iter().find(|c| c.label == "dev").unwrap().command, "npm run dev");
        std::fs::remove_dir_all(d).unwrap();
    }

    /// A temporary project from (path, contents) pairs; a path ending in `/` is an empty folder.
    fn tree(files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-t-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        for (name, body) in files {
            let p = d.join(name);
            if name.ends_with('/') { std::fs::create_dir_all(&p).unwrap(); continue; }
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        d
    }

    fn commands(t: &Target) -> Vec<&str> { t.commands.iter().map(|c| c.command.as_str()).collect() }

    #[test]
    fn package_manager_scripts_use_run() {
        let d = tree(&[
            ("package.json", r#"{"packageManager":"pnpm@10.1.0","scripts":{"deploy":"wrangler deploy","build":"vite build","postinstall":"x","prebuild":"y","preview":"vite preview","release:win":"electron-builder","db:reset":"z","deploy:staging":"w"}}"#),
            ("package-lock.json", "{}"), ("node_modules/", ""),
        ]);
        let t = detect(&d).into_iter().find(|t| t.kind == Kind::Node).unwrap();
        let c = commands(&t);
        assert!(c.contains(&"pnpm run deploy") && c.contains(&"pnpm run build") && c.contains(&"pnpm run preview"), "{c:?}");
        assert!(!c.iter().any(|c| c.contains("postinstall") || c.contains("prebuild")), "lifecycle scripts hidden: {c:?}");
        let prod = |k: &str| t.commands.iter().find(|c| c.label == k).unwrap().production;
        assert!(prod("deploy") && prod("release:win") && prod("db:reset") && !prod("deploy:staging") && !prod("build"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn go_cmd_layout() {
        let d = tree(&[("go.mod", "module example.com/tool\n"), ("cmd/aisw/main.go", "package main\nfunc main() {}\n"), ("cmd/lib/x.go", "package lib\n"), ("util.go", "package tool\n")]);
        let t = detect(&d).into_iter().find(|t| t.kind == Kind::Go).unwrap();
        let c = commands(&t);
        assert!(!c.contains(&"go run ."), "no main at the root: {c:?}");
        assert!(c.contains(&"go run ./cmd/aisw") && !c.iter().any(|c| c.contains("cmd/lib")), "{c:?}");
        #[cfg(unix)] assert!(c.contains(&"go build -o bin/aisw ./cmd/aisw"), "{c:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn cargo_workspace_runs_binaries_and_folds_libraries() {
        let d = tree(&[
            ("Cargo.toml", "[workspace]\nmembers = [\"crates/*\"]\n"),
            ("crates/app/Cargo.toml", "[package]\nname = \"app\"\nversion = \"0.1.0\"\n"), ("crates/app/src/main.rs", "fn main() {}"),
            ("crates/core/Cargo.toml", "[package]\nname = \"core-lib\"\nversion = \"0.1.0\"\n"), ("crates/core/src/lib.rs", ""),
        ]);
        let found = detect(&d);
        let cargo: Vec<&Target> = found.iter().filter(|t| t.kind == Kind::Cargo).collect();
        assert_eq!(cargo.len(), 1, "members fold into the workspace root: {:?}", cargo.iter().map(|t| &t.dir).collect::<Vec<_>>());
        let root = cargo.iter().find(|t| t.dir == d).unwrap();
        let c = commands(root);
        assert!(c.contains(&"cargo run -p app") && !c.contains(&"cargo run") && c.contains(&"cargo test --workspace"), "{c:?}");
        assert!(root.commands.iter().any(|c| c.command == "cargo update" && c.production));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wordpress_site_and_plugin() {
        let d = tree(&[
            ("wp-config.php", "<?php"), ("index.php", "<?php define('WP_USE_THEMES', true); require __DIR__ . '/wp-blog-header.php'; // long enough to look like a real entry point"),
            ("wp-includes/version.php", "<?php\n$wp_version = '6.9';\n"),
            ("wp-content/plugins/akismet/akismet.php", "<?php\n/*\nPlugin Name: Akismet\n*/"),
            ("wp-content/plugins/mine/mine.php", "<?php\n/**\n * Plugin Name: My Plugin\n * Version: 1.2\n */"),
            ("wp-content/plugins/mine/admin/index.php", "<?php // Silence is golden."),
            ("wp-content/plugins/mine/composer.json", r#"{"scripts":{"lint":"phpcs"}}"#),
            ("wp-content/plugins/mine/blocks/menu/menu.php", "<?php\n/* Plugin Name: Menu block */"),
            ("wp-content/plugins/contact-form-7/wp-contact-form-7.php", "<?php\n/*\nPlugin Name: Contact Form 7\n*/"),
            ("wp-content/plugins/hello.php", "<?php\n/*\nPlugin Name: Hello Dolly\n*/"),
            ("wp-content/themes/twentytwentyfive/style.css", "/*\nTheme Name: Twenty Twenty-Five\n*/"),
        ]);
        let found = detect(&d);
        let site = found.iter().find(|t| t.dir == d).unwrap();
        assert_eq!(site.kind, Kind::WordPress);
        assert!(site.details.iter().any(|(k, v)| k == "Version" && v == "6.9"));
        assert!(matches!(site.commands[0].command.as_str(), "wp server --port=8000" | "php -S 127.0.0.1:8000"));
        let plugin = found.iter().find(|t| t.dir.ends_with("mine")).expect("own plugin");
        assert_eq!((plugin.kind, plugin.name.as_str()), (Kind::WordPress, "My Plugin"));
        assert!(plugin.commands.iter().any(|c| c.label == "Lint") && plugin.commands.iter().any(|c| c.command == "composer run-script lint"));
        assert_eq!(found.len(), 2, "no stock or third-party plugins, no blocks inside a plugin, no index.php stubs: {:?}", found.iter().map(|t| &t.dir).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn codeigniter_3_and_4() {
        let d = tree(&[
            ("ci3/system/core/CodeIgniter.php", "<?php\n\tconst CI_VERSION = '3.1.13';\n"), ("ci3/application/config/config.php", "<?php"), ("ci3/index.php", "<?php"),
            ("ci3/composer.json", r#"{"require":{"php":">=5.4"}}"#),
            ("ci4/spark", "#!/usr/bin/env php"), ("ci4/app/Config/App.php", "<?php"),
        ]);
        let found = detect(&d);
        let ci3 = found.iter().find(|t| t.dir.ends_with("ci3")).unwrap();
        assert_eq!(ci3.kind, Kind::CodeIgniter);
        // CodeIgniter 4 from Composer without spark, and CodeIgniter 3 with its core from Composer.
        let ci4 = std::env::temp_dir().join(format!("parcel-ci4-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ci4.join("app/Config")).unwrap();
        std::fs::write(ci4.join("app/Config/App.php"), "<?php").unwrap();
        std::fs::write(ci4.join("composer.json"), r#"{"require":{"codeigniter4/framework":"^4.5"}}"#).unwrap();
        assert!(detect(&ci4).iter().any(|t| t.kind == Kind::CodeIgniter));
        let ci3c = std::env::temp_dir().join(format!("parcel-ci3c-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(ci3c.join("application/config")).unwrap();
        std::fs::create_dir_all(ci3c.join("vendor/codeigniter/framework/system/core")).unwrap();
        std::fs::write(ci3c.join("application/config/config.php"), "<?php").unwrap();
        std::fs::write(ci3c.join("vendor/codeigniter/framework/system/core/CodeIgniter.php"), "<?php").unwrap();
        assert!(detect(&ci3c).iter().any(|t| t.kind == Kind::CodeIgniter));
        let _ = (std::fs::remove_dir_all(&ci4), std::fs::remove_dir_all(&ci3c));
        assert!(ci3.details.iter().any(|(k, v)| k == "Version" && v == "3.1.13"));
        let c = commands(ci3);
        assert!(c.contains(&"php -S 127.0.0.1:8000 -t .") && c.contains(&"composer install") && !c.contains(&"composer update"), "{c:?}");
        let ci4 = found.iter().find(|t| t.dir.ends_with("ci4")).unwrap();
        assert!(commands(ci4).contains(&"php spark serve") && ci4.commands.iter().any(|c| c.command == "php spark migrate" && c.production));
        assert!(!found.iter().any(|t| t.kind == Kind::Php), "the composer.json belongs to CodeIgniter");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn plain_php_site() {
        let d = tree(&[("index.php", "<?php require 'config.php'; $page = $_GET['p'] ?? 'home'; include \"pages/$page.php\"; // a small site with its own router"), ("tests/", ""), ("pages/index.php", "<?php echo 'this subfolder is part of the site above, not a site of its own';")]);
        let found = detect(&d);
        assert_eq!(found.len(), 1);
        assert_eq!(found[0].kind, Kind::Php);
        let c = commands(&found[0]);
        assert!(c.contains(&"php -S 127.0.0.1:8000") && c.contains(&"vendor/bin/phpunit"), "{c:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn flutter_hides_runner_projects() {
        let d = tree(&[("pubspec.yaml", "name: astro\nversion: 1.0.0+1\ndependencies:\n  flutter:\n    sdk: flutter\n"), ("ios/Runner.xcodeproj/project.pbxproj", ""), ("macos/Runner.xcodeproj/project.pbxproj", ""), ("android/build.gradle", "")]);
        let found = detect(&d);
        assert_eq!(found.len(), 1, "{:?}", found.iter().map(|t| (&t.kind, &t.dir)).collect::<Vec<_>>());
        assert_eq!((found[0].kind, found[0].name.as_str()), (Kind::Flutter, "astro"));
        assert!(commands(&found[0]).contains(&"flutter build apk"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn expo_joins_the_node_target() {
        let d = tree(&[("package.json", r#"{"scripts":{"android":"expo run:android"},"dependencies":{"expo":"52"}}"#), ("yarn.lock", ""), ("eas.json", "{}"), ("android/build.gradle", "")]);
        let found = detect(&d);
        assert_eq!(found.len(), 1, "android/ is not an app");
        let c = commands(&found[0]);
        assert!(c.contains(&"npx expo start") && c.contains(&"npx expo run:ios") && !c.contains(&"npx expo run:android"), "{c:?}");
        assert!(found[0].commands.iter().any(|c| c.command == "npx expo start" && c.primary));
        assert!(found[0].commands.iter().any(|c| (c.command == "eas submit" || c.command == "npx --yes eas-cli submit") && c.production));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn tauri_has_no_cargo_target() {
        let d = tree(&[("package.json", r#"{"scripts":{"dev":"vite","tauri":"tauri"}}"#), ("src-tauri/tauri.conf.json", "{}"), ("src-tauri/Cargo.toml", "[package]\nname = \"tauri-app\"\n"), ("src-tauri/src/main.rs", "")]);
        let found = detect(&d);
        assert_eq!(found.len(), 1);
        let c = commands(&found[0]);
        assert!(c.contains(&"npm run tauri dev") && c.contains(&"npm run tauri build") && !c.contains(&"npm run tauri"), "{c:?}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn dockerfile_alone_or_with_an_app() {
        let d = tree(&[("Api Server/Dockerfile", "FROM scratch"), ("web/Dockerfile", "FROM node"), ("web/package.json", r#"{"scripts":{"dev":"vite"}}"#)]);
        let found = detect(&d);
        let api = found.iter().find(|t| t.dir.ends_with("Api Server")).unwrap();
        assert_eq!(api.kind, Kind::Docker);
        assert!(commands(api).contains(&"docker build -t api-server .") && !api.commands.iter().any(|c| c.primary));
        let web: Vec<&Target> = found.iter().filter(|t| t.dir.ends_with("web")).collect();
        assert_eq!(web.len(), 1);
        assert!(commands(web[0]).contains(&"docker build -t web ."));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn duplicate_script_labels() {
        let d = tree(&[("start.sh", "#!/bin/sh"), ("scripts/start.sh", "#!/bin/sh")]);
        let cmds: Vec<String> = discover_scripts(&d).into_iter().map(|(_, c)| c.command).collect();
        assert_eq!(cmds, ["./start.sh"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn netlify_prod_keeps_asking_in_any_context() {
        let t = Target { id: "n".into(), kind: Kind::Netlify, stack: None, name: "site".into(), dir: "/tmp".into(), file: "/tmp/netlify.toml".into(), details: vec![],
            environments: vec!["deploy-preview".into(), "production".into()],
            commands: vec![cmd("Deploy draft", "npx netlify deploy", false, true), cmd("Deploy production", "npx netlify deploy --prod", true, false)], dashboard: None };
        let s = with_env(&t, Some("deploy-preview"));
        assert!(!s.commands[0].production);
        assert!(s.commands[1].production && s.commands[1].command == "npx netlify deploy --prod --context deploy-preview");
    }

    fn find<'a>(found: &'a [Target], kind: Kind) -> &'a Target { found.iter().find(|t| t.kind == kind).unwrap_or_else(|| panic!("no {kind:?} in {:?}", found.iter().map(|t| t.kind).collect::<Vec<_>>())) }

    #[test]
    fn firebase_runs_firebase_tools_not_the_sdk() {
        // The web SDK as a dependency doesn't make `npx firebase` the CLI.
        let d = tree(&[("firebase.json", r#"{"hosting":{"public":"dist"}}"#), ("package.json", r#"{"dependencies":{"firebase":"11"}}"#), ("node_modules/", "")]);
        let f = find(&detect(&d), Kind::Firebase).clone();
        assert!(!commands(&f).iter().any(|c| c.starts_with("npx firebase ")), "{:?}", commands(&f));
        assert!(f.commands.iter().any(|c| c.label == "Deploy hosting" && c.production) && !f.commands.iter().any(|c| c.label == "Deploy functions"));
        std::fs::write(d.join("package.json"), r#"{"devDependencies":{"firebase-tools":"14"}}"#).unwrap();
        assert!(commands(find(&detect(&d), Kind::Firebase)).contains(&"npx firebase deploy"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn wrangler_scripts_are_not_doubled_and_pages_has_no_env() {
        let d = tree(&[
            ("worker/wrangler.jsonc", r#"{ "name": "api", "main": "src/index.ts", "env": { "staging": {} } }"#), ("worker/wrangler.toml", "name = \"old\"\n"),
            ("worker/package.json", r#"{"scripts":{"deploy":"wrangler deploy --minify","dev":"wrangler dev","ship":"npm run build && wrangler deploy","build":"tsc"},"devDependencies":{"wrangler":"4"}}"#),
            ("worker/pnpm-lock.yaml", ""), ("worker/node_modules/", ""),
            ("site/wrangler.toml", "name = \"site\"\npages_build_output_dir = \"dist\"\n[env.production]\n"),
        ]);
        let found = detect(&d);
        let w = find(&found, Kind::Wrangler);
        assert_eq!(w.name, "api", "wrangler.jsonc comes before wrangler.toml");
        let wc = commands(w);
        assert!(wc.contains(&"pnpm exec wrangler deploy") && wc.contains(&"pnpm exec wrangler deploy --env staging"), "{wc:?}");
        assert!(!w.commands.iter().any(|c| c.label == "Dev"), "the dev script is the dev server");
        let node = find(&found, Kind::Node);
        let nc = commands(node);
        assert!(!nc.contains(&"pnpm run deploy"), "same tool as the platform's Deploy: {nc:?}");
        assert!(nc.contains(&"pnpm run dev") && nc.contains(&"pnpm run ship") && nc.contains(&"pnpm run build"), "{nc:?}");
        let pages = find(&found, Kind::WranglerPages);
        assert!(pages.environments.is_empty() && !commands(pages).iter().any(|c| c.contains("--env")), "Pages takes --branch, not --env");
        assert!(commands(pages).iter().any(|c| c.ends_with("wrangler pages deploy dist")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn netlify_linked_folder_installs_before_building() {
        let d = tree(&[(".netlify/state.json", r#"{"siteId":"x"}"#), ("package.json", r#"{"scripts":{"build":"vite build"},"devDependencies":{"netlify-cli":"23"}}"#), ("package-lock.json", "{}")]);
        let n = find(&detect(&d), Kind::Netlify).clone();
        let c = commands(&n);
        assert!(c.contains(&"npm install && npx netlify deploy") && c.contains(&"npx netlify status") && c.contains(&"npm install && npx netlify dev"), "{c:?}");
        let mut t = n.clone();
        t.environments = vec!["staging".into(), "production".into()];
        let s = with_env(&t, Some("staging"));
        assert!(commands(&s).contains(&"npm install && npx netlify deploy --context branch:staging") && commands(&s).contains(&"npx netlify status"), "{:?}", commands(&s));
        assert!(commands(&with_env(&t, Some("production"))).contains(&"npm install && npx netlify deploy --prod --context production"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn supabase_is_its_own_platform() {
        let d = tree(&[
            ("supabase/config.toml", "project_id = \"shop\"\n[studio]\nport = 54400\n"), ("supabase/functions/hello/index.ts", ""), ("supabase/.temp/project-ref", "abcd1234\n"),
            ("package.json", r#"{"scripts":{"dev":"vite"},"devDependencies":{"supabase":"2"}}"#), ("node_modules/", ""),
        ]);
        let found = detect(&d);
        let s = find(&found, Kind::Supabase);
        assert!(s.kind.is_platform() && s.name == "shop");
        let prod = |cmd: &str| s.commands.iter().find(|c| c.command == cmd).unwrap_or_else(|| panic!("{cmd} missing: {:?}", commands(s))).production;
        assert!(prod("npx supabase db push --linked") && prod("npx supabase functions deploy") && !prod("npx supabase db reset") && !prod("npx supabase start"));
        assert!(commands(s).iter().any(|c| c.ends_with("http://127.0.0.1:54400")));
        assert_eq!(s.dashboard.as_deref(), Some("https://supabase.com/dashboard/project/abcd1234"));
        assert!(!found.iter().any(|t| t.dir.ends_with("functions") || t.dir.ends_with("hello")), "supabase/ belongs to the CLI");
        assert!(!commands(find(&found, Kind::Node)).iter().any(|c| c.contains("supabase")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn prisma_and_drizzle_join_the_node_target() {
        let d = tree(&[
            ("package.json", r#"{"scripts":{"db:generate":"drizzle-kit generate"},"prisma":{"seed":"tsx prisma/seed.ts"},"devDependencies":{"prisma":"6","drizzle-kit":"0.31"}}"#),
            ("prisma/schema.prisma", ""), ("drizzle.config.ts", "export default {}"), ("node_modules/", ""),
        ]);
        let node = find(&detect(&d), Kind::Node).clone();
        let prod = |cmd: &str| node.commands.iter().find(|c| c.command == cmd).unwrap_or_else(|| panic!("{cmd} missing: {:?}", commands(&node))).production;
        assert!(prod("npx prisma db push") && !prod("npx prisma db seed") && prod("npx prisma migrate deploy") && !prod("npx prisma migrate dev"));
        assert!(prod("npx drizzle-kit push") && prod("npx drizzle-kit migrate") && !prod("npx drizzle-kit studio"));
        assert!(!commands(&node).contains(&"npx drizzle-kit generate"), "the db:generate script already runs it");
        // No seed configured, no Seed button.
        std::fs::write(d.join("package.json"), r#"{"devDependencies":{"prisma":"6"}}"#).unwrap();
        assert!(!commands(find(&detect(&d), Kind::Node)).iter().any(|c| c.ends_with("db seed")));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn railway_heroku_and_convex() {
        let d = tree(&[
            ("api/railway.toml", "[deploy]\n"),
            ("worker/Procfile", "worker: node index.js\n"), ("worker/app.json", r#"{"name":"jobs"}"#),
            ("web/Procfile", "web: npm start\n"), ("web/app.json", r#"{"expo":{"name":"x"}}"#),
            ("site/.git/config", "[core]\n\tbare = false\n[remote \"heroku\"]\n\turl = https://git.heroku.com/shop-prod.git\n\tfetch = +refs/heads/*:refs/remotes/heroku/*\n"),
            ("app/convex.json", "{}"), ("app/package.json", r#"{"scripts":{"dev":"npm-run-all dev:*","dev:backend":"convex dev"},"dependencies":{"convex":"1"}}"#), ("app/node_modules/", ""),
        ]);
        let found = detect(&d);
        let r = find(&found, Kind::Railway);
        assert!(r.commands.iter().any(|c| c.command.ends_with(" up") && c.production && c.primary), "{:?}", commands(r));
        let jobs = found.iter().find(|t| t.kind == Kind::Heroku && t.dir.ends_with("worker")).unwrap();
        assert!(jobs.name == "jobs" && !jobs.commands.iter().any(|c| c.label == "Deploy"), "no remote, nothing to push to");
        assert!(!found.iter().any(|t| t.kind == Kind::Heroku && t.dir.ends_with("web")), "Expo's app.json is not Heroku's");
        let site = found.iter().find(|t| t.kind == Kind::Heroku && t.dir.ends_with("site")).unwrap();
        assert_eq!(site.name, "shop-prod");
        assert!(site.commands.iter().any(|c| c.command == "git push heroku HEAD:main" && c.production && c.primary));
        let c = find(&found, Kind::Convex);
        assert!(!c.commands.iter().any(|c| c.label == "Dev"), "dev:backend runs convex dev");
        assert!(c.commands.iter().any(|c| c.command == "npx convex deploy" && c.production && c.primary));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn bare_commands() {
        assert_eq!(bare_command("pnpm install && pnpm exec wrangler deploy"), "wrangler deploy");
        assert_eq!(bare_command("npx --yes firebase-tools deploy --only hosting"), "firebase deploy --only hosting");
        assert_eq!(bare_command("netlify-cli"), "netlify");
        assert_eq!(bare_command("vercel  --prod"), "vercel --prod");
    }
}
