//! Self-update:
//! a JSON manifest with channels and per-target artifacts (url + sha256), a daily background check,
//! download into an update cache with checksum verification, staging (DMG: verify, attach, copy, remove
//! quarantine, detach), and a helper process that swaps the app after it quits, relaunches it, and rolls
//! back to the previous version when the new one does not report a healthy start.
use anyhow::{Context as _, Result, anyhow, bail};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

/// Default manifest location: an asset of the latest GitHub release.
pub const DEFAULT_MANIFEST: &str = "https://github.com/parcelrs/parcel/releases/latest/download/latest.json";
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Debug, Deserialize)]
pub struct Artifact { pub url: String, pub sha256: String }

/// One release-note entry, grouped by kind: New / Fixed / Faster / Improved.
#[derive(Clone, Debug, Deserialize, serde::Serialize)]
pub struct Change {
    #[serde(default = "new_kind")] pub kind: String,
    pub title: String,
    #[serde(default)] pub detail: String,
    /// Optional Lucide icon name in kebab-case (e.g. "folder-sync").
    #[serde(default)] pub icon: String,
}
fn new_kind() -> String { "new".into() }

#[derive(Clone, Debug, Deserialize)]
pub struct Release {
    pub version: String,
    #[serde(default)] pub date: String,
    #[serde(default)] pub notes: Vec<String>,
    #[serde(default)] pub changes: Vec<Change>,
    pub artifacts: HashMap<String, Artifact>,
}

impl Release {
    /// Categorized notes; plain `notes` count as "new".
    pub fn all_changes(&self) -> Vec<Change> {
        let mut out = self.changes.clone();
        out.extend(self.notes.iter().map(|n| Change { kind: "new".into(), title: n.clone(), detail: String::new(), icon: String::new() }));
        out
    }
}

/// Rust target triple this build updates from.
pub fn target() -> &'static str {
    if cfg!(all(target_os = "macos", target_arch = "aarch64")) { "aarch64-apple-darwin" }
    else if cfg!(target_os = "macos") { "x86_64-apple-darwin" }
    else if cfg!(all(windows, target_arch = "aarch64")) { "aarch64-pc-windows-msvc" }
    else if cfg!(windows) { "x86_64-pc-windows-msvc" }
    else if cfg!(target_arch = "aarch64") { "aarch64-unknown-linux-gnu" }
    else { "x86_64-unknown-linux-gnu" }
}

pub fn manifest_url(configured: &str) -> String {
    std::env::var("PARCEL_UPDATE_URL").ok().filter(|s| !s.is_empty())
        .or_else(|| (!configured.trim().is_empty()).then(|| configured.trim().to_string()))
        .unwrap_or_else(|| DEFAULT_MANIFEST.into())
}

fn cache_dir() -> PathBuf { crate::store::dir().join("update-cache") }

/// The running app bundle (macOS) or executable (elsewhere).
pub fn install_path() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
    if cfg!(target_os = "macos") { exe.ancestors().find(|p| p.extension().is_some_and(|e| e == "app")).map(Path::to_path_buf) } else { Some(exe) }
}

/// Builds run from a checkout or installed by a package manager update through that, not here.
pub fn managed_reason() -> Option<&'static str> {
    let Some(path) = install_path() else { return Some("This build is not running from an installed app.") };
    let s = path.to_string_lossy();
    if s.contains("/Cellar/") || s.contains("/nix/store/") || s.contains("/snap/") { return Some("Installed by a package manager. Update it there."); }
    if s.contains("/target/debug/") || s.contains("/target/release/") { return Some("Development build. Updates apply to the installed app."); }
    None
}

fn get(url: &str) -> Result<ureq::Body> {
    if let Some(path) = url.strip_prefix("file://") { bail!("unsupported:{path}") }
    let resp = ureq::get(url).header("User-Agent", &format!("Parcel/{VERSION}")).call().with_context(|| format!("Could not reach {url}"))?;
    Ok(resp.into_body())
}

fn read_url(url: &str) -> Result<Vec<u8>> {
    if let Some(path) = url.strip_prefix("file://") { return Ok(std::fs::read(path)?); }
    let mut v = vec![];
    get(url)?.into_reader().read_to_end(&mut v)?;
    Ok(v)
}

/// The public half of the key that signs releases (Ed25519, hex). The private half never leaves the
/// maintainer; `examples/release_sign.rs` makes the key and signs a manifest with it.
const UPDATE_KEY: &str = "2137f76cdc4a9f6e45b4be09daa2b95e1a75052286ce4d51cf72b5d7ce212448";

fn unhex(s: &str) -> Option<Vec<u8>> {
    (s.len() % 2 == 0).then(|| ())?;
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

/// Whether `sig` (base64) is `key`'s (hex) Ed25519 signature of `manifest`, exactly as downloaded.
fn verify_signature(manifest: &[u8], sig: &str, key: &str) -> Result<()> {
    use base64::Engine as _;
    let key = unhex(key).context("The update key is not valid")?;
    let sig = base64::engine::general_purpose::STANDARD.decode(sig.trim()).map_err(|_| anyhow!("The update manifest's signature is not valid. Nothing was installed."))?;
    ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, &key).verify(manifest, &sig)
        .map_err(|_| anyhow!("The update manifest was not signed by Parcel's release key. Nothing was installed."))
}

/// A manifest at Parcel's own address has to carry a good signature, so a hijacked release page or a swapped
/// file can't make the app install something else. One at an address the user chose (a mirror, a file) is
/// theirs to trust, but a signature that is there must still be right.
fn check_signature(url: &str, manifest: &[u8], key: &str, official: bool) -> Result<()> {
    match read_url(&format!("{url}.sig")) {
        Ok(sig) => verify_signature(manifest, &String::from_utf8_lossy(&sig), key),
        Err(_) if official => bail!("The update manifest is not signed. Nothing was installed."),
        Err(_) => Ok(()),
    }
}

/// Whether `candidate` comes after `current`: in semver order when both parse (so 1.0.0 follows 1.0.0-beta.1 and
/// 1.0.0-beta.2 follows 1.0.0-beta.1), any difference at all otherwise.
fn is_newer(candidate: &str, current: &str) -> bool {
    match (semver::Version::parse(candidate.trim_start_matches('v')), semver::Version::parse(current)) {
        (Ok(a), Ok(b)) => a > b,
        _ => candidate != current,
    }
}

/// Returns the newer release on `channel`, if any.
pub fn check(url: &str, channel: &str) -> Result<Option<Release>> {
    let raw = read_url(url)?;
    check_signature(url, &raw, UPDATE_KEY, url == DEFAULT_MANIFEST)?;
    let manifest: HashMap<String, Release> = serde_json::from_slice(&raw).context("The update manifest is not valid")?;
    let Some(rel) = manifest.get(channel).or_else(|| manifest.get("stable")).cloned() else { bail!("No \"{channel}\" channel in the update manifest") };
    if !is_newer(&rel.version, VERSION) { return Ok(None); }
    if !rel.artifacts.contains_key(target()) { bail!("Version {} has no download for {}", rel.version, target()) }
    Ok(Some(rel))
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut f = std::fs::File::open(path)?;
    let mut h = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop { let n = f.read(&mut buf)?; if n == 0 { break; } h.update(&buf[..n]); }
    Ok(h.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// Downloads the artifact for this target into the update cache and verifies its checksum.
/// `progress(done, total)` is called as data arrives; a cached, verified file is reused.
pub fn download(rel: &Release, progress: impl Fn(u64, u64)) -> Result<PathBuf> {
    let art = rel.artifacts.get(target()).ok_or_else(|| anyhow!("No download for {}", target()))?;
    // Only the last part of the address names the cached file (a `file://` one on Windows has backslashes).
    let name = art.url.rsplit(['/', '\\']).next().unwrap_or("update").split('?').next().unwrap_or("update").to_string();
    let dir = cache_dir();
    std::fs::create_dir_all(&dir)?;
    let file = dir.join(format!("{}-{name}", rel.version));
    if file.exists() && sha256_file(&file).ok().as_deref() == Some(art.sha256.to_lowercase().as_str()) { return Ok(file); }
    let part = file.with_extension("part");
    {
        let mut out = std::fs::File::create(&part)?;
        if let Some(path) = art.url.strip_prefix("file://") {
            let total = std::fs::metadata(path)?.len();
            std::io::copy(&mut std::fs::File::open(path)?, &mut out)?;
            progress(total, total);
        } else {
            let resp = ureq::get(&art.url).header("User-Agent", &format!("Parcel/{VERSION}")).call()?;
            let total = resp.headers().get("content-length").and_then(|v| v.to_str().ok()?.parse().ok()).unwrap_or(0);
            let mut reader = resp.into_body().into_reader();
            let mut buf = vec![0u8; 256 * 1024];
            let mut done = 0u64;
            loop {
                let n = reader.read(&mut buf)?;
                if n == 0 { break; }
                out.write_all(&buf[..n])?;
                done += n as u64;
                progress(done, total);
            }
        }
        out.sync_all()?;
    }
    let got = sha256_file(&part)?;
    if got != art.sha256.to_lowercase() { let _ = std::fs::remove_file(&part); bail!("Checksum mismatch for the downloaded update. Nothing was installed."); }
    std::fs::rename(&part, &file)?;
    std::fs::write(file.with_extension("sha256"), &got)?;
    Ok(file)
}

fn run(cmd: &mut Command) -> Result<String> {
    let out = cmd.output().with_context(|| format!("Could not run {:?}", cmd.get_program()))?;
    if !out.status.success() { bail!("{:?} failed: {}", cmd.get_program(), String::from_utf8_lossy(&out.stderr).trim()) }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Unpacks the download next to the cache and returns the new app bundle / executable.
pub fn stage(file: &Path, version: &str) -> Result<PathBuf> {
    let staging = cache_dir().join(format!("staged-{version}"));
    let _ = std::fs::remove_dir_all(&staging);
    std::fs::create_dir_all(&staging)?;
    let name = file.to_string_lossy().to_lowercase();
    if name.ends_with(".dmg") {
        if !cfg!(target_os = "macos") { bail!("DMG updates are only for macOS") }
        run(Command::new("hdiutil").args(["verify", "-quiet"]).arg(file)).context("The disk image failed verification")?;
        let mount = staging.join("mount");
        std::fs::create_dir_all(&mount)?;
        run(Command::new("hdiutil").args(["attach", "-nobrowse", "-noautoopen", "-readonly", "-mountpoint"]).arg(&mount).arg(file))?;
        let result = (|| {
            let app = std::fs::read_dir(&mount)?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "app")).ok_or_else(|| anyhow!("No app in the disk image"))?;
            let dest = staging.join(app.file_name().unwrap());
            run(Command::new("ditto").arg(&app).arg(&dest))?;
            Ok::<_, anyhow::Error>(dest)
        })();
        let _ = run(Command::new("hdiutil").args(["detach", "-quiet"]).arg(&mount));
        let dest = result?;
        let _ = Command::new("xattr").args(["-dr", "com.apple.quarantine"]).arg(&dest).status();
        Ok(dest)
    } else if name.ends_with(".zip") {
        if cfg!(target_os = "macos") { run(Command::new("ditto").args(["-x", "-k"]).arg(file).arg(&staging))?; } else { run(Command::new("unzip").arg("-q").arg(file).arg("-d").arg(&staging))?; }
        find_payload(&staging)
    } else if name.ends_with(".tar.gz") || name.ends_with(".tgz") {
        run(Command::new("tar").arg("-xzf").arg(file).arg("-C").arg(&staging))?;
        find_payload(&staging)
    } else {
        bail!("Unknown update format: {}", file.display())
    }
}

fn find_payload(dir: &Path) -> Result<PathBuf> {
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d)?.flatten() {
            let p = e.path();
            if cfg!(target_os = "macos") && p.extension().is_some_and(|e| e == "app") { let _ = Command::new("xattr").args(["-dr", "com.apple.quarantine"]).arg(&p).status(); return Ok(p); }
            if !cfg!(target_os = "macos") && p.is_file() && p.file_stem().is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case("parcel")) { return Ok(p); }
            if p.is_dir() { stack.push(p); }
        }
    }
    bail!("The update package does not contain Parcel")
}

fn health_marker() -> PathBuf { cache_dir().join("launch-ok") }

/// Starts the helper that swaps in `staged` once this process exits, relaunches, and rolls back on a failed start.
/// The caller quits the app right after this returns.
pub fn install_on_quit(staged: &Path) -> Result<()> {
    if let Some(reason) = managed_reason() { bail!("{reason}") }
    let current = install_path().ok_or_else(|| anyhow!("Cannot find the installed app"))?;
    let marker = health_marker();
    let _ = std::fs::remove_file(&marker);
    #[cfg(unix)]
    {
        let script = cache_dir().join("apply-update.sh");
        let launch_new = if cfg!(target_os = "macos") { r#"open -n "$CUR" --args --updated-from "$OLDVER""# } else { r#"nohup "$CUR" --updated-from "$OLDVER" >/dev/null 2>&1 &"# };
        let launch_old = if cfg!(target_os = "macos") { r#"open -n "$CUR" --args --update-rolled-back "$NEWVER""# } else { r#"nohup "$CUR" --update-rolled-back "$NEWVER" >/dev/null 2>&1 &"# };
        let kill_new = if cfg!(target_os = "macos") { r#"pkill -f "$CUR/Contents/MacOS/" 2>/dev/null"# } else { r#"pkill -f "$CUR" 2>/dev/null"# };
        std::fs::write(&script, format!(r#"#!/bin/sh
# Parcel update helper: waits for the app to quit, swaps the new version in, and rolls back on a failed start.
PID="$1"; CUR="$2"; NEW="$3"; MARK="$4"; OLDVER="$5"; NEWVER="$6"
while kill -0 "$PID" 2>/dev/null; do sleep 0.2; done
BAK="$CUR.previous"
rm -rf "$BAK"
if ! mv "$CUR" "$BAK"; then {launch_old}; exit 1; fi
if ! mv "$NEW" "$CUR"; then mv "$BAK" "$CUR"; {launch_old}; exit 1; fi
rm -f "$MARK"
{launch_new}
i=0
while [ $i -lt 60 ]; do
  if [ -f "$MARK" ]; then rm -rf "$BAK"; exit 0; fi
  sleep 0.5; i=$((i+1))
done
{kill_new}
sleep 1
rm -rf "$CUR"; mv "$BAK" "$CUR"
{launch_old}
"#))?;
        Command::new("/bin/sh").arg(&script)
            .arg(std::process::id().to_string()).arg(&current).arg(staged).arg(&marker).arg(VERSION)
            .arg(staged.parent().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().trim_start_matches("staged-").to_string()).unwrap_or_default())
            .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(windows)]
    {
        // A running .exe can be renamed but not overwritten: move it aside, put the new one in place, relaunch.
        let old = current.with_extension("exe.previous");
        let _ = std::fs::remove_file(&old);
        std::fs::rename(&current, &old)?;
        if let Err(e) = std::fs::copy(staged, &current) { std::fs::rename(&old, &current)?; return Err(e.into()); }
        Command::new(&current).arg("--updated-from").arg(VERSION).spawn()?;
        Ok(())
    }
}

/// What happened around the last update, shown once after launch.
pub enum LaunchNote { Updated { from: String }, RolledBack { version: String } }

/// Reads update flags, and reports a healthy start so the helper keeps this version.
pub fn on_launch(args: &[String]) -> Option<LaunchNote> {
    let flag = |name: &str| args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).cloned();
    if let Some(from) = flag("--updated-from") {
        let _ = std::fs::create_dir_all(cache_dir());
        let _ = std::fs::write(health_marker(), VERSION);
        // Keep the cache small: drop downloads once the new version starts.
        if let Ok(rd) = std::fs::read_dir(cache_dir()) { for e in rd.flatten() { let p = e.path(); if p.file_name().is_some_and(|n| n != "launch-ok") { if p.is_dir() { let _ = std::fs::remove_dir_all(&p); } else { let _ = std::fs::remove_file(&p); } } } }
        return Some(LaunchNote::Updated { from });
    }
    flag("--update-rolled-back").map(|version| LaunchNote::RolledBack { version })
}

/// Days since the Unix epoch, for the once-a-day automatic check.
pub fn today() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() / 86_400).unwrap_or(0) }

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn check_and_download_verify_checksums() {
        let dir = std::env::temp_dir().join(format!("sc-update-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let payload = dir.join("Parcel.tar.gz");
        std::fs::write(&payload, b"payload").unwrap();
        let sum = sha256_file(&payload).unwrap();
        // Built as JSON, not formatted: a Windows path has backslashes that must be escaped.
        let manifest = |version: &str, sha: &str| {
            let mut artifacts = serde_json::Map::new();
            artifacts.insert(target().into(), serde_json::json!({"url": format!("file://{}", payload.display()), "sha256": sha}));
            serde_json::json!({"stable": {"version": version, "date": "2026-11-01", "notes": ["Faster"], "artifacts": artifacts}}).to_string()
        };
        let m = dir.join("latest.json");
        std::fs::write(&m, manifest("99.0.0", &sum)).unwrap();
        let url = format!("file://{}", m.display());
        let rel = check(&url, "stable").unwrap().expect("newer release");
        assert_eq!(rel.notes, vec!["Faster"]);
        let file = download(&rel, |_, _| {}).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"payload");
        std::fs::write(&m, manifest(VERSION, &sum)).unwrap();
        assert!(check(&url, "stable").unwrap().is_none(), "same version is not an update");
        std::fs::write(&m, manifest("99.0.1", "00")).unwrap();
        let bad = check(&url, "stable").unwrap().unwrap();
        assert!(download(&bad, |_, _| {}).is_err(), "checksum mismatch is rejected");
        let _ = std::fs::remove_file(file);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A fresh key pair: (public key hex, key pair).
    fn key() -> (String, ring::signature::Ed25519KeyPair) {
        use ring::signature::KeyPair as _;
        let der = ring::signature::Ed25519KeyPair::generate_pkcs8(&ring::rand::SystemRandom::new()).unwrap();
        let pair = ring::signature::Ed25519KeyPair::from_pkcs8(der.as_ref()).unwrap();
        (pair.public_key().as_ref().iter().map(|b| format!("{b:02x}")).collect(), pair)
    }
    fn sign(pair: &ring::signature::Ed25519KeyPair, data: &[u8]) -> String {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD.encode(pair.sign(data).as_ref())
    }

    #[test]
    fn versions_are_compared_in_semver_order_betas_included() {
        assert!(is_newer("1.0.0", "1.0.0-beta.1"), "the final release follows its beta");
        assert!(is_newer("1.0.0-beta.2", "1.0.0-beta.1"));
        assert!(is_newer("v1.0.1", "1.0.0"));
        assert!(!is_newer("1.0.0-beta.1", "1.0.0"), "a beta is not an update to its final release");
        assert!(!is_newer("1.0.0", "1.0.0"));
        assert!(is_newer("nightly-2", "nightly-1"), "versions that are not semver update on any difference");
    }

    #[test]
    fn a_manifest_only_passes_with_its_own_signature() {
        let (public, pair) = key();
        let (_, other) = key();
        let manifest = br#"{"stable":{"version":"9.9.9","artifacts":{}}}"#;
        assert!(verify_signature(manifest, &sign(&pair, manifest), &public).is_ok());
        // Changed after signing, signed by someone else, or not a signature at all.
        assert!(verify_signature(b"{\"stable\":{}}", &sign(&pair, manifest), &public).is_err());
        assert!(verify_signature(manifest, &sign(&other, manifest), &public).is_err());
        assert!(verify_signature(manifest, "not base64!", &public).is_err());
        assert!(verify_signature(manifest, &sign(&pair, manifest), "zz").is_err());
        // The key compiled into the app is a real Ed25519 public key.
        assert_eq!(unhex(UPDATE_KEY).map(|k| k.len()), Some(32));
    }

    #[test]
    fn an_unsigned_manifest_is_refused_at_the_official_address_only() {
        let (public, pair) = key();
        let dir = std::env::temp_dir().join(format!("parcel-sig-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let m = dir.join("latest.json");
        let manifest = br#"{"stable":{"version":"9.9.9","artifacts":{}}}"#;
        std::fs::write(&m, manifest).unwrap();
        let url = format!("file://{}", m.display());
        // An address the user chose, with no signature beside it: theirs to trust.
        assert!(check_signature(&url, manifest, &public, false).is_ok());
        // Parcel's own address never passes without one.
        assert!(check_signature(&url, manifest, &public, true).is_err());
        // With one beside it, it has to be right, wherever the manifest is.
        std::fs::write(dir.join("latest.json.sig"), sign(&pair, b"something else")).unwrap();
        assert!(check_signature(&url, manifest, &public, false).is_err());
        assert!(check_signature(&url, manifest, &public, true).is_err());
        std::fs::write(dir.join("latest.json.sig"), sign(&pair, manifest)).unwrap();
        assert!(check_signature(&url, manifest, &public, false).is_ok());
        assert!(check_signature(&url, manifest, &public, true).is_ok());
        assert!(DEFAULT_MANIFEST.starts_with("https://github.com/parcelrs/parcel/"));
        let _ = std::fs::remove_dir_all(dir);
    }
}
