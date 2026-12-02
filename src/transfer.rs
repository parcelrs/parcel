//! Transfer planning: maps local project files to remote paths and back, with ignore rules.
use crate::config::Connection;
use crate::remote::{self, Session};
use anyhow::{Result, bail};
use globset::{Glob, GlobSet, GlobSetBuilder};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

#[derive(Default)]
pub struct Control {
    paused: AtomicBool,
    cancelled: AtomicBool,
    pub bytes: AtomicU64,
    wake: tokio::sync::Notify,
}

impl Control {
    pub fn paused(&self) -> bool { self.paused.load(Ordering::Acquire) }
    pub fn cancelled(&self) -> bool { self.cancelled.load(Ordering::Acquire) }
    pub fn pause(&self, paused: bool) { self.paused.store(paused, Ordering::Release); self.wake.notify_waiters(); }
    pub fn cancel(&self) { self.cancelled.store(true, Ordering::Release); self.wake.notify_waiters(); }
    pub fn transferred(&self) -> u64 { self.bytes.load(Ordering::Relaxed) }
    pub async fn checkpoint(&self) -> Result<()> {
        loop {
            let wake = self.wake.notified(); tokio::pin!(wake); wake.as_mut().enable();
            if self.cancelled() { bail!("Transfer cancelled"); }
            if !self.paused() { return Ok(()); }
            wake.await;
        }
    }
    async fn until_cancelled(&self) {
        loop {
            let wake = self.wake.notified(); tokio::pin!(wake); wake.as_mut().enable();
            if self.cancelled() { return; }
            wake.await;
        }
    }
    pub fn checkpoint_blocking(&self) -> Result<()> {
        loop {
            if self.cancelled() { bail!("Transfer cancelled"); }
            if !self.paused() { return Ok(()); }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
}

/// Report only bytes successfully written, and check pause/cancel between bounded chunks.
pub async fn copy_async<R, W>(reader: &mut R, writer: &mut W, control: &Control) -> Result<u64>
where R: tokio::io::AsyncRead + Unpin, W: tokio::io::AsyncWrite + Unpin {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let copy = async {
        let mut total = 0; let mut buf = vec![0u8; 64 * 1024];
        loop {
            control.checkpoint().await?;
            let n = tokio::time::timeout(std::time::Duration::from_secs(30), reader.read(&mut buf)).await.map_err(|_| anyhow::anyhow!("Transfer read timed out"))??;
            if n == 0 { break; }
            control.checkpoint().await?;
            tokio::time::timeout(std::time::Duration::from_secs(30), writer.write_all(&buf[..n])).await.map_err(|_| anyhow::anyhow!("Transfer write timed out"))??;
            total += n as u64; control.bytes.fetch_add(n as u64, Ordering::Relaxed);
        }
        control.checkpoint().await?;
        Ok(total)
    };
    tokio::select! { result = copy => result, _ = control.until_cancelled() => bail!("Transfer cancelled") }
}

pub fn copy_blocking(reader: &mut impl std::io::Read, writer: &mut impl std::io::Write, control: &Control) -> Result<u64> {
    let mut total = 0; let mut buf = vec![0u8; 64 * 1024];
    loop {
        control.checkpoint_blocking()?;
        let n = reader.read(&mut buf)?; if n == 0 { break; }
        control.checkpoint_blocking()?; writer.write_all(&buf[..n])?;
        total += n as u64; control.bytes.fetch_add(n as u64, Ordering::Relaxed);
    }
    control.checkpoint_blocking()?;
    Ok(total)
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Direction { Upload, Download }

#[derive(Clone, Debug)]
pub struct Item { pub local: PathBuf, pub remote: String, pub rel: String, pub exists: bool, pub sensitive: bool, pub size: u64 }

#[derive(Clone, Debug)]
#[allow(dead_code)] // remote_root is carried with the plan for retries
pub struct Plan { pub direction: Direction, pub items: Vec<Item>, pub directories: Vec<PathBuf>, pub skipped: Vec<(String, String)>, pub local_root: PathBuf, pub remote_root: String }

const ALWAYS: &[&str] = &[".git", ".vscode", ".stackerftp", ".stackerconnect", ".parcel"];
const DEFAULT_IGNORE: &[&str] = &["node_modules", ".DS_Store", ".idea", "Thumbs.db"];

/// Local folder mapped to the connection's remote path (`context`, relative to the project or subfolder).
pub fn local_root(project: &Path, c: &Connection) -> Result<PathBuf> {
    let base = match &c.source {
        crate::config::Source::Project { root, .. } if normalize(root).starts_with(normalize(project)) => root.as_path(),
        _ => project,
    };
    let ctx = c.context.trim();
    let root = if ctx.is_empty() {
        base.to_path_buf()
    } else {
        let p = Path::new(ctx);
        let norm_p = normalize(p);
        if p.is_absolute() && (p.exists() || norm_p.starts_with(normalize(project))) {
            p.to_path_buf()
        } else {
            base.join(ctx.trim_start_matches(['/', '\\']))
        }
    };
    let root = normalize(&root);
    if !root.starts_with(normalize(project)) { bail!("The local folder of this connection is outside the project.") }
    Ok(root)
}

fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() { match c { Component::ParentDir => { out.pop(); } Component::CurDir => {} other => out.push(other) } }
    out
}

fn ignore_set(c: &Connection) -> GlobSet {
    let mut b = GlobSetBuilder::new();
    let patterns: Vec<String> = if c.ignore.is_empty() { DEFAULT_IGNORE.iter().map(|s| s.to_string()).collect() } else { c.ignore.clone() };
    for p in patterns.iter().map(String::as_str).chain(ALWAYS.iter().copied()) {
        let p = p.trim().trim_start_matches('/').trim_end_matches('/');
        if p.is_empty() { continue; }
        for g in [p.to_string(), format!("**/{p}"), format!("{p}/**"), format!("**/{p}/**")] { if let Ok(g) = Glob::new(&g) { b.add(g); } }
    }
    b.build().unwrap_or_else(|_| GlobSet::empty())
}

pub fn sensitive(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_lowercase();
    name.starts_with(".env") || name.ends_with(".pem") || name.ends_with(".key") || name.starts_with("id_rsa") || name.starts_with("id_ed25519") || name == "sftp.json" || name.contains("secret") || name == ".htpasswd"
}

/// Builds an upload plan and checks which remote files already exist.
pub async fn plan_upload(session: Session, c: Connection, project: PathBuf, files: Vec<PathBuf>) -> Result<Plan> {
    let root = local_root(&project, &c)?;
    let ignore = ignore_set(&c);
    let (mut items, mut skipped) = (vec![], vec![]);
    let mut listings: std::collections::HashMap<String, Vec<remote::Entry>> = Default::default();
    // Folders are uploaded with everything inside them (ignored paths and links are left out).
    let mut expanded = vec![];
    for f in files {
        if f.is_dir() && !f.is_symlink() {
            let mut stack = vec![f];
            while let Some(dir) = stack.pop() {
                for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    let rel = path.strip_prefix(&root).map(|r| r.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/")).unwrap_or_default();
                    if ignore.is_match(&rel) { continue; }
                    match e.file_type() { Ok(t) if t.is_dir() => stack.push(path), Ok(t) if t.is_file() => expanded.push(path), _ => {} }
                }
                if expanded.len() > 5000 { bail!("This folder has more than 5,000 files. Upload smaller folders.") }
            }
        } else { expanded.push(f); }
    }
    for f in expanded {
        let shown = f.strip_prefix(&project).unwrap_or(&f).display().to_string();
        let Ok(rel) = f.strip_prefix(&root) else { skipped.push((shown, "outside the connection's local folder".into())); continue };
        let rel = rel.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
        let meta = match std::fs::symlink_metadata(&f) { Ok(m) => m, Err(_) => { skipped.push((shown, "missing".into())); continue } };
        if meta.file_type().is_symlink() { skipped.push((shown, "symbolic link".into())); continue }
        if !meta.is_file() { skipped.push((shown, "not a file".into())); continue }
        if ignore.is_match(&rel) { skipped.push((shown, "ignored".into())); continue }
        let remote = remote::join(&c.remote_path, &rel);
        let dir = remote::parent(&remote);
        if !listings.contains_key(&dir) { listings.insert(dir.clone(), session.list(dir.clone()).await.unwrap_or_default()); }
        let name = rel.rsplit('/').next().unwrap_or_default();
        let exists = listings[&dir].iter().any(|e| e.name == name);
        items.push(Item { sensitive: sensitive(&rel), local: f, remote, rel, exists, size: meta.len() });
        if items.len() > 5000 { bail!("Select at most 5,000 files per transfer.") }
    }
    Ok(Plan { direction: Direction::Upload, items, directories: vec![], skipped, local_root: root, remote_root: c.remote_path.clone() })
}

/// Reject traversal and existing local symlinks before planning or writing a download.
pub fn destination(root: &Path, rel: &str) -> Result<PathBuf> {
    if rel.is_empty() || rel.contains('\\') || rel.split('/').any(|p| p.is_empty() || p == "." || p == ".." || p.contains(':')) { bail!("Unsafe download path: {rel}"); }
    let mut path = root.to_path_buf();
    if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) { bail!("Download folder is a symbolic link"); }
    for component in Path::new(rel).components() {
        let Component::Normal(component) = component else { bail!("Unsafe download path: {rel}"); };
        path.push(component);
        match std::fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => bail!("Download would follow a symbolic link: {}", path.display()),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(path)
}

pub async fn plan_download(session: Session, c: Connection, project: PathBuf, entries: Vec<remote::Entry>) -> Result<Plan> {
    plan_download_with(&c, &project, entries, move |dir| { let session = session.clone(); async move { session.list(dir).await } }).await
}

async fn plan_download_with<F, Fut>(c: &Connection, project: &Path, entries: Vec<remote::Entry>, mut list: F) -> Result<Plan>
where F: FnMut(String) -> Fut, Fut: std::future::Future<Output = Result<Vec<remote::Entry>>> {
    let root = local_root(project, c)?;
    let base = c.remote_path.trim_end_matches('/');
    let ignore = ignore_set(c);
    let (mut items, mut directories, mut skipped) = (vec![], vec![], vec![]);
    let mut queue: std::collections::VecDeque<_> = entries.into_iter().map(|e| (e, 0usize)).collect();
    let mut visited = std::collections::HashSet::new();
    while let Some((e, depth)) = queue.pop_front() {
        if !visited.insert(e.path.clone()) { continue; }
        if visited.len() > 10_000 || items.len() >= 5_000 || depth > 64 { bail!("This folder is too large or too deep. Download smaller folders."); }
        let rel = if base.is_empty() || base == "/" { e.path.trim_start_matches('/').to_string() } else {
            match e.path.strip_prefix(&format!("{base}/")) { Some(r) => r.to_string(), None => { skipped.push((e.path.clone(), "outside the connection's remote path".into())); continue; } }
        };
        let local = destination(&root, &rel)?;
        if e.is_symlink { skipped.push((e.path.clone(), "symbolic link".into())); continue; }
        if ignore.is_match(&rel) { skipped.push((e.path.clone(), "ignored".into())); continue; }
        if e.is_dir {
            if local.exists() && !local.is_dir() { bail!("A local file blocks this folder: {}", local.display()); }
            directories.push(local);
            for child in list(e.path.clone()).await? {
                // A server listing must only describe immediate children of that directory.
                if child.name.is_empty() || child.name.contains(['/', '\\']) || child.name == "." || child.name == ".." || child.path != remote::join(&e.path, &child.name) { bail!("The server returned an unsafe directory entry"); }
                queue.push_back((child, depth + 1));
            }
        } else {
            items.push(Item { exists: local.exists(), sensitive: sensitive(&rel), local, remote: e.path, rel, size: e.size });
        }
    }
    Ok(Plan { direction: Direction::Download, items, directories, skipped, local_root: root, remote_root: c.remote_path.clone() })
}

pub fn human_size(n: u64) -> String {
    let units = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024. && i < units.len() - 1 { v /= 1024.; i += 1; }
    if i == 0 { format!("{n} B") } else { format!("{v:.1} {}", units[i]) }
}

pub fn human_time(t: std::time::SystemTime) -> String {
    let secs = std::time::SystemTime::now().duration_since(t).map(|d| d.as_secs()).unwrap_or(0);
    match secs {
        0..=59 => "just now".into(),
        60..=3599 => format!("{}m ago", secs / 60),
        3600..=86399 => format!("{}h ago", secs / 3600),
        86400..=2_591_999 => format!("{}d ago", secs / 86400),
        _ => format!("{}mo ago", secs / 2_592_000),
    }
}

/// Files dropped from the OS onto a remote folder: uploaded by name into that folder.
pub async fn plan_drop(session: Session, remote_dir: String, files: Vec<PathBuf>) -> Result<Plan> {
    let listing = session.list(remote_dir.clone()).await.unwrap_or_default();
    let (mut items, mut skipped) = (vec![], vec![]);
    for f in files {
        let name = f.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let meta = match std::fs::symlink_metadata(&f) { Ok(m) => m, Err(_) => { skipped.push((name, "missing".into())); continue } };
        if meta.is_dir() { skipped.push((name, "folders are not uploaded recursively".into())); continue }
        if !meta.is_file() { skipped.push((name, "not a regular file".into())); continue }
        let exists = listing.iter().any(|e| e.name == name);
        items.push(Item { remote: remote::join(&remote_dir, &name), sensitive: sensitive(&name), rel: name, local: f, exists, size: meta.len() });
    }
    Ok(Plan { direction: Direction::Upload, items, directories: vec![], skipped, local_root: PathBuf::new(), remote_root: remote_dir })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use super::*;
    fn connection() -> Connection {
        Connection { id: "test".into(), name: "test".into(), protocol: crate::config::Protocol::Sftp,
            host: "localhost".into(), port: 22, username: "test".into(), password: None, password_key: None,
            private_key_path: None, passphrase: None, passphrase_key: None, agent: false,
            remote_path: "/site".into(), context: String::new(), ignore: vec![], group: String::new(), source: crate::config::Source::Global { index: 0 } }
    }
    fn entry(path: &str, dir: bool) -> remote::Entry {
        remote::Entry { name: path.rsplit('/').next().unwrap().into(), path: path.into(), is_dir: dir, is_symlink: false, size: if dir { 0 } else { 10 }, modified: None }
    }
    #[tokio::test]
    async fn recursive_download_keeps_empty_folders_deduplicates_and_ignores_links() {
        let root = std::env::temp_dir().join(format!("sc-plan-{}", uuid::Uuid::new_v4()));
        let mut link = entry("/site/assets/link", true); link.is_symlink = true;
        let plan = plan_download_with(&connection(), &root, vec![entry("/site/assets", true), entry("/site/assets/a.txt", false)], move |dir| {
            let entries = if dir == "/site/assets" { vec![entry("/site/assets/a.txt", false), entry("/site/assets/empty", true), entry("/site/assets/node_modules", true), link.clone()] } else { vec![] };
            async { Ok(entries) }
        }).await.unwrap();
        assert_eq!(plan.items.len(), 1); assert_eq!(plan.items[0].rel, "assets/a.txt");
        assert_eq!(plan.directories, [root.join("assets"), root.join("assets/empty")]);
        assert_eq!(plan.skipped.len(), 2);
    }
    #[tokio::test]
    async fn unsafe_and_unreadable_remote_folders_do_not_produce_partial_plans() {
        let root = std::env::temp_dir().join("sc-plan-safe");
        let bad = plan_download_with(&connection(), &root, vec![entry("/site/a", true)], |_| async { Ok(vec![entry("/site/a/../../escape", false)]) }).await;
        assert!(bad.is_err());
        assert!(plan_download_with(&connection(), &root, vec![entry("/site/a", true)], |_| async { anyhow::bail!("Permission denied") }).await.is_err());
        for path in ["../outside", "a/../outside", "/absolute", "a\\outside", "a//b", "C:/outside"] { assert!(destination(&root, path).is_err(), "{path}"); }
    }
    #[cfg(unix)]
    #[test]
    fn download_cannot_follow_a_local_symlink() {
        let root = std::env::temp_dir().join(format!("sc-link-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        std::os::unix::fs::symlink(std::env::temp_dir(), root.join("link")).unwrap();
        assert!(destination(&root, "link/outside.txt").is_err());
        std::fs::remove_dir_all(root).unwrap();
    }
    #[tokio::test]
    async fn paused_copy_resumes_at_the_same_byte_position() {
        let data = vec![42u8; 180_000]; let mut reader = data.as_slice(); let mut out = vec![];
        let control = Control::default(); control.pause(true);
        let copy = copy_async(&mut reader, &mut out, &control); tokio::pin!(copy);
        assert!(tokio::time::timeout(std::time::Duration::from_millis(20), &mut copy).await.is_err());
        assert_eq!(control.transferred(), 0);
        control.pause(false);
        assert_eq!(copy.await.unwrap(), data.len() as u64);
        assert_eq!(control.transferred(), data.len() as u64);
        // Drop the pinned future before reading the output it borrowed.
    }
    #[tokio::test]
    async fn cancellation_interrupts_a_stalled_read_and_a_paused_transfer() {
        for paused in [false, true] {
            let (mut reader, _writer) = tokio::io::duplex(64);
            let control = Arc::new(Control::default()); control.pause(paused); let c = control.clone();
            let task = tokio::spawn(async move { let mut out = vec![]; copy_async(&mut reader, &mut out, &c).await });
            tokio::task::yield_now().await; control.cancel();
            assert!(tokio::time::timeout(std::time::Duration::from_secs(1), task).await.unwrap().unwrap().is_err());
            assert_eq!(control.transferred(), 0);
        }
    }
    #[test]
    fn blocking_copy_reports_written_bytes_and_honors_cancellation() {
        let data = vec![9u8; 140_000]; let mut out = vec![]; let control = Control::default();
        assert_eq!(copy_blocking(&mut data.as_slice(), &mut out, &control).unwrap(), data.len() as u64);
        assert_eq!(out, data); assert_eq!(control.transferred(), data.len() as u64);
        control.cancel(); let mut untouched = vec![];
        assert!(copy_blocking(&mut data.as_slice(), &mut untouched, &control).is_err()); assert!(untouched.is_empty());
    }
}
