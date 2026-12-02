//! Finds a project's own app icon from what the project itself says, instead of a fixed list of paths.
//!
//! In order:
//! 1. Declared icons: Tauri / cargo-bundle / electron-builder / Expo config, icon files that the build
//!    scripts (`bundle.sh`, Makefile, `project.yml`, fastlane...) refer to, web app manifests and
//!    `<link rel="icon">` in index.html.
//! 2. An Xcode `AppIcon.appiconset` (the light, largest image from its Contents.json).
//! 3. Otherwise, a walk through the project for files whose name says they are the icon: named after
//!    the project, `icon`, `app-icon`, `ic_launcher`, `apple-touch-icon`, `favicon`, `logo`. Shallower
//!    and larger wins. Third-party logos (`trendyol-logo.png`), banners and sprites don't qualify.
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Folders never searched: dependencies, build output, caches, VCS and editor data.
const SKIP: &[&str] = &["node_modules", "target", "vendor", "Pods", "build", "DerivedData", "out", "coverage", "tmp", "temp", "cache", "storage",
    "venv", "__pycache__", "bower_components", "jspm_packages", "Carthage", "xcuserdata", "screenshots", "test", "tests", "fixtures", "docs"];

fn skipped(name: &str) -> bool {
    name.starts_with('.') || SKIP.contains(&name) || name.starts_with("dist") || name.ends_with(".app") || name.ends_with(".xcarchive")
}

const CONVENTIONS: &[&str] = &[
    "app/icon.svg", "src/app/icon.svg", "app/icon.png", "src/app/icon.png", "app/apple-icon.png", "src/app/apple-icon.png",
    "src-tauri/icons/icon.png", "src-tauri/icons/128x128@2x.png", "src-tauri/icons/icon.icns",
    "public/apple-touch-icon.png", "static/apple-touch-icon.png", "public/icon.svg", "public/favicon.svg", "static/favicon.svg",
    "public/icon.png", "public/favicon.png", "static/favicon.png", "icon.png", "icon.svg",
    "app/favicon.ico", "src/app/favicon.ico", "public/favicon.ico", "static/favicon.ico", "favicon.ico",
];

#[derive(Debug)]
struct Candidate { rank: u8, depth: u8, size: u32, path: PathBuf }

impl Candidate {
    fn key(&self) -> (u8, std::cmp::Reverse<u8>, u32) { (self.rank, std::cmp::Reverse(self.depth), self.size) }
}

/// Usable image: an existing PNG / ICO / SVG / ICNS, roughly square, at least 32 px. Its pixel size (0 if unknown).
fn usable(path: &Path) -> Option<u32> {
    if !path.is_file() { return None; }
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    match ext.as_str() {
        "png" | "ico" | "jpg" | "jpeg" | "webp" => {
            let (w, h) = image::image_dimensions(path).ok()?;
            (w >= 32 && w.max(h) as f32 / w.min(h).max(1) as f32 <= 1.1).then_some(w.min(h))
        }
        "svg" => Some(1024),
        "icns" if cfg!(target_os = "macos") => Some(1024),
        _ => None,
    }
}

fn depth_of(root: &Path, path: &Path) -> u8 {
    path.strip_prefix(root).map(|p| p.components().count().saturating_sub(1).min(255) as u8).unwrap_or(9)
}

/// Every usable icon found, best first (see the module notes for the order).
pub fn candidates(dir: &Path) -> Vec<PathBuf> {
    let names = project_names(dir);
    let mut found: Vec<Candidate> = vec![];
    let add = |found: &mut Vec<Candidate>, rank: u8, path: PathBuf| {
        let path = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some(size) = usable(&path) { found.push(Candidate { rank, depth: depth_of(dir, &path), size, path }); }
    };

    declared(dir, &names, &mut |rank, p| add(&mut found, rank, p));
    if let Some(p) = xcode_app_icon(dir) { add(&mut found, 70, p); }
    // Framework conventions: Next.js `app/icon`, `public/favicon`, Tauri's generated icons.
    for f in CONVENTIONS { add(&mut found, 65, dir.join(f)); }
    if found.is_empty() { walk(dir, &names, &mut |rank, p| add(&mut found, rank, p)); }
    found.sort_by_key(|c| std::cmp::Reverse(c.key()));
    let mut out: Vec<PathBuf> = vec![];
    for c in found { if !out.contains(&c.path) { out.push(c.path); } }
    out
}

// ───────────────────────────── declared ─────────────────────────────

fn read_json(path: &Path) -> Option<Value> { serde_json::from_slice(&std::fs::read(path).ok()?).ok() }

/// Paths a config lists for its icon; a path without an extension (electron-builder's `build/icon`) is tried with the usual ones.
fn with_exts(base: &Path, rel: &str, out: &mut Vec<PathBuf>) {
    let rel = rel.trim_start_matches("./");
    let p = base.join(rel);
    if p.extension().is_some() { out.push(p); } else { for e in ["icns", "png", "svg", "ico"] { out.push(p.with_extension(e)); } }
}

fn declared(dir: &Path, names: &[String], add: &mut dyn FnMut(u8, PathBuf)) {
    let mut listed: Vec<PathBuf> = vec![];

    // Tauri: bundle.icon in tauri.conf.json (v1: tauri.bundle.icon), paths relative to the config.
    for conf in ["src-tauri/tauri.conf.json", "tauri.conf.json", "src-tauri/Tauri.toml"] {
        let path = dir.join(conf);
        let Some(v) = read_json(&path) else { continue };
        let base = path.parent().unwrap_or(dir);
        for icons in [&v["bundle"]["icon"], &v["tauri"]["bundle"]["icon"]] {
            for i in icons.as_array().into_iter().flatten().filter_map(Value::as_str) { with_exts(base, i, &mut listed); }
        }
    }

    // cargo-bundle: [package.metadata.bundle] icon = ["..."].
    if let Ok(text) = std::fs::read_to_string(dir.join("Cargo.toml")) {
        let mut in_bundle = false;
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') { in_bundle = line == "[package.metadata.bundle]"; continue; }
            if in_bundle && line.starts_with("icon") {
                for part in line.split('"').skip(1).step_by(2) { with_exts(dir, part, &mut listed); }
            }
        }
    }

    // electron-builder (package.json build.icon, build.mac.icon...) and Expo / React Native (app.json expo.icon).
    if let Some(v) = read_json(&dir.join("package.json")) {
        for i in [&v["build"]["icon"], &v["build"]["mac"]["icon"], &v["build"]["win"]["icon"], &v["build"]["linux"]["icon"], &v["icon"]].into_iter().filter_map(Value::as_str) {
            with_exts(dir, i, &mut listed);
        }
    }
    for conf in ["app.json", "app.config.json"] {
        if let Some(v) = read_json(&dir.join(conf)) {
            for i in [&v["expo"]["icon"], &v["expo"]["ios"]["icon"], &v["icon"]].into_iter().filter_map(Value::as_str) { with_exts(dir, i, &mut listed); }
        }
    }
    for p in listed { add(100, p); }

    // Icon files that build and packaging scripts refer to (bundle.sh, Makefile, project.yml, fastlane, *.spec...).
    let mut scripts: Vec<PathBuf> = vec![];
    for sub in [".", "scripts", "packaging", "fastlane", "build", "tools"] {
        let Ok(rd) = std::fs::read_dir(dir.join(sub)) else { continue };
        for e in rd.flatten().take(80) {
            let p = e.path();
            let n = e.file_name().to_string_lossy().to_lowercase();
            let script = matches!(p.extension().and_then(|x| x.to_str()), Some("sh" | "yml" | "yaml" | "spec" | "toml" | "ps1" | "iss" | "nsi" | "mk" | "py"))
                || matches!(n.as_str(), "makefile" | "justfile" | "fastfile" | "appfile" | "taskfile");
            if script && p.is_file() && std::fs::metadata(&p).is_ok_and(|m| m.len() < 256 * 1024) { scripts.push(p); }
        }
    }
    for script in scripts {
        let Ok(text) = std::fs::read_to_string(&script) else { continue };
        for token in text.split(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '=' | '(' | ')' | ',' | '[' | ']' | '{' | '}' | '`')) {
            let lower = token.to_lowercase();
            if !(lower.ends_with(".icns") || lower.ends_with(".png") || lower.ends_with(".ico") || lower.ends_with(".svg")) { continue; }
            let file = lower.rsplit('/').next().unwrap_or(&lower);
            if !(file.contains("icon") || names.iter().any(|n| flat(file).starts_with(n.as_str()))) { continue; }
            // `$ROOT/assets/x.icns`, `./assets/x.icns`, `assets/x.icns`: try the path from each component on.
            let parts: Vec<&str> = token.split('/').collect();
            let base = script.parent().unwrap_or(dir);
            for start in 0..parts.len() {
                let rel = parts[start..].join("/");
                if rel.is_empty() || rel.contains('$') { continue; }
                let hit = [dir.join(&rel), base.join(&rel)].into_iter().find(|p| p.is_file());
                if let Some(p) = hit { add(95, p); break; }
            }
        }
    }

    // Web: app manifests and <link rel="icon"> in index pages near the top.
    let mut web: Vec<PathBuf> = vec![];
    collect(dir, 3, &mut |p, name| {
        if matches!(name, "manifest.json" | "site.webmanifest" | "manifest.webmanifest") || name.ends_with(".webmanifest") || name == "index.html" { web.push(p.to_path_buf()); }
    });
    for file in web {
        let base = file.parent().unwrap_or(dir).to_path_buf();
        if file.extension().is_some_and(|e| e == "html") {
            let Ok(text) = std::fs::read_to_string(&file) else { continue };
            for tag in text.split('<').filter(|t| t.starts_with("link")) {
                let rel = attr(tag, "rel").unwrap_or_default().to_lowercase();
                if !(rel.contains("icon")) { continue; }
                let Some(href) = attr(tag, "href") else { continue };
                if href.contains("://") || href.starts_with("data:") || href.contains("{{") || href.contains("<?") { continue; }
                let rank = if rel.contains("apple-touch") { 85 } else { 80 };
                add(rank, resolve_web(dir, &base, &href));
            }
        } else if let Some(v) = read_json(&file) {
            for icon in v["icons"].as_array().into_iter().flatten() {
                let Some(src) = icon["src"].as_str() else { continue };
                if icon["purpose"].as_str().is_some_and(|p| p.contains("maskable") && !p.contains("any")) { continue; }
                add(90, resolve_web(dir, &base, src));
            }
        }
    }
}

fn attr(tag: &str, name: &str) -> Option<String> {
    let i = tag.find(&format!("{name}="))? + name.len() + 1;
    let rest = &tag[i..];
    let q = rest.chars().next()?;
    if q == '"' || q == '\'' { rest[1..].split(q).next().map(String::from) } else { rest.split(|c: char| c.is_whitespace() || c == '>').next().map(String::from) }
}

/// A web path: relative to the page, or from the site root (the page's folder, `public/` or `static/`).
fn resolve_web(root: &Path, base: &Path, href: &str) -> PathBuf {
    let href = href.split(['?', '#']).next().unwrap_or(href);
    if let Some(abs) = href.strip_prefix('/') {
        for r in [base.to_path_buf(), base.join("public"), base.join("static"), root.join("public"), root.join("static")] {
            let p = r.join(abs);
            if p.is_file() { return p; }
        }
        base.join(abs)
    } else { base.join(href) }
}

// ───────────────────────────── Xcode ─────────────────────────────

/// The light, largest image of an Xcode `AppIcon.appiconset`, up to five folders deep.
fn xcode_app_icon(dir: &Path) -> Option<PathBuf> {
    let mut sets = vec![];
    let mut stack = vec![(dir.to_path_buf(), 0u8)];
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if !p.is_dir() || skipped(&name) { continue; }
            if name == "AppIcon.appiconset" { sets.push((depth, p)); continue; }
            if name.ends_with(".xcassets") { stack.push((p, depth)); } else if depth < 5 { stack.push((p, depth + 1)); }
        }
    }
    sets.sort();
    sets.into_iter().find_map(|(_, set)| {
        let images: Vec<(u32, PathBuf)> = read_json(&set.join("Contents.json"))
            .map(|v| v["images"].as_array().cloned().unwrap_or_default()).unwrap_or_default().iter()
            .filter(|i| i["appearances"].is_null())
            .filter_map(|i| {
                let file = set.join(i["filename"].as_str()?);
                let size: f32 = i["size"].as_str().and_then(|s| s.split('x').next()?.parse().ok()).unwrap_or(0.);
                let scale: f32 = i["scale"].as_str().and_then(|s| s.trim_end_matches('x').parse().ok()).unwrap_or(1.);
                file.is_file().then_some(((size * scale) as u32, file))
            }).collect();
        images.into_iter().max_by_key(|(s, _)| *s).map(|(_, p)| p).or_else(|| {
            std::fs::read_dir(&set).ok()?.flatten().map(|e| e.path())
                .filter(|f| f.extension().is_some_and(|x| x == "png"))
                .filter(|f| { let n = f.to_string_lossy().to_lowercase(); !n.contains("dark") && !n.contains("tinted") })
                .max_by_key(|f| std::fs::metadata(f).map(|m| m.len()).unwrap_or(0))
        })
    })
}

// ───────────────────────────── walk ─────────────────────────────

fn flat(s: &str) -> String { s.chars().filter(|c| c.is_alphanumeric()).collect::<String>().to_lowercase() }

/// The name of an icon file without sizes, scales and variants: `Parcel-1024@2x` → `parcel`, `icon-512-maskable` → `icon`.
fn base_name(stem: &str) -> String {
    const VARIANT: &[&str] = &["dark", "light", "tinted", "maskable", "mac", "macos", "ios", "android", "round", "rounded", "square", "foreground", "background", "source", "src", "large", "small", "default", "precomposed"];
    stem.to_lowercase().split(['-', '_', '@', '.', ' ']).filter(|t| {
        !t.is_empty() && !t.chars().all(|c| c.is_ascii_digit()) && !VARIANT.contains(t)
            && !(t.contains('x') && t.split('x').all(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit())))
            && !(t.ends_with('x') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()) && t.len() > 1)
    }).collect()
}

/// Rank of a file name as the project's icon, or None when the name says it is something else.
fn name_rank(stem: &str, names: &[String]) -> Option<u8> {
    let b = base_name(stem);
    if b.is_empty() { return None; }
    if names.iter().any(|n| b == *n || b == format!("{n}icon") || b == format!("{n}appicon") || b == format!("{n}logo")) { return Some(60); }
    Some(match b.as_str() {
        "appicon" | "applicationicon" | "iclauncher" | "launchericon" | "iconapp" => 55,
        "icon" | "brandicon" | "appicons" | "icons" | "iconsource" => 50,
        "appletouchicon" | "appleicon" => 45,
        "favicon" => 40,
        "logo" | "applogo" | "brandmark" | "logomark" | "mark" => 30,
        _ => return None,
    })
}

/// Visits files up to `max_depth` folders deep, skipping dependency and build folders (at most a few thousand entries).
fn collect(dir: &Path, max_depth: u8, f: &mut dyn FnMut(&Path, &str)) {
    let mut stack = vec![(dir.to_path_buf(), 0u8)];
    let mut budget = 6000usize;
    while let Some((d, depth)) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            if budget == 0 { return; }
            budget -= 1;
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() { if depth < max_depth && !skipped(&name) { stack.push((e.path(), depth + 1)); } } else { f(&e.path(), &name); }
        }
    }
}

fn walk(dir: &Path, names: &[String], add: &mut dyn FnMut(u8, PathBuf)) {
    collect(dir, 4, &mut |p, name| {
        let Some((stem, ext)) = name.rsplit_once('.') else { return };
        if !matches!(ext.to_lowercase().as_str(), "png" | "ico" | "svg" | "icns") { return; }
        // A folder named after icons (assets/icon/, res/mipmap-*/) is a hint, but only for icon-like names.
        if let Some(rank) = name_rank(stem, names) { add(rank, p.to_path_buf()); }
    });
}

/// Names the project goes by: its folder, and the package name in Cargo.toml / package.json / pyproject.toml.
pub fn project_names(dir: &Path) -> Vec<String> {
    let norm = |s: &str| flat(s.rsplit('/').next().unwrap_or(s));
    let mut names = vec![];
    if let Some(n) = dir.file_name() { names.push(norm(&n.to_string_lossy())); }
    for file in ["Cargo.toml", "pyproject.toml"] {
        let Ok(text) = std::fs::read_to_string(dir.join(file)) else { continue };
        let mut section = String::new();
        for line in text.lines().map(str::trim) {
            if line.starts_with('[') { section = line.to_string(); continue; }
            if matches!(section.as_str(), "[package]" | "[package.metadata.bundle]" | "[project]" | "[tool.poetry]") && line.starts_with("name") {
                if let Some(v) = line.split('"').nth(1) { names.push(norm(v)); }
            }
        }
    }
    if let Some(v) = read_json(&dir.join("package.json")) {
        for n in [&v["name"], &v["productName"], &v["build"]["productName"]].into_iter().filter_map(Value::as_str) { names.push(norm(n)); }
    }
    names.retain(|n| n.len() >= 3 && !matches!(n.as_str(), "www" | "app" | "web" | "src" | "site" | "public" | "html"));
    names.sort();
    names.dedup();
    names
}

#[cfg(test)]
mod tests {
    fn find(dir: &Path) -> Option<PathBuf> { candidates(dir).into_iter().next() }
    use super::*;

    fn png(path: &Path, w: u32, h: u32) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        image::RgbaImage::from_pixel(w, h, image::Rgba([20, 90, 200, 255])).save(path).unwrap();
    }

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-appicon-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn names_without_sizes_and_variants() {
        assert_eq!(base_name("Parcel-1024@2x"), "parcel");
        assert_eq!(base_name("icon-512-maskable"), "icon");
        assert_eq!(base_name("apple-touch-icon-180x180"), "appletouchicon");
        assert_eq!(base_name("AppIcon-mac-64"), "appicon");
        assert_eq!(name_rank("trendyol-square-logo", &[]), None);
        assert_eq!(name_rank("ui-icons_777777_256x240", &[]), None);
    }

    #[test]
    fn named_after_the_package_beats_generic_files() {
        let d = tmp();
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"parcel\"\n").unwrap();
        png(&d.join("assets/Parcel-128.png"), 128, 128);
        png(&d.join("assets/Parcel-1024.png"), 1024, 1024);
        png(&d.join("assets/banner.png"), 1200, 600);
        png(&d.join("assets/integrations/shop-logo.png"), 256, 256);
        assert_eq!(find(&d), Some(d.join("assets/Parcel-1024.png").canonicalize().unwrap()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn build_script_reference_wins() {
        let d = tmp();
        png(&d.join("assets/icon-1024.png"), 1024, 1024);
        png(&d.join("assets/brand/app-mark.png"), 256, 256);
        png(&d.join("packaging/app-icon.png"), 256, 256);
        std::fs::write(d.join("bundle.sh"), "cp \"$ROOT/packaging/app-icon.png\" \"$APP/Contents/Resources/\"\n").unwrap();
        assert_eq!(find(&d), Some(d.join("packaging/app-icon.png").canonicalize().unwrap()));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn web_manifest_and_xcode() {
        let d = tmp();
        png(&d.join("public/img/pwa-512.png"), 512, 512);
        png(&d.join("public/favicon.png"), 64, 64);
        std::fs::write(d.join("public/manifest.json"), r#"{"icons":[{"src":"/img/pwa-512.png","sizes":"512x512"}]}"#).unwrap();
        assert_eq!(find(&d), Some(d.join("public/img/pwa-512.png").canonicalize().unwrap()));

        let x = tmp();
        let set = x.join("App/App/App/Assets.xcassets/AppIcon.appiconset");
        png(&set.join("icon.png"), 1024, 1024);
        png(&set.join("icon-dark.png"), 1024, 1024);
        std::fs::write(set.join("Contents.json"), r#"{"images":[{"filename":"icon.png","idiom":"universal","size":"1024x1024"},{"appearances":[{"appearance":"luminosity","value":"dark"}],"filename":"icon-dark.png","size":"1024x1024"}]}"#).unwrap();
        assert_eq!(find(&x), Some(set.join("icon.png").canonicalize().unwrap()));
        let _ = std::fs::remove_dir_all(&d);
        let _ = std::fs::remove_dir_all(&x);
    }
}

