//! Finds a project's folder again after it was renamed or moved outside Parcel. A folder is remembered by what the
//! disk knows it by, which stays the same whatever it is called.

use std::path::{Path, PathBuf};

/// What tells a folder from every other one on its disk, whatever it is called.
pub fn stamp(dir: &Path) -> Option<String> {
    let m = std::fs::metadata(dir).ok().filter(|m| m.is_dir())?;
    let born = m.created().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_nanos()).unwrap_or(0);
    #[cfg(unix)]
    let number = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let number = 0;
    (number != 0 || born != 0).then(|| format!("{number}:{born}"))
}

/// Where the folder that was `old` is now; None when it was deleted, thrown away or can't be found.
pub fn find(old: &Path, was: &str) -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if let Some(p) = by_number(old, was) { return Some(p).filter(|p| !thrown_away(p)); }
    beside(old, was).filter(|p| !thrown_away(p))
}

fn thrown_away(p: &Path) -> bool { p.components().any(|c| matches!(c.as_os_str().to_str(), Some(".Trash" | ".Trashes" | "$RECYCLE.BIN"))) }

/// macOS opens a folder by its number and says what it is called, wherever on the disk it went.
#[cfg(target_os = "macos")]
fn by_number(old: &Path, was: &str) -> Option<PathBuf> {
    use std::os::{fd::AsRawFd, unix::{ffi::OsStrExt, fs::MetadataExt}};
    unsafe extern "C" { fn fcntl(fd: i32, cmd: i32, ...) -> i32; }
    const F_GETPATH: i32 = 50;
    let number = was.split(':').next()?;
    let disk = std::fs::metadata(old.ancestors().find(|a| a.is_dir())?).ok()?.dev();
    let file = std::fs::File::open(format!("/.vol/{disk}/{number}")).ok()?;
    let mut buf = [0u8; 1024];
    if unsafe { fcntl(file.as_raw_fd(), F_GETPATH, buf.as_mut_ptr()) } != 0 { return None; }
    let end = buf.iter().position(|b| *b == 0)?;
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(&buf[..end]));
    (path != old && stamp(&path).as_deref() == Some(was)).then_some(path)
}

/// Renamed where it was, or a folder above it was: looked for next to the first name that is gone.
fn beside(old: &Path, was: &str) -> Option<PathBuf> {
    let here = old.ancestors().skip(1).find(|a| a.is_dir())?;
    let mut below = old.strip_prefix(here).ok()?.components();
    below.next();
    let below = below.as_path();
    let hits: Vec<PathBuf> = std::fs::read_dir(here).ok()?.flatten().take(5000)
        .map(|e| if below.as_os_str().is_empty() { e.path() } else { e.path().join(below) })
        .filter(|p| stamp(p).as_deref() == Some(was)).collect();
    match hits.as_slice() { [one] => Some(one.clone()), _ => None }
}

/// `text` with `from` taken over to `to` where it names that folder or something in it: a path, a project's key
/// ("dir:…") or a server's mark ("id|…").
pub fn retext(text: &str, from: &str, to: &str) -> Option<String> {
    let starts = std::iter::once(0).chain(text.starts_with("dir:").then_some(4)).chain(text.starts_with("wt:").then_some(3)).chain(text.find('|').map(|i| i + 1));
    for at in starts {
        if let Some(rest) = text[at..].strip_prefix(from) {
            if rest.is_empty() || rest.starts_with(std::path::MAIN_SEPARATOR) { return Some(format!("{}{to}{rest}", &text[..at])); }
        }
    }
    None
}

/// The same through everything kept in `v`, keys too. What is already kept under the new name stays.
pub fn retext_all(v: &mut serde_json::Value, from: &str, to: &str) {
    use serde_json::Value;
    match v {
        Value::String(s) => if let Some(n) = retext(s, from, to) { *s = n; },
        Value::Array(list) => for x in list { retext_all(x, from, to); },
        Value::Object(map) => {
            for x in map.values_mut() { retext_all(x, from, to); }
            let keys: Vec<(String, String)> = map.keys().filter_map(|k| Some((k.clone(), retext(k, from, to)?))).collect();
            for (k, n) in keys { if let Some(x) = map.remove(&k) { map.entry(n).or_insert(x); } }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place() -> PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-moved-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(d.join("work/shop")).unwrap();
        std::fs::create_dir_all(d.join("work/other")).unwrap();
        std::fs::canonicalize(d).unwrap()
    }

    #[test]
    fn a_renamed_folder_is_found_again() {
        let d = place();
        let (old, was) = (d.join("work/shop"), stamp(&d.join("work/shop")).unwrap());
        std::fs::rename(&old, d.join("work/market")).unwrap();
        assert_eq!(find(&old, &was), Some(d.join("work/market")));
        assert_eq!(beside(&old, &was), Some(d.join("work/market")));
        // The folder above it renamed.
        std::fs::rename(d.join("work"), d.join("jobs")).unwrap();
        let old = d.join("work/market");
        assert_eq!(find(&old, &was), Some(d.join("jobs/market")));
        assert_eq!(beside(&old, &was), Some(d.join("jobs/market")));
        // Deleted: nothing takes its place, not even one made anew under another name.
        std::fs::remove_dir_all(d.join("jobs/market")).unwrap();
        std::fs::create_dir_all(d.join("jobs/new")).unwrap();
        assert_eq!(find(&d.join("jobs/market"), &was), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn a_folder_moved_elsewhere_is_found_but_not_in_the_trash() {
        let d = place();
        let (old, was) = (d.join("work/shop"), stamp(&d.join("work/shop")).unwrap());
        std::fs::create_dir_all(d.join("far/away")).unwrap();
        std::fs::rename(&old, d.join("far/away/shop")).unwrap();
        assert_eq!(find(&old, &was), Some(d.join("far/away/shop")));
        std::fs::create_dir_all(d.join(".Trash")).unwrap();
        std::fs::rename(d.join("far/away/shop"), d.join(".Trash/shop")).unwrap();
        assert_eq!(find(&old, &was), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[cfg(unix)]
    #[test]
    fn everything_kept_about_a_folder_follows_it() {
        let mut v = serde_json::json!({
            "projects": ["/w/shop", "/w/shopping"], "names": { "dir:/w/shop": "Shop", "dir:/w/market": "Kept", "dir:/w/shop/app": "App" },
            "marks": { "srv|/w/shop": { "commit": "a" } }, "tabs": [{ "cwd": "/w/shop/src", "n": 2 }], "note": "see /w/shop"
        });
        retext_all(&mut v, "/w/shop", "/w/market");
        assert_eq!(v, serde_json::json!({
            "projects": ["/w/market", "/w/shopping"], "names": { "dir:/w/market": "Kept", "dir:/w/market/app": "App" },
            "marks": { "srv|/w/market": { "commit": "a" } }, "tabs": [{ "cwd": "/w/market/src", "n": 2 }], "note": "see /w/shop"
        }));
    }
}
