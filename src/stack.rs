//! What a project is built with (Laravel, Next.js, Cargo, Cloudflare Workers…), read from the files
//! in its folder. Used to show the matching icon next to projects and deploy targets.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stack {
    Expo, Tauri, Electron, Capacitor,
    Laravel, Next, Nuxt, Astro, Svelte, Angular, Gatsby, Remix, ReactRouter, Solid, Qwik, Eleventy, Docusaurus, VitePress, Nest,
    Hono, Express, Fastify, Vue, React,
    Django, FastApi, Flask, Flutter, Android, Phoenix,
    CloudflareWorkers, Rust, Go, Vite, Deno, Bun, Node, Python, Ruby, Elixir, Dart, Swift, Gradle, Java, Php, Docker,
}

impl Stack {
    /// File in the bundled Symbol Icons theme (`icons/files/<name>.svg`).
    pub fn icon(self) -> &'static str {
        use Stack::*;
        match self {
            Expo => "expo", Tauri => "tauri", Electron => "electron", Capacitor => "capacitor",
            Remix => "remix", ReactRouter => "react-router", Solid => "solid", Qwik => "qwik", Eleventy => "eleventy", Docusaurus => "docusaurus", VitePress => "vitepress",
            Hono => "hono", Express => "express", Fastify => "fastify", Django => "django", FastApi => "fastapi", Flask => "flask",
            Flutter => "flutter", Android => "android", Phoenix => "phoenix",
            Laravel => "laravel", Next => "next", Nuxt => "nuxt", Astro => "astro", Svelte => "svelte", Angular => "angular",
            Gatsby => "gatsby", Nest => "nest", Vue => "vue", React => "react", CloudflareWorkers => "cloudflare-workers",
            Rust => "rust", Go => "go", Vite => "vite", Deno => "deno", Bun => "bun", Node => "node", Python => "python",
            Ruby => "ruby", Elixir => "elixir", Dart => "dart", Swift => "swift", Gradle => "gradle", Java => "java", Php => "php", Docker => "docker",
        }
    }

    pub fn label(self) -> &'static str {
        use Stack::*;
        match self {
            Expo => "Expo", Tauri => "Tauri", Electron => "Electron", Capacitor => "Capacitor",
            Remix => "Remix", ReactRouter => "React Router", Solid => "Solid", Qwik => "Qwik", Eleventy => "Eleventy", Docusaurus => "Docusaurus", VitePress => "VitePress",
            Hono => "Hono", Express => "Express", Fastify => "Fastify", Django => "Django", FastApi => "FastAPI", Flask => "Flask",
            Flutter => "Flutter", Android => "Android", Phoenix => "Phoenix",
            Laravel => "Laravel", Next => "Next.js", Nuxt => "Nuxt", Astro => "Astro", Svelte => "Svelte", Angular => "Angular",
            Gatsby => "Gatsby", Nest => "NestJS", Vue => "Vue", React => "React", CloudflareWorkers => "Cloudflare Workers",
            Rust => "Rust", Go => "Go", Vite => "Vite", Deno => "Deno", Bun => "Bun", Node => "Node.js", Python => "Python",
            Ruby => "Ruby", Elixir => "Elixir", Dart => "Dart", Swift => "Swift", Gradle => "Gradle", Java => "Java", Php => "PHP", Docker => "Docker",
        }
    }
}

/// The most specific stack of `dir`. A monorepo root that only holds workspace tooling takes the stack
/// of its apps (`apps/*`, `packages/*`, then direct subfolders) when they agree on a framework.
pub fn detect(dir: &Path) -> Option<Stack> {
    let own = detect_here(dir);
    if own.is_some_and(|s| !matches!(s, Stack::Node | Stack::Bun | Stack::Docker)) { return own; }
    let mut found: Option<Stack> = None;
    let mut dirs = vec![];
    for parent in [dir.join("apps"), dir.join("packages"), dir.to_path_buf()] {
        let Ok(rd) = std::fs::read_dir(&parent) else { continue };
        for e in rd.flatten().take(60) {
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || matches!(name.as_str(), "node_modules" | "vendor" | "target" | "dist" | "build" | "apps" | "packages") { continue; }
            if e.file_type().is_ok_and(|t| t.is_dir()) { dirs.push(e.path()); }
        }
    }
    for d in dirs {
        if let Some(s) = detect_here(&d).filter(|s| is_framework(*s)) {
            match found { None => found = Some(s), Some(f) if f != s => { found = None; break; } _ => {} }
        }
    }
    found.or(own)
}

/// `detect`, remembered per folder for the life of the app (render paths call this every frame).
pub fn detect_cached(dir: &Path) -> Option<Stack> {
    static CACHE: std::sync::Mutex<Option<std::collections::HashMap<std::path::PathBuf, Option<Stack>>>> = std::sync::Mutex::new(None);
    if let Some(hit) = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(dir).copied())) { return hit; }
    let s = detect(dir);
    if let Ok(mut c) = CACHE.lock() { c.get_or_insert_with(Default::default).insert(dir.to_path_buf(), s); }
    s
}

/// The project's own icon (see `appicon`), searched in the folder and then in monorepo apps.
/// Remembered for a minute: the sidebar is rebuilt on every workspace change and a large project takes a few hundred ms.
pub fn app_icon(dir: &Path) -> Option<std::path::PathBuf> {
    type Cache = std::collections::HashMap<std::path::PathBuf, (std::time::Instant, Option<std::path::PathBuf>)>;
    static CACHE: std::sync::Mutex<Option<Cache>> = std::sync::Mutex::new(None);
    if let Some((at, hit)) = CACHE.lock().ok().and_then(|c| c.as_ref().and_then(|m| m.get(dir).cloned())) {
        if at.elapsed() < std::time::Duration::from_secs(60) { return hit; }
    }
    let found = find_app_icon(dir);
    if let Ok(mut c) = CACHE.lock() { c.get_or_insert_with(Default::default).insert(dir.to_path_buf(), (std::time::Instant::now(), found.clone())); }
    found
}

fn find_app_icon(dir: &Path) -> Option<std::path::PathBuf> {
    // The best icon that can be drawn: an SVG the renderer can't handle gives way to the next one.
    let here = |d: &Path| -> Option<std::path::PathBuf> {
        crate::appicon::candidates(d).into_iter().find_map(|found| match prepared(&found) {
            Some(p) => Some(p),
            None if found.extension().is_some_and(|e| e == "svg") => None,
            None => Some(found),
        })
    };
    if let Some(f) = here(dir) { return Some(f); }
    for parent in ["apps", "packages"] {
        let Ok(rd) = std::fs::read_dir(dir.join(parent)) else { continue };
        let mut subs: Vec<_> = rd.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
        // The main app first: web / app / site / frontend, then alphabetical.
        subs.sort_by_key(|p| { let n = p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default(); (!matches!(n.as_str(), "web" | "app" | "site" | "www" | "frontend" | "desktop" | "mobile"), n) });
        if let Some(f) = subs.iter().take(12).find_map(|d| here(d)) { return Some(f); }
    }
    None
}

/// Raster icons, ready for the sidebar: a white or transparent margin (`apple-touch-icon.png`) is cropped,
/// the result is scaled down to 64 px with a good filter and given rounded corners, then cached as a PNG.
/// Drawing a 180 px icon at 22 px with a rounded clip leaves a light fringe at the edges; this avoids it.
pub(crate) fn prepared(path: &Path) -> Option<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    if ext != "png" && ext != "ico" && ext != "svg" && !(ext == "icns" && cfg!(target_os = "macos")) { return None; }
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    std::fs::metadata(path).ok()?.modified().ok()?.hash(&mut h);
    5u8.hash(&mut h); // bump when the processing changes
    let out = crate::store::dir().join("project-icons").join(format!("{:016x}.png", h.finish()));
    if out.exists() { return Some(out); }
    let img = if ext == "svg" {
        // Rasterized here at a good size: drawn by the UI at 22 px, an SVG gets a dark fringe along its edges.
        svg_to_rgba(path, 256)?
    } else if ext == "icns" {
        // No icns decoder in `image`; macOS converts it.
        let tmp = out.with_extension("src.png");
        std::fs::create_dir_all(out.parent()?).ok()?;
        let ok = std::process::Command::new("/usr/bin/sips").args(["-s", "format", "png", "-Z", "256"]).arg(path).arg("--out").arg(&tmp)
            .stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
        let img = if ok { image::open(&tmp).ok() } else { None };
        let _ = std::fs::remove_file(&tmp);
        img?.to_rgba8()
    } else { image::open(path).ok()?.to_rgba8() };
    if img.width() < 8 || img.height() < 8 { return None; }
    let squared = trim(&img).unwrap_or_else(|| {
        // Center-crop to a square.
        let (w, h) = img.dimensions(); let side = w.min(h);
        image::imageops::crop_imm(&img, (w - side) / 2, (h - side) / 2, side, side).to_image()
    });
    const SIZE: u32 = 64;
    // Resized with premultiplied alpha: otherwise the color of fully transparent pixels (often black)
    // bleeds into the edge and leaves a dark ring around the icon.
    let mut pre = squared.clone();
    for p in pre.pixels_mut() { let a = p[3] as u32; for i in 0..3 { p[i] = ((p[i] as u32 * a + 127) / 255) as u8; } }
    let mut out_img = image::imageops::resize(&pre, SIZE, SIZE, image::imageops::FilterType::Lanczos3);
    for p in out_img.pixels_mut() { let a = p[3] as u32; if a > 0 { for i in 0..3 { p[i] = ((p[i] as u32 * 255 + a / 2) / a).min(255) as u8; } } }
    // Rounded corners (radius 5 of 22, as the sidebar tile), antialiased over one pixel.
    let r = SIZE as f32 * 5. / 22.;
    for (x, y, p) in out_img.enumerate_pixels_mut() {
        let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
        let cx = if fx < r { r } else if fx > SIZE as f32 - r { SIZE as f32 - r } else { fx };
        let cy = if fy < r { r } else if fy > SIZE as f32 - r { SIZE as f32 - r } else { fy };
        let d = ((fx - cx).powi(2) + (fy - cy).powi(2)).sqrt();
        let cover = (r + 0.5 - d).clamp(0., 1.);
        p[3] = (p[3] as f32 * cover).round() as u8;
    }
    std::fs::create_dir_all(out.parent()?).ok()?;
    out_img.save(&out).ok()?;
    Some(out)
}

/// Renders an SVG to straight-alpha RGBA, fitted into a `size` square.
pub(crate) fn svg_to_rgba(path: &Path, size: u32) -> Option<image::RgbaImage> {
    use resvg::{tiny_skia, usvg};
    let data = std::fs::read(path).ok()?;
    let tree = usvg::Tree::from_data(&data, &usvg::Options::default()).ok()?;
    let (w, h) = (tree.size().width(), tree.size().height());
    if w <= 0. || h <= 0. { return None; }
    let scale = size as f32 / w.max(h);
    let (pw, ph) = ((w * scale).ceil() as u32, (h * scale).ceil() as u32);
    let mut pixmap = tiny_skia::Pixmap::new(pw.max(1), ph.max(1))?;
    resvg::render(&tree, tiny_skia::Transform::from_scale(scale, scale), &mut pixmap.as_mut());
    let mut img = image::RgbaImage::new(pw, ph);
    for (px, c) in img.pixels_mut().zip(pixmap.pixels()) {
        let c = c.demultiply();
        *px = image::Rgba([c.red(), c.green(), c.blue(), c.alpha()]);
    }
    // Nothing drawn (an effect or a feature the renderer doesn't support): not an icon.
    if img.pixels().all(|p| p[3] == 0) { return None; }
    Some(img)
}

/// Crops a white or transparent margin around the mark and squares it. None when there is no margin.
fn trim(img: &image::RgbaImage) -> Option<image::RgbaImage> {
    let (w, h) = img.dimensions();
    let bg = *img.get_pixel(0, 0);
    let is_bg = |p: &image::Rgba<u8>| (p[3] < 24 && bg[3] < 24) || (p[3] > 230 && bg[3] > 230 && (0..3).all(|i| (p[i] as i16 - bg[i] as i16).abs() < 18));
    // Only white-ish or transparent backgrounds: a colored square is part of the design.
    if !(bg[3] < 24 || (bg[0] > 225 && bg[1] > 225 && bg[2] > 225)) { return None; }
    // On a transparent background (macOS app icons: a rounded square with ~10% clear margin and a soft
    // drop shadow) the shape is what is mostly opaque; the faint shadow is left out, and the crop is tight
    // so every icon fills its tile the same. On white, a little room is kept around the mark.
    let transparent = bg[3] < 24;
    let solid = |p: &image::Rgba<u8>| if transparent { p[3] >= 160 } else { !is_bg(p) };
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        if solid(p) { x0 = x0.min(x); y0 = y0.min(y); x1 = x1.max(x); y1 = y1.max(y); }
    }
    if x1 <= x0 || y1 <= y0 { return None; }
    let side = (x1 - x0 + 1).max(y1 - y0 + 1);
    let side = if transparent { side } else { side + (side / 16) * 2 };
    if side as f32 > w.min(h) as f32 * if transparent { 0.97 } else { 0.92 } { return None; }
    let (cx, cy) = ((x0 + x1) / 2, (y0 + y1) / 2);
    let left = cx.saturating_sub(side / 2).min(w.saturating_sub(side));
    let top = cy.saturating_sub(side / 2).min(h.saturating_sub(side));
    let mut crop = image::imageops::crop_imm(img, left, top, side.min(w), side.min(h)).to_image();
    // Flood fill from the edges, so white inside the mark (letters, highlights) stays.
    if bg[3] > 230 {
        let (cw, ch) = crop.dimensions();
        let mut seen = vec![false; (cw * ch) as usize];
        let mut queue: Vec<(u32, u32)> = (0..cw).flat_map(|x| [(x, 0), (x, ch - 1)]).chain((0..ch).flat_map(|y| [(0, y), (cw - 1, y)])).collect();
        while let Some((x, y)) = queue.pop() {
            let i = (y * cw + x) as usize;
            if seen[i] || !is_bg(crop.get_pixel(x, y)) { continue; }
            seen[i] = true;
            crop.get_pixel_mut(x, y)[3] = 0;
            if x > 0 { queue.push((x - 1, y)); } if x + 1 < cw { queue.push((x + 1, y)); }
            if y > 0 { queue.push((x, y - 1)); } if y + 1 < ch { queue.push((x, y + 1)); }
        }
    }
    Some(crop)
}

fn is_framework(s: Stack) -> bool {
    use Stack::*;
    matches!(s, Expo | Tauri | Electron | Capacitor | Laravel | Next | Nuxt | Astro | Svelte | Angular | Gatsby | Remix | ReactRouter | Solid | Qwik
        | Eleventy | Docusaurus | VitePress | Nest | Vue | React | CloudflareWorkers)
}

fn detect_here(dir: &Path) -> Option<Stack> {
    let has = |name: &str| dir.join(name).exists();
    let any = |names: &[&str]| names.iter().any(|n| has(n));
    let config = |base: &str| ["js", "mjs", "cjs", "ts", "mts"].iter().any(|ext| has(&format!("{base}.config.{ext}")));
    let composer = std::fs::read_to_string(dir.join("composer.json")).unwrap_or_default();
    let pkg: serde_json::Value = std::fs::read_to_string(dir.join("package.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
    let dep = |name: &str| ["dependencies", "devDependencies", "peerDependencies"].iter().any(|k| pkg[k].get(name).is_some());
    let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap_or_default();
    // App shells first: they say what the app is, whatever its frontend. Signals as in `deploy::detect_dir`.
    let capacitor = dep("@capacitor/core") || dep("@capacitor/cli") || any(&["capacitor.config.ts", "capacitor.config.json", "capacitor.config.js"]);
    // app.json's `expo` alone can be left over from a move to Capacitor.
    let expo = dep("expo") || (!capacitor && serde_json::from_str::<serde_json::Value>(&read("app.json")).is_ok_and(|a| a["expo"].is_object()));
    let tauri = ["tauri.conf.json", "tauri.conf.json5", "Tauri.toml"].iter().any(|f| has(f) || has(&format!("src-tauri/{f}")));
    let electron = dep("electron") || dep("electron-builder")
        || ["json", "json5", "yml", "yaml", "js", "cjs", "mjs", "ts", "toml"].iter().any(|e| has(&format!("electron-builder.{e}")));
    let python = any(&["pyproject.toml", "requirements.txt", "setup.py", "Pipfile", "manage.py"]);
    let py_deps = if python { [read("pyproject.toml"), read("requirements.txt"), read("Pipfile")].concat().to_lowercase() } else { String::new() };
    let pubspec = read("pubspec.yaml");
    let gradle = any(&["build.gradle", "build.gradle.kts", "settings.gradle", "settings.gradle.kts"]);
    // `android.application` also matches the version-catalog alias `libs.plugins.android.application`.
    let android = gradle && ["build.gradle.kts", "build.gradle", "app/build.gradle.kts", "app/build.gradle"].iter().any(|f| read(f).contains("android.application"));
    use Stack::*;
    let stack = if expo { Expo }
        else if tauri { Tauri }
        else if electron { Electron }
        else if capacitor { Capacitor }
        else if has("artisan") || composer.contains("\"laravel/framework\"") { Laravel }
        else if config("next") || dep("next") { Next }
        else if config("nuxt") || dep("nuxt") { Nuxt }
        else if config("astro") || dep("astro") { Astro }
        else if config("svelte") || dep("@sveltejs/kit") || dep("svelte") { Svelte }
        else if has("angular.json") || dep("@angular/core") { Angular }
        else if config("gatsby") || has("gatsby-config.js") || dep("gatsby") { Gatsby }
        else if dep("@remix-run/react") || dep("@remix-run/node") { Remix }
        else if config("react-router") || dep("@react-router/dev") { ReactRouter }
        else if dep("@solidjs/start") || dep("solid-js") { Solid }
        else if dep("@builder.io/qwik") || dep("@qwik.dev/core") { Qwik }
        else if dep("@11ty/eleventy") { Eleventy }
        else if dep("@docusaurus/core") { Docusaurus }
        else if dep("vitepress") { VitePress }
        else if has("nest-cli.json") || dep("@nestjs/core") { Nest }
        else if dep("hono") { Hono }
        else if dep("express") { Express }
        else if dep("fastify") { Fastify }
        else if dep("vue") { Vue }
        else if dep("react") { React }
        else if any(&["wrangler.toml", "wrangler.json", "wrangler.jsonc"]) || dep("wrangler") { CloudflareWorkers }
        else if has("Cargo.toml") { Rust }
        else if has("go.mod") { Go }
        else if config("vite") { Vite }
        else if any(&["deno.json", "deno.jsonc"]) { Deno }
        else if any(&["bun.lockb", "bun.lock", "bunfig.toml"]) { Bun }
        else if has("package.json") { Node }
        else if python && (has("manage.py") || py_deps.contains("django")) { Django }
        else if python && (py_deps.contains("fastapi") || py_deps.contains("uvicorn")) { FastApi }
        else if python && py_deps.contains("flask") { Flask }
        else if python { Python }
        else if has("Gemfile") { Ruby }
        else if read("mix.exs").contains(":phoenix") { Phoenix }
        else if has("mix.exs") { Elixir }
        else if pubspec.contains("sdk: flutter") || pubspec.lines().any(|l| l.trim() == "flutter:") { Flutter }
        else if has("pubspec.yaml") { Dart }
        else if has("Package.swift") || has("project.yml") || std::fs::read_dir(dir).ok().into_iter().flatten().flatten().any(|e| e.path().extension().and_then(|x| x.to_str()) == Some("xcodeproj")) { Swift }
        else if android { Android }
        else if gradle { Gradle }
        else if has("pom.xml") { Java }
        else if any(&["composer.json", "index.php", "config.php", "wp-config.php", "spark"]) { Php }
        else if any(&["Dockerfile", "compose.yaml", "compose.yml", "docker-compose.yml", "docker-compose.yaml"]) { Docker }
        else { return None };
    Some(stack)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-stack-{}", uuid::Uuid::new_v4().simple()));
        for (name, body) in files {
            let p = d.join(name);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, body).unwrap();
        }
        d
    }

    #[test]
    fn detects_frameworks() {
        let cases: &[(&[(&str, &str)], Stack)] = &[
            (&[("artisan", ""), ("composer.json", r#"{"require":{"laravel/framework":"^11"}}"#), ("package.json", r#"{"devDependencies":{"vite":"5"}}"#)], Stack::Laravel),
            (&[("package.json", r#"{"dependencies":{"next":"15","react":"19"}}"#)], Stack::Next),
            (&[("wrangler.toml", ""), ("package.json", r#"{"devDependencies":{"wrangler":"3"}}"#)], Stack::CloudflareWorkers),
            (&[("Cargo.toml", "[package]")], Stack::Rust),
            (&[("package.json", r#"{"workspaces":["apps/*"]}"#), ("apps/web/package.json", r#"{"dependencies":{"next":"15"}}"#), ("apps/docs/next.config.mjs", "")], Stack::Next),
            // App shells win over the frontend they carry.
            (&[("package.json", r#"{"dependencies":{"expo":"52","react":"18","react-native":"0.76"}}"#)], Stack::Expo),
            (&[("app.json", r#"{"expo":{"name":"x"}}"#), ("package.json", r#"{"dependencies":{"react":"18"}}"#)], Stack::Expo),
            (&[("package.json", r#"{"dependencies":{"next":"15","react":"19"}}"#), ("src-tauri/tauri.conf.json", "{}")], Stack::Tauri),
            (&[("package.json", r#"{"devDependencies":{"electron":"33","electron-builder":"25"},"dependencies":{"react":"19"}}"#)], Stack::Electron),
            (&[("package.json", r#"{"dependencies":{"vue":"3"}}"#), ("electron-builder.yml", "")], Stack::Electron),
            (&[("package.json", r#"{"dependencies":{"@capacitor/core":"6","react":"18"}}"#), ("app.json", r#"{"expo":{"name":"x"}}"#)], Stack::Capacitor),
            (&[("package.json", r#"{"dependencies":{"vue":"3"}}"#), ("capacitor.config.ts", "")], Stack::Capacitor),
            // Meta-frameworks and backends.
            (&[("package.json", r#"{"dependencies":{"@remix-run/react":"2","react":"18"}}"#)], Stack::Remix),
            (&[("package.json", r#"{"dependencies":{"react":"19"}}"#), ("react-router.config.ts", "")], Stack::ReactRouter),
            (&[("package.json", r#"{"devDependencies":{"@react-router/dev":"7"}}"#)], Stack::ReactRouter),
            (&[("package.json", r#"{"dependencies":{"@solidjs/start":"1"}}"#)], Stack::Solid),
            (&[("package.json", r#"{"dependencies":{"@builder.io/qwik":"1"}}"#)], Stack::Qwik),
            (&[("package.json", r#"{"devDependencies":{"@11ty/eleventy":"3"}}"#)], Stack::Eleventy),
            (&[("package.json", r#"{"dependencies":{"@docusaurus/core":"3","react":"18"}}"#)], Stack::Docusaurus),
            (&[("package.json", r#"{"devDependencies":{"vitepress":"1","vue":"3"}}"#)], Stack::VitePress),
            (&[("package.json", r#"{"dependencies":{"hono":"4"}}"#)], Stack::Hono),
            (&[("package.json", r#"{"dependencies":{"express":"5"}}"#)], Stack::Express),
            (&[("package.json", r#"{"dependencies":{"fastify":"5"}}"#)], Stack::Fastify),
            // Language frameworks before the bare language.
            (&[("manage.py", "")], Stack::Django),
            (&[("requirements.txt", "fastapi\nuvicorn[standard]")], Stack::FastApi),
            (&[("pyproject.toml", "[project]\ndependencies = [\"Flask>=3\"]")], Stack::Flask),
            (&[("requirements.txt", "requests")], Stack::Python),
            (&[("pubspec.yaml", "name: app\ndependencies:\n  flutter:\n    sdk: flutter\n")], Stack::Flutter),
            (&[("pubspec.yaml", "name: lib\ndependencies:\n  http: ^1.0.0\n")], Stack::Dart),
            (&[("settings.gradle.kts", ""), ("app/build.gradle.kts", "plugins { id(\"com.android.application\") }")], Stack::Android),
            (&[("build.gradle", "apply plugin: 'java'")], Stack::Gradle),
            (&[("mix.exs", "defp deps do [{:phoenix, \"~> 1.7\"}] end")], Stack::Phoenix),
            (&[("mix.exs", "defp deps do [] end")], Stack::Elixir),
        ];
        for (files, want) in cases {
            let d = dir(files);
            assert_eq!(detect(&d), Some(*want), "{files:?}");
            let _ = std::fs::remove_dir_all(d);
        }
    }
}
