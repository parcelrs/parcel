//! Local project files.
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct LocalEntry { pub path: PathBuf, pub name: String, pub is_dir: bool, pub size: u64 }

const HIDDEN: &[&str] = &[".git", ".DS_Store"];

pub fn list(dir: &Path) -> Vec<LocalEntry> {
    let mut out: Vec<LocalEntry> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| {
        let name = e.file_name().to_string_lossy().to_string();
        if HIDDEN.contains(&name.as_str()) { return None; }
        let meta = std::fs::symlink_metadata(e.path()).ok()?;
        if meta.file_type().is_symlink() { return None; }
        Some(LocalEntry { path: e.path(), name, is_dir: meta.is_dir(), size: meta.len() })
    }).collect();
    out.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
    out
}

/// Project files for search (skips heavy and hidden tool folders), at most `limit` entries.
pub fn walk(root: &Path, limit: usize) -> Vec<PathBuf> {
    const SKIP: &[&str] = &[".git", "node_modules", "target", "vendor", "dist", "build", ".next", ".cache", ".idea", ".vscode"];
    let mut out = vec![];
    if limit == 0 { return out; }
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        visited += 1;
        if visited > limit.saturating_mul(2).max(64) { break; }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().to_string();
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() { continue; }
            if ft.is_dir() { if !SKIP.contains(&name.as_str()) && depth < 64 { if stack.len() + visited >= limit.saturating_mul(2).max(64) { break; } stack.push((e.path(), depth + 1)); } } else if name != ".DS_Store" { out.push(e.path()); if out.len() >= limit { return out; } }
        }
    }
    out
}
/// Replace a saved file only after all bytes reach disk, preserving its permissions.
pub fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> anyhow::Result<()> {
    use std::io::Write as _;
    let target = if path.exists() { std::fs::canonicalize(path)? } else { path.to_path_buf() };
    let parent = target.parent().ok_or_else(|| anyhow::anyhow!("File has no parent folder"))?;
    let tmp = parent.join(format!(".parcel-save-{}", uuid::Uuid::new_v4().simple()));
    let result = (|| {
        let mut options = std::fs::OpenOptions::new(); options.write(true).create_new(true);
        #[cfg(unix)] { use std::os::unix::fs::OpenOptionsExt; options.mode(0o600); }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        if let Ok(metadata) = std::fs::metadata(&target) { file.set_permissions(metadata.permissions())?; }
        file.sync_all()?; drop(file);
        std::fs::rename(&tmp, &target)?;
        Ok(())
    })();
    if result.is_err() { let _ = std::fs::remove_file(&tmp); }
    result
}

#[cfg(test)]
mod save_tests {
    use super::*;
    #[test]
    fn atomic_save_replaces_content_and_cleans_up_after_failure() {
        let dir = std::env::temp_dir().join(format!("sc-save-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap(); let file = dir.join("file");
        std::fs::write(&file, "old").unwrap(); write_atomic(&file, b"new").unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), b"new");
        let blocked = dir.join("folder"); std::fs::create_dir(&blocked).unwrap();
        assert!(write_atomic(&blocked, b"cannot replace a folder").is_err());
        assert!(blocked.is_dir()); assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        #[cfg(unix)] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o640)).unwrap();
            let link = dir.join("link"); std::os::unix::fs::symlink(&file, &link).unwrap();
            write_atomic(&link, b"through link").unwrap(); assert!(link.is_symlink());
            assert_eq!(std::fs::read(&file).unwrap(), b"through link");
            assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o640);
        }
        std::fs::remove_dir_all(dir).unwrap();
    }
}
