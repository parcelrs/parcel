//! Git operations run with literal pathspecs, bounded subprocesses, and no terminal prompts.
use anyhow::{Context as _, Result, bail};
use std::ffi::OsString;
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct Change {
    pub path: String,
    pub status: char,
    pub staged: bool,
    pub unstaged: bool,
    pub conflicted: bool,
}
#[derive(Clone, Debug)]
pub struct Commit { pub hash: String, pub short: String, pub subject: String, pub author: String, pub when: String,
    /// Commit time, seconds since 1970 (for History's Today / Week filter).
    pub time: i64,
    /// Its parents' full hashes (two or more for a merge), for History's graph.
    pub parents: Vec<String>,
    /// Branches and tags pointing at it ("main", "origin/main", "tag: v1.0"), without HEAD and origin/HEAD.
    pub refs: Vec<String>,
    /// HEAD points at it: the checked-out commit.
    pub head: bool }

#[derive(Clone, Debug, Default)]
pub struct RepoStatus {
    pub branch: Option<String>,
    pub upstream: Option<String>,
    pub has_remote: bool,
    pub pr_url: Option<String>,
    pub ahead: usize,
    pub behind: usize,
    pub staged: usize,
    pub unstaged: usize,
    pub untracked: usize,
    pub conflicts: usize,
}
impl RepoStatus {
    pub fn clean(&self) -> bool { self.staged == 0 && self.unstaged == 0 && self.untracked == 0 && self.conflicts == 0 }
}

/// The pipe readers run concurrently so a full stderr/stdout pipe cannot deadlock `git`.
fn run(root: &Path, args: &[OsString], timeout: Duration, allow_diff: bool) -> Result<Vec<u8>> {
    let mut cmd = Command::new("git");
    cmd.arg("--literal-pathspecs").arg("-C").arg(root).args(args)
        .env("GIT_TERMINAL_PROMPT", "0").env("GIT_PAGER", "cat").env("LC_MESSAGES", "C").env_remove("LANGUAGE")
        .env("GIT_OPTIONAL_LOCKS", "0").stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    #[cfg(unix)] { use std::os::unix::process::CommandExt as _; cmd.process_group(0); }
    let mut child = cmd.spawn().context("Could not start git. Install Git and try again")?;
    let stdout = child.stdout.take().context("Could not read git output")?;
    let stderr = child.stderr.take().context("Could not read git errors")?;
    let (tx, rx) = mpsc::channel();
    for (kind, pipe) in [(false, Box::new(stdout) as Box<dyn Read + Send>), (true, Box::new(stderr) as Box<dyn Read + Send>)] {
        let tx = tx.clone();
        std::thread::spawn(move || {
            let mut bytes = vec![];
            let result = pipe.take(32 * 1024 * 1024 + 1).read_to_end(&mut bytes);
            let _ = tx.send((kind, result.map(|_| bytes)));
        });
    }
    drop(tx);
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? { break status; }
        if started.elapsed() >= timeout {
            // Hooks and SSH may have inherited the pipes; stop the process group we created.
            #[cfg(unix)] { let _ = Command::new("/bin/kill").args(["-KILL", "--", &format!("-{}", child.id())]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
            #[cfg(windows)] { let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
            let _ = child.kill(); let _ = child.wait();
            bail!("Git took too long and was stopped. Check the repository or network connection and try again.");
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let (mut stdout, mut stderr) = (vec![], vec![]);
    for _ in 0..2 {
        let (error, bytes) = rx.recv_timeout(Duration::from_secs(2)).context("Git output did not close")?;
        if error { stderr = bytes?; } else { stdout = bytes?; }
    }
    if stdout.len() > 32 * 1024 * 1024 || stderr.len() > 32 * 1024 * 1024 { bail!("Git output is too large to display. Narrow the selection and try again."); }
    if !status.success() && !(allow_diff && status.code() == Some(1)) {
        let message = String::from_utf8_lossy(&stderr).trim().to_string();
        bail!("{}", if message.is_empty() { "Git could not complete the operation" } else { &message });
    }
    Ok(stdout)
}
fn command(root: &Path, args: &[&str]) -> Result<Vec<u8>> { run(root, &args.iter().map(OsString::from).collect::<Vec<_>>(), Duration::from_secs(15), false) }
fn text(bytes: Vec<u8>) -> Result<String> { String::from_utf8(bytes).context("This repository contains a file name that is not UTF-8") }
/// Diff text for display: a file in Latin-1 or Windows-1254 still shows (its odd bytes as �) instead of vanishing.
fn lossy(bytes: Vec<u8>) -> String { String::from_utf8(bytes).unwrap_or_else(|e| String::from_utf8_lossy(e.as_bytes()).into_owned()) }
fn git(root: &Path, args: &[&str]) -> Result<String> { text(command(root, args)?) }
/// For what changes the repository (switch, merge, push, removing a worktree): a checkout of a big tree or a push
/// over a slow line takes minutes, and stopping it half-way leaves a half-switched tree behind.
const LONG: Duration = Duration::from_secs(600);
fn git_long(root: &Path, args: &[&str]) -> Result<String> { text(run(root, &args.iter().map(OsString::from).collect::<Vec<_>>(), LONG, false)?) }
fn has_head(root: &Path) -> bool { command(root, &["rev-parse", "--verify", "HEAD"]).is_ok() }
fn prefix(root: &Path) -> Result<String> { Ok(git(root, &["rev-parse", "--show-prefix"])?.trim_end_matches('\n').to_string()) }
fn valid_commit(hash: &str) -> Result<()> {
    if !(4..=64).contains(&hash.len()) || !hash.bytes().all(|c| c.is_ascii_hexdigit()) { bail!("Invalid commit"); }
    Ok(())
}

/// One line of a file's diff, with its line numbers in the old and new version.
#[derive(Clone, Debug, PartialEq)]
pub enum DiffLine { Hunk(String), Context(u32, u32, String), Add(u32, String), Del(u32, String), More(usize) }

/// A changed file's diff, as shown in the Changes view.
#[derive(Clone, Debug)]
pub struct FileDiff { pub path: String, pub status: char, pub lines: Vec<DiffLine>, pub added: u32, pub removed: u32, pub binary: bool, pub deferred: bool }

/// Lines kept per file; the rest is summarized, so a huge generated file can't slow the view down.
const DIFF_LINES_PER_FILE: usize = 3000;

pub fn changes_diff_selected(root: &Path, scope: u8, base: Option<&str>, selected: &[String]) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = if scope == 3 {
        let Some(range) = committed_range(root, base.unwrap_or("main")) else { return vec![] };
        let names = git(root, &["diff", "--name-status", "-z", "--no-renames", "--relative", &range]).unwrap_or_default();
        files_with_stats(&names, "").into_iter().map(|(c, _)| FileDiff { path: c.path, status: c.status, lines: vec![], added: 0, removed: 0, binary: false, deferred: true }).collect()
    } else {
        status_and_changes(root).map(|(_, changes)| changes.into_iter().filter(|c| match scope { 1 => c.staged, 2 => c.unstaged || c.status == 'U' || c.conflicted || !c.staged, _ => true })
            .map(|c| FileDiff { path: c.path, status: c.status, lines: vec![], added: 0, removed: 0, binary: false, deferred: true }).collect()).unwrap_or_default()
    };
    if files.len() <= 256 { return changes_diff_eager(root, scope, base); }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let wanted = if selected.is_empty() { files.first().map(|f| vec![f.path.clone()]).unwrap_or_default() } else { selected.to_vec() };
    let mut budget: usize = 8 * 1024 * 1024;
    for path in wanted.iter().take(16) {
        if budget == 0 { break; }
        if let Ok(i) = files.binary_search_by(|f| f.path.as_str().cmp(path)) {
            if let Some(file) = read_file_diff(root, scope, base, path, files[i].status == 'U') {
                let weight = diff_text_bytes(&file);
                // Always allow the focused file; defer additional bodies once full.
                if weight <= budget || path == &wanted[0] { files[i] = file; budget = budget.saturating_sub(weight); }
            }
        }
    }
    files
}

pub fn diff_text_bytes(file: &FileDiff) -> usize {
    file.lines.iter().map(|l| match l { DiffLine::Hunk(s) | DiffLine::Context(_, _, s) | DiffLine::Add(_, s) | DiffLine::Del(_, s) => s.len(), DiffLine::More(_) => 0 }).sum()
}

/// One literal repository-relative path. Used when a deferred file is expanded.
pub fn read_file_diff(root: &Path, scope: u8, base: Option<&str>, path: &str, untracked: bool) -> Option<FileDiff> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, Component::Normal(_))) { return None; }
    if untracked && scope != 1 && scope != 3 {
        let mut f = FileDiff { path: path.into(), status: 'U', lines: vec![], added: 0, removed: 0, binary: false, deferred: false };
        let full = root.join(path);
        let meta = std::fs::metadata(&full).ok()?;
        if meta.len() > 2 * 1024 * 1024 { f.binary = true; return Some(f); }
        let mut bytes = vec![];
        std::fs::File::open(full).ok()?.take(2 * 1024 * 1024 + 1).read_to_end(&mut bytes).ok()?;
        if bytes.len() > 2 * 1024 * 1024 || bytes.contains(&0) { f.binary = true; return Some(f); }
        let text = String::from_utf8_lossy(&bytes);
        let total = text.lines().count();
        f.added = total as u32;
        f.lines.push(DiffLine::Hunk(format!("@@ -0,0 +1,{total} @@")));
        f.lines.extend(text.lines().take(DIFF_LINES_PER_FILE).enumerate().map(|(i, l)| DiffLine::Add(i as u32 + 1, l.into())));
        if total > DIFF_LINES_PER_FILE { f.lines.push(DiffLine::More(total - DIFF_LINES_PER_FILE)); }
        return Some(f);
    }
    let args = file_diff_args(root, scope, base, path, true)?;
    let raw = run(root, &args, Duration::from_secs(30), true).ok()?;
    let raw = lossy(raw);
    parse_diff(&raw).into_iter().next().or_else(|| Some(FileDiff { path: path.into(), status: 'M', lines: vec![], added: 0, removed: 0, binary: false, deferred: false }))
}

/// The `git diff` that gives one file's changes in a Changes scope (0 all, 1 staged, 2 not staged, 3 committed).
/// `relative`: paths as seen from `root`; a patch that is to be applied again keeps them from the repository's top.
fn file_diff_args(root: &Path, scope: u8, base: Option<&str>, path: &str, relative: bool) -> Option<Vec<OsString>> {
    let mut args: Vec<OsString> = ["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv", "-U3"].into_iter().map(Into::into).collect();
    if relative { args.push("--relative".into()); }
    match scope {
        3 => args.push(committed_range(root, base.unwrap_or("main"))?.into()),
        1 => args.push("--cached".into()),
        0 if has_head(root) => args.push("HEAD".into()),
        0 => args.push("--cached".into()),
        _ => {}
    }
    args.extend([OsString::from("--"), OsString::from(path)]);
    Some(args)
}

/// What to do with one hunk of a file's diff.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HunkAct {
    /// Put it in the index (a hunk of the not-staged scope).
    Stage,
    /// Take it out of the index again (a hunk of the staged scope).
    Unstage,
    /// Take it out of the file on disk.
    Revert,
}

/// A file's diff text split into what comes before the first hunk and each hunk, as git wrote them.
fn split_hunks(raw: &str) -> (String, Vec<String>) {
    let (mut head, mut hunks) = (String::new(), Vec::<String>::new());
    for line in raw.split_inclusive('\n') {
        // A line of the file always starts with ' ', '+', '-' or '\' inside a hunk, so "@@ " is only ever a heading.
        if line.starts_with("@@ ") { hunks.push(String::new()); }
        match hunks.last_mut() { Some(h) => h.push_str(line), None => head.push_str(line) }
    }
    (head, hunks)
}

/// Stages, unstages or reverts the hunk of `path` that begins with `heading` (its `@@ -a,b +c,d @@` line as the
/// Changes view shows it). The diff is read again first, so a file that has changed since the view was drawn
/// is refused rather than patched at the wrong place.
pub fn apply_hunk(root: &Path, scope: u8, base: Option<&str>, path: &str, heading: &str, act: HunkAct) -> Result<String> {
    let relative = Path::new(path);
    if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, Component::Normal(_))) { bail!("Not a file of this project"); }
    let args = file_diff_args(root, scope, base, path, false).context("Could not work out this file's changes")?;
    let raw = String::from_utf8(run(root, &args, Duration::from_secs(30), true)?).context("This file's changes are not text")?;
    let (head, hunks) = split_hunks(&raw);
    let Some(hunk) = hunks.iter().find(|h| h.lines().next() == Some(heading)) else { bail!("{path} has changed since; look at its new changes and try again.") };
    let patch = format!("{head}{hunk}");
    let tmp = std::env::temp_dir().join(format!("parcel-hunk-{}.patch", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, patch)?;
    let tmp_arg = tmp.to_string_lossy().to_string();
    let mut apply = vec!["apply", "--whitespace=nowarn"];
    match act { HunkAct::Stage => apply.push("--cached"), HunkAct::Unstage => apply.extend(["--cached", "--reverse"]), HunkAct::Revert => apply.push("--reverse") }
    apply.push(&tmp_arg);
    let applied = git(root, &apply);
    let _ = std::fs::remove_file(&tmp);
    if applied.is_err() { bail!("That change no longer fits {path} (it has been edited around it), so nothing was changed."); }
    Ok(match act { HunkAct::Stage => "Staged the change", HunkAct::Unstage => "Unstaged the change", HunkAct::Revert => "Reverted the change" }.into())
}

/// What one commit changed (against its first parent), for a file opened from History. Large commits list
/// every file and load bodies only for `selected` (the first file when none), like the Changes view.
pub fn commit_diff_selected(root: &Path, hash: &str, selected: &[String]) -> Vec<FileDiff> {
    if valid_commit(hash).is_err() { return vec![]; }
    // `show` with first-parent, like `commit_files`: a merge lists what it brought in.
    let names = git(root, &["-c", "core.quotePath=false", "show", "--format=", "-z", "--name-status", "--no-renames", "--relative", "--diff-merges=first-parent", hash, "--"]).unwrap_or_default();
    let mut files: Vec<FileDiff> = files_with_stats(&names, "").into_iter().map(|(c, _)| FileDiff { path: c.path, status: c.status, lines: vec![], added: 0, removed: 0, binary: false, deferred: true }).collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    if files.len() <= 256 {
        let args: Vec<OsString> = ["-c", "core.quotePath=false", "show", "--format=", "-p", "--no-color", "--no-ext-diff", "--no-textconv", "-U3", "--no-renames", "--relative", "--diff-merges=first-parent", hash, "--"].into_iter().map(Into::into).collect();
        if let Some(raw) = run(root, &args, Duration::from_secs(30), false).ok().map(lossy) {
            let mut parsed = parse_diff(&raw);
            parsed.sort_by(|a, b| a.path.cmp(&b.path));
            // Files whose diff is empty (mode-only changes) still show, with no lines.
            for f in files.iter_mut() { if let Ok(i) = parsed.binary_search_by(|p| p.path.cmp(&f.path)) { *f = parsed[i].clone(); } else { f.deferred = false; } }
            return files;
        }
    }
    let wanted = if selected.is_empty() { files.first().map(|f| vec![f.path.clone()]).unwrap_or_default() } else { selected.to_vec() };
    let mut budget: usize = 8 * 1024 * 1024;
    for path in wanted.iter().take(16) {
        if budget == 0 { break; }
        if let Ok(i) = files.binary_search_by(|f| f.path.as_str().cmp(path)) {
            if let Some(file) = read_commit_file_diff(root, hash, path) {
                let weight = diff_text_bytes(&file);
                if weight <= budget || path == &wanted[0] { files[i] = file; budget = budget.saturating_sub(weight); }
            }
        }
    }
    files
}

/// One file's diff in a commit. Used when a deferred file of a large commit is expanded.
pub fn read_commit_file_diff(root: &Path, hash: &str, path: &str) -> Option<FileDiff> {
    valid_commit(hash).ok()?;
    let relative = Path::new(path);
    if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, Component::Normal(_))) { return None; }
    let mut args: Vec<OsString> = ["-c", "core.quotePath=false", "show", "--format=", "-p", "--no-color", "--no-ext-diff", "--no-textconv", "-U3", "--no-renames", "--relative", "--diff-merges=first-parent", hash].into_iter().map(Into::into).collect();
    args.extend([OsString::from("--"), OsString::from(path)]);
    let raw = lossy(run(root, &args, Duration::from_secs(30), false).ok()?);
    parse_diff(&raw).into_iter().next().or_else(|| Some(FileDiff { path: path.into(), status: 'M', lines: vec![], added: 0, removed: 0, binary: false, deferred: false }))
}

/// Every changed file's diff for the Changes view. `scope`: 0 all changes (against HEAD), 1 staged, 2 not staged.
/// Untracked files are included (as all added) except in the staged scope.
fn changes_diff_eager(root: &Path, scope: u8, base: Option<&str>) -> Vec<FileDiff> {
    let mut args: Vec<OsString> = ["-c", "core.quotePath=false", "diff", "--no-color", "--no-ext-diff", "--no-textconv", "-U3", "--relative"].into_iter().map(Into::into).collect();
    // 3: what this branch's commits changed (see `committed_range`); no untracked files.
    if scope == 3 {
        let Some(range) = committed_range(root, base.unwrap_or("main")) else { return vec![] };
        args.push(range.into());
        let raw = run(root, &args, Duration::from_secs(30), true).ok().map(lossy).unwrap_or_default();
        let mut files = parse_diff(&raw);
        files.sort_by(|a, b| a.path.cmp(&b.path));
        return files;
    }
    match scope {
        1 => args.push("--cached".into()),
        0 if has_head(root) => args.push("HEAD".into()),
        0 => args.push("--cached".into()),
        _ => {}
    }
    let raw = run(root, &args, Duration::from_secs(30), true).ok().map(lossy).unwrap_or_default();
    let mut files = parse_diff(&raw);
    if scope != 1 {
        let out = run(root, &["ls-files".into(), "--others".into(), "--exclude-standard".into(), "-z".into()], Duration::from_secs(15), false).unwrap_or_default();
        let mut budget = 8 * 1024 * 1024;
        for path in String::from_utf8_lossy(&out).split('\0').filter(|p| !p.is_empty()) {
            let len = std::fs::metadata(root.join(path)).map(|m| m.len()).unwrap_or(0);
            if len <= 2 * 1024 * 1024 && len > budget {
                files.push(FileDiff { path: path.into(), status: 'U', lines: vec![], added: 0, removed: 0, binary: false, deferred: true });
            } else if let Some(file) = read_file_diff(root, scope, base, path, true) {
                budget = budget.saturating_sub(len);
                files.push(file);
            }
        }
    }
    files.sort_by(|a, b| a.path.cmp(&b.path));
    files
}

/// Parses `git diff` output into files and numbered lines.
pub fn parse_diff(raw: &str) -> Vec<FileDiff> {
    let mut files: Vec<FileDiff> = vec![];
    let (mut old, mut new) = (0u32, 0u32);
    let mut kept = 0usize;
    let mut skipped = 0usize;
    // Inside a hunk every line is content: a removed "-- note" reads "--- note" and an added "++ x" reads "+++ x",
    // which are not file headers there.
    let mut in_hunk = false;
    let flush = |f: &mut FileDiff, skipped: &mut usize| { if *skipped > 0 { f.lines.push(DiffLine::More(*skipped)); *skipped = 0; } };
    for line in raw.lines() {
        if let Some(rest) = line.strip_prefix("diff --git ") {
            if let Some(f) = files.last_mut() { flush(f, &mut skipped); }
            // "a/path b/path"; the exact path comes from the +++ / --- lines when there are any.
            let guess = rest.rsplit_once(" b/").map(|(_, b)| b.to_string()).unwrap_or_default();
            files.push(FileDiff { path: guess, status: 'M', lines: vec![], added: 0, removed: 0, binary: false, deferred: false });
            kept = 0;
            in_hunk = false;
            continue;
        }
        let Some(f) = files.last_mut() else { continue };
        if line.starts_with("new file mode") { f.status = 'A'; }
        else if line.starts_with("deleted file mode") { f.status = 'D'; }
        else if let Some(to) = line.strip_prefix("rename to ") { f.path = to.to_string(); f.status = 'R'; }
        else if line.starts_with("Binary files ") { f.binary = true; }
        else if let Some(p) = line.strip_prefix("+++ ").filter(|_| !in_hunk) { if let Some(p) = p.strip_prefix("b/") { f.path = p.to_string(); } }
        else if let Some(p) = line.strip_prefix("--- ").filter(|_| !in_hunk) { if let Some(p) = p.strip_prefix("a/") { if f.status == 'D' { f.path = p.to_string(); } } }
        else if line.starts_with("@@") {
            in_hunk = true;
            // @@ -old,count +new,count @@ context
            let nums: Vec<u32> = line.split_whitespace().skip(1).take(2).map(|t| t[1..].split(',').next().and_then(|n| n.parse().ok()).unwrap_or(0)).collect();
            old = nums.first().copied().unwrap_or(0); new = nums.get(1).copied().unwrap_or(0);
            if kept < DIFF_LINES_PER_FILE { f.lines.push(DiffLine::Hunk(line.to_string())); }
        }
        else if let Some(t) = line.strip_prefix('+') { f.added += 1; if kept < DIFF_LINES_PER_FILE { f.lines.push(DiffLine::Add(new, t.to_string())); kept += 1; } else { skipped += 1; } new += 1; }
        else if let Some(t) = line.strip_prefix('-') { f.removed += 1; if kept < DIFF_LINES_PER_FILE { f.lines.push(DiffLine::Del(old, t.to_string())); kept += 1; } else { skipped += 1; } old += 1; }
        else if let Some(t) = line.strip_prefix(' ') { if kept < DIFF_LINES_PER_FILE { f.lines.push(DiffLine::Context(old, new, t.to_string())); kept += 1; } else { skipped += 1; } old += 1; new += 1; }
    }
    if let Some(f) = files.last_mut() { flush(f, &mut skipped); }
    files
}

/// The current commit's full hash.
/// A stamp of the work in a repository: HEAD, the diff against it and the untracked files (names, sizes,
/// times). Two equal stamps mean nothing was changed, committed or added in between. None outside a repository.
/// Read from the repository's top, whichever folder inside it `dir` is.
pub fn work_stamp(dir: &Path) -> Option<u64> {
    use std::hash::{Hash as _, Hasher as _};
    let top = PathBuf::from(git(dir, &["rev-parse", "--show-toplevel"]).ok()?.trim_end_matches(['\n', '\r']));
    let root = top.as_path();
    let mut h = std::collections::hash_map::DefaultHasher::new();
    head(root).hash(&mut h);
    // Staged and unstaged apart, so a repository without a commit yet counts what was added too.
    command(root, &["diff", "--cached", "--no-ext-diff", "--binary"]).ok()?.hash(&mut h);
    command(root, &["diff", "--no-ext-diff", "--binary"]).ok()?.hash(&mut h);
    let others = command(root, &["ls-files", "--others", "--exclude-standard", "-z"]).ok()?;
    for p in others.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        p.hash(&mut h);
        if let Ok(m) = std::fs::metadata(root.join(String::from_utf8_lossy(p).as_ref())) { m.len().hash(&mut h); m.modified().ok().hash(&mut h); }
    }
    Some(h.finish())
}

pub fn head(root: &Path) -> Option<String> { git(root, &["rev-parse", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) }

/// Files changed between `commit` and HEAD, relative to the project folder, with their status letter.
pub fn changed_since(root: &Path, commit: &str) -> Vec<(String, char)> {
    if commit.starts_with('-') { return vec![]; }
    let out = git(root, &["-c", "core.quotePath=false", "diff", "--name-status", "-z", "--no-renames", "--relative", commit, "HEAD"]).unwrap_or_default();
    let parts: Vec<&str> = out.split('\0').map(|p| p.trim_start_matches('\n')).filter(|p| !p.is_empty()).collect();
    parts.chunks(2).filter_map(|c| Some((c.get(1)?.to_string(), c.first()?.chars().next().unwrap_or('M')))).collect()
}

/// Commits on this branch not yet in `base` ("base...HEAD"), or, on the base branch itself, commits not yet
/// pushed ("@{u}..HEAD"). None when there is nothing to compare with.
/// What a pull request's text is written from: the branch's commits since `base` (subjects and bodies) and
/// a summary of the files it changes; and the repository's pull request template, when it has one.
pub fn pr_context(root: &Path, base: &str) -> (String, Option<String>) {
    let range = committed_range(root, base).unwrap_or_else(|| "HEAD~1..HEAD".into());
    let ours = range.replace("...", "..");
    let log = git(root, &["log", "--no-merges", "-n", "60", "--format=- %s%n%b", &ours]).unwrap_or_default();
    let stat = git(root, &["diff", "--stat=120", &range]).unwrap_or_default();
    let template = [".github/pull_request_template.md", ".github/PULL_REQUEST_TEMPLATE.md", "pull_request_template.md", "PULL_REQUEST_TEMPLATE.md", "docs/pull_request_template.md"]
        .iter().map(|f| root.join(f)).find(|p| p.is_file())
        .or_else(|| std::fs::read_dir(root.join(".github/PULL_REQUEST_TEMPLATE")).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|x| x == "md")))
        .and_then(|p| std::fs::read_to_string(p).ok());
    (format!("Commits:\n{}\nFiles changed:\n{}", log.trim_end(), stat.trim_end()), template)
}

pub fn committed_range(root: &Path, base: &str) -> Option<String> {
    let current = branch(root);
    let exists = |r: &str| command(root, &["rev-parse", "--verify", "--quiet", r]).is_ok();
    if current.as_deref() != Some(base) {
        for r in [base.to_string(), format!("origin/{base}")] { if exists(&r) { return Some(format!("{r}...HEAD")); } }
    }
    exists("@{u}").then(|| "@{u}..HEAD".to_string())
}

/// A commit on this branch that the base branch (or the upstream) doesn't have yet, with its files.
#[derive(Clone, Debug)]
pub struct CommitGroup { pub hash: String, pub subject: String, pub files: Vec<(Change, (u32, u32))>, pub added: u32, pub removed: u32 }

/// The branch's own commits (see `committed_range`), newest first, each with the files it changed. At most 50.
pub fn committed_commits(root: &Path, base: &str) -> Vec<CommitGroup> {
    let Some(range) = committed_range(root, base) else { return vec![] };
    // Only this side: "base...HEAD" lists both sides' commits for log, "base..HEAD" is ours.
    let ours = range.replace("...", "..");
    let log = git(root, &["log", "--no-merges", "-n", "50", "--format=%H%x1f%s", &ours]).unwrap_or_default();
    log.lines().filter_map(|l| l.split_once('\x1f')).map(|(hash, subject)| {
        let names = git(root, &["-c", "core.quotePath=false", "diff-tree", "--no-commit-id", "-r", "-z", "--name-status", "--no-renames", "--relative", "--root", hash]).unwrap_or_default();
        let stats = git(root, &["-c", "core.quotePath=false", "diff-tree", "--no-commit-id", "-r", "-z", "--numstat", "--no-renames", "--relative", "--root", hash]).unwrap_or_default();
        let files = files_with_stats(&names, &stats);
        let (added, removed) = files.iter().fold((0, 0), |t, (_, s)| (t.0 + s.0, t.1 + s.1));
        CommitGroup { hash: hash.to_string(), subject: subject.to_string(), files, added, removed }
    }).collect()
}

/// Pairs `--name-status -z` with `--numstat -z` output.
fn files_with_stats(names: &str, stats: &str) -> Vec<(Change, (u32, u32))> {
    let mut counts = std::collections::HashMap::new();
    for rec in stats.split('\0') {
        let mut f = rec.splitn(3, '\t');
        if let (Some(a), Some(d), Some(p)) = (f.next(), f.next(), f.next()) { counts.insert(p.trim_start_matches('\n').to_string(), (a.trim().parse().unwrap_or(0), d.parse().unwrap_or(0))); }
    }
    let parts: Vec<&str> = names.split('\0').map(|p| p.trim_start_matches('\n')).filter(|p| !p.is_empty()).collect();
    parts.chunks(2).filter_map(|c| {
        let (st, path) = (c.first()?, c.get(1)?);
        let status = st.chars().next().unwrap_or('M');
        Some((Change { path: path.to_string(), status, staged: false, unstaged: false, conflicted: false }, counts.get(*path).copied().unwrap_or((0, 0))))
    }).collect()
}

/// Bulk tracked statistics come from Git. Optional content inspection has one
/// shared budget; a repository with generated files cannot trigger 50,000 reads
/// every polling interval. Missing per-file counts stay unknown in the UI.
pub fn line_stats_and_hidden(root: &Path, changes: &[Change]) -> ((std::collections::HashMap<String, (u32, u32)>, std::collections::HashMap<String, (u32, u32)>), std::collections::HashMap<PathBuf, usize>) {
    fn parse(raw: &str) -> std::collections::HashMap<String, (u32, u32)> {
        let mut out = std::collections::HashMap::new();
        let mut parts = raw.split('\0');
        while let Some(rec) = parts.next() {
            let mut f = rec.splitn(3, '\t');
            let (Some(a), Some(d), Some(path)) = (f.next(), f.next(), f.next()) else { continue };
            let path = if path.is_empty() { let _ = parts.next(); parts.next().unwrap_or_default().to_string() } else { path.to_string() };
            if let (Ok(a), Ok(d)) = (a.trim().parse(), d.parse()) { out.insert(path, (a, d)); }
        }
        out
    }
    let mut unstaged = git(root, &["diff", "--numstat", "-z", "--relative"]).map(|r| parse(&r)).unwrap_or_default();
    let staged = if has_head(root) { git(root, &["diff", "--cached", "--numstat", "-z", "--relative"]).map(|r| parse(&r)).unwrap_or_default() } else { Default::default() };
    let mut hidden = std::collections::HashMap::new();
    let mut remaining = 8 * 1024 * 1024;
    for c in changes.iter().filter(|c| c.status != 'D').take(512) {
        let path = root.join(&c.path);
        let Ok(meta) = std::fs::metadata(&path) else { continue };
        if !meta.is_file() || meta.len() > 2 * 1024 * 1024 || meta.len() > remaining { continue; }
        let Ok(file) = std::fs::File::open(&path) else { continue };
        let mut bytes = vec![];
        if file.take(meta.len().min(remaining) + 1).read_to_end(&mut bytes).is_err() { continue; }
        if bytes.len() as u64 > meta.len().min(remaining) { continue; }
        remaining = remaining.saturating_sub(bytes.len() as u64);
        if bytes.contains(&0) { continue; }
        if c.status == 'U' && !c.staged { unstaged.insert(c.path.clone(), (bytecount_lines(&bytes), 0)); }
        if let Ok(text) = std::str::from_utf8(&bytes) {
            let count = crate::hidden::count(text.strip_prefix('\u{FEFF}').unwrap_or(text));
            if count > 0 { hidden.insert(path, count); }
        }
        if remaining == 0 { break; }
    }
    ((unstaged, staged), hidden)
}

fn bytecount_lines(b: &[u8]) -> u32 {
    let n = b.iter().filter(|&&c| c == b'\n').count() as u32;
    if b.last().is_some_and(|&c| c != b'\n') { n + 1 } else { n }
}

/// Branches to switch to: local ones first, then remote ones that have no local branch yet ("origin/feature").
pub fn branches(root: &Path) -> Vec<String> {
    let local: Vec<String> = git(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/heads"]).unwrap_or_default().lines().map(str::to_string).filter(|l| !l.is_empty()).collect();
    let remote: Vec<String> = git(root, &["for-each-ref", "--sort=-committerdate", "--format=%(refname:short)", "refs/remotes"]).unwrap_or_default().lines()
        .map(str::to_string).filter(|r| !r.is_empty() && !r.ends_with("/HEAD") && r.contains('/'))
        .filter(|r| !local.iter().any(|l| r.split_once('/').is_some_and(|(_, b)| b == l))).collect();
    local.into_iter().chain(remote).collect()
}

/// How a local branch stands against its upstream, for the branch menu.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Track {
    /// No upstream: the branch exists only on this computer.
    pub local_only: bool,
    /// The upstream was deleted on the remote (merged and cleaned up, usually).
    pub gone: bool,
    pub ahead: usize,
    pub behind: usize,
}

/// Every local branch's standing against its upstream (as of the last fetch), by branch name.
pub fn branch_tracking(root: &Path) -> std::collections::HashMap<String, Track> {
    let raw = git(root, &["for-each-ref", "--format=%(refname:short)%00%(upstream:short)%00%(upstream:track)", "refs/heads"]).unwrap_or_default();
    raw.lines().filter_map(|l| {
        let mut f = l.split('\0');
        let (name, upstream, track) = (f.next()?, f.next().unwrap_or(""), f.next().unwrap_or(""));
        let num = |key: &str| track.split(key).nth(1).and_then(|r| r.trim_start().split(|c: char| !c.is_ascii_digit()).next()).and_then(|n| n.parse().ok()).unwrap_or(0);
        Some((name.to_string(), Track { local_only: upstream.is_empty(), gone: track.contains("gone"), ahead: num("ahead"), behind: num("behind") }))
    }).collect()
}

/// A git worktree: its folder, the branch checked out there (None when detached) and whether it is the main one.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Worktree { pub path: PathBuf, pub branch: Option<String>, pub main: bool }

/// The repository's worktrees, the main one first. Empty when the folder isn't in a repository.
pub fn worktrees(root: &Path) -> Vec<Worktree> {
    let raw = git(root, &["worktree", "list", "--porcelain", "-z"]).unwrap_or_default();
    let mut out: Vec<Worktree> = vec![];
    for field in raw.split('\0') {
        if let Some(p) = field.strip_prefix("worktree ") { out.push(Worktree { path: PathBuf::from(p), branch: None, main: out.is_empty() }); }
        else if let Some(b) = field.strip_prefix("branch ") { if let Some(w) = out.last_mut() { w.branch = Some(b.trim_start_matches("refs/heads/").to_string()); } }
        else if field == "prunable" || field.starts_with("prunable ") { if out.last().is_some_and(|w| !w.path.exists()) { out.pop(); } }
    }
    out
}

/// Words for generated worktree names ("brisk-harbor-3f2a"): a new worktree is named without asking.
const NAME_ADJ: [&str; 24] = ["amber", "brisk", "calm", "clever", "crisp", "daring", "eager", "gentle", "golden", "hidden", "humble", "lively",
    "lucky", "mellow", "nimble", "quiet", "rapid", "silver", "steady", "sunny", "swift", "tidy", "vivid", "wild"];
const NAME_NOUN: [&str; 24] = ["anchor", "beacon", "canyon", "comet", "courier", "crate", "delta", "ember", "falcon", "harbor", "lantern", "meadow",
    "orbit", "parcel", "pebble", "pilot", "river", "rocket", "signal", "summit", "tide", "voyage", "willow", "zephyr"];

/// A fresh worktree (and branch) name: adjective, noun and four hex digits.
pub fn worktree_name() -> String {
    let b = *uuid::Uuid::new_v4().as_bytes();
    format!("{}-{}-{:02x}{:02x}", NAME_ADJ[b[0] as usize % NAME_ADJ.len()], NAME_NOUN[b[1] as usize % NAME_NOUN.len()], b[2], b[3])
}

/// Where Parcel keeps a project's worktrees: `~/.parcel/worktrees/<project>`, out of the project's own folder
/// and its parent.
pub fn worktree_home(project: &str) -> PathBuf {
    let name: String = project.chars().map(|c| if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '-' }).collect();
    let name = name.trim_matches('.').to_string();
    dirs::home_dir().unwrap_or_default().join(".parcel").join("worktrees").join(if name.is_empty() { "project".into() } else { name })
}

/// New worktree: a generated name used for its folder (in `home`) and its new
/// branch, started from the default branch as it is on the remote (fetched first; the local one, else HEAD, when
/// there is no remote copy), not tracking it. Ignored files listed in `.worktreeinclude` are copied over.
/// Returns the new folder; the caller runs the setup scripts (see `worktree_scripts`).
pub fn create_worktree(root: &Path, home: &Path) -> Result<PathBuf> {
    let main = worktrees(root).into_iter().next().map(|w| w.path).unwrap_or_else(|| root.to_path_buf());
    let exists = |r: &str| command(&main, &["rev-parse", "--verify", "--quiet", r]).is_ok();
    let default = default_branch(&main);
    // A new worktree shouldn't wait on a bad connection: after ten seconds it starts from the remote copy it has.
    let _ = fetch_within(&main, 10);
    let base = if exists(&format!("refs/remotes/origin/{default}")) { format!("origin/{default}") } else if exists(&format!("refs/heads/{default}")) { default } else { "HEAD".into() };
    std::fs::create_dir_all(home).with_context(|| format!("Couldn't create {}", home.display()))?;
    let (name, path) = loop {
        let name = worktree_name();
        let path = home.join(&name);
        if !path.exists() && !exists(&format!("refs/heads/{name}")) { break (name, path); }
    };
    git_long(&main, &["worktree", "add", "--no-track", "-b", &name, &path.to_string_lossy(), &base])?;
    copy_included(&main, &path);
    Ok(path)
}

/// A worktree on a branch that already exists ("New worktree from"): the local branch, or a
/// new one tracking `origin/<branch>` (fetched first). Its folder in `home` is named after the branch. The branch
/// can't be checked out in another worktree at the same time; Git says so.
pub fn create_worktree_from(root: &Path, home: &Path, branch: &str) -> Result<PathBuf> {
    let branch = branch.trim().trim_start_matches("origin/");
    if branch.is_empty() || branch.starts_with('-') || command(root, &["check-ref-format", "--branch", branch]).is_err() { bail!("{branch} isn't a valid branch name"); }
    let main = worktrees(root).into_iter().next().map(|w| w.path).unwrap_or_else(|| root.to_path_buf());
    let exists = |r: &str| command(&main, &["rev-parse", "--verify", "--quiet", r]).is_ok();
    let local = exists(&format!("refs/heads/{branch}"));
    if !local { let _ = run(&main, &["fetch", "--quiet", "origin", branch].map(OsString::from), Duration::from_secs(60), false); }
    let remote = exists(&format!("refs/remotes/origin/{branch}"));
    if !local && !remote { bail!("No branch named {branch} here or on origin"); }
    std::fs::create_dir_all(home).with_context(|| format!("Couldn't create {}", home.display()))?;
    let slug: String = branch.chars().map(|c| if c.is_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).collect();
    let mut path = home.join(&slug);
    let mut n = 2;
    while path.exists() { path = home.join(format!("{slug}-{n}")); n += 1; }
    let path_s = path.to_string_lossy().to_string();
    if local { git_long(&main, &["worktree", "add", &path_s, branch])?; }
    else { git_long(&main, &["worktree", "add", "--track", "-b", branch, &path_s, &format!("origin/{branch}")])?; }
    copy_included(&main, &path);
    Ok(path)
}

/// Copies the ignored files `.worktreeinclude` names (gitignore patterns such as `.env` or `config/*.local`) from
/// the main folder into a new worktree: they are not in Git, so the checkout lacks them.
fn copy_included(main: &Path, to: &Path) {
    let list = main.join(".worktreeinclude");
    if !list.is_file() { return; }
    let from_arg = format!("--exclude-from={}", list.to_string_lossy());
    let Ok(raw) = git(main, &["ls-files", "-z", "--others", "--ignored", "--directory", &from_arg]) else { return };
    // Only what Git itself ignores: anything else would already be tracked or is someone's scratch file.
    // (`check-ignore` can't be used: it refuses the literal pathspecs every call here runs with.)
    let ignored: Vec<String> = git(main, &["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])
        .map(|s| s.split_terminator('\0').map(String::from).collect()).unwrap_or_default();
    let is_ignored = |rel: &str| ignored.iter().any(|i| i == rel || (i.ends_with('/') && rel.starts_with(i.as_str())) || (rel.ends_with('/') && i.starts_with(rel)));
    for rel in raw.split_terminator('\0').take(500) {
        if !is_ignored(rel) { continue; }
        let (src, dst) = (main.join(rel), to.join(rel));
        if dst.exists() { continue; }
        let _ = copy_tree(&src, &dst);
    }
}

fn copy_tree(src: &Path, dst: &Path) -> std::io::Result<()> {
    if src.is_dir() {
        std::fs::create_dir_all(dst)?;
        for entry in std::fs::read_dir(src)? { let entry = entry?; copy_tree(&entry.path(), &dst.join(entry.file_name()))?; }
        Ok(())
    } else {
        if let Some(parent) = dst.parent() { std::fs::create_dir_all(parent)?; }
        std::fs::copy(src, dst).map(|_| ())
    }
}

/// A repository's worktree scripts, from `.parcel/config.json`. Each entry is a shell command; they run in order
/// and stop at the first failure.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WorktreeScripts {
    /// Run in a new worktree.
    pub setup: Vec<String>,
    /// Run in a worktree before it is deleted; a failure stops the deletion.
    pub pre_cleanup: Vec<String>,
    /// Run in a worktree as it is deleted; failures are reported.
    pub teardown: Vec<String>,
    /// Run in the main folder after a worktree is deleted; failures are reported.
    pub post_cleanup: Vec<String>,
}

pub fn worktree_scripts(dir: &Path) -> WorktreeScripts {
    let raw = std::fs::read_to_string(dir.join(".parcel/config.json")).ok();
    let Some(v) = raw.and_then(|r| serde_json::from_str::<serde_json::Value>(&r).ok()) else { return WorktreeScripts::default() };
    // Scripts may sit at the top level or under "scripts"; each is a command, a list of them, or entries with one.
    let pick = |key: &str| -> Vec<String> {
        let v = if v[key].is_null() { &v["scripts"][key] } else { &v[key] };
        let one = |e: &serde_json::Value| e.as_str().map(String::from).or_else(|| ["command", "script", "run"].iter().find_map(|k| e[k].as_str().map(String::from)));
        let list: Vec<String> = match v { serde_json::Value::Array(a) => a.iter().filter_map(one).collect(), other => one(other).into_iter().collect() };
        list.into_iter().filter(|c| !c.trim().is_empty()).collect()
    };
    WorktreeScripts { setup: pick("setup"), pre_cleanup: pick("pre_cleanup"), teardown: pick("teardown"), post_cleanup: pick("post_cleanup") }
}

/// What a worktree's scripts are told: the main folder, the worktree's folder and its name.
pub fn worktree_env(main: &Path, worktree: &Path) -> Vec<(String, String)> {
    let name = worktree.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let (m, w) = (main.to_string_lossy().to_string(), worktree.to_string_lossy().to_string());
    vec![("PARCEL_ROOT_PATH".into(), m), ("PARCEL_WORKTREE_PATH".into(), w), ("PARCEL_WORKTREE_NAME".into(), name)]
}

/// Runs scripts one after another in `dir` with the shell, stopping at the first that fails (its last output line
/// is the error).
fn run_scripts(scripts: &[String], dir: &Path, env: &[(String, String)]) -> Result<()> {
    for script in scripts {
        let mut cmd = if cfg!(windows) { let mut c = Command::new("cmd"); c.args(["/C", script]); c } else { let mut c = Command::new("sh"); c.args(["-c", script]); c };
        cmd.current_dir(dir).stdin(Stdio::null()).envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())));
        #[cfg(windows)] { use std::os::windows::process::CommandExt as _; cmd.creation_flags(0x0800_0000); }
        let out = cmd.output().with_context(|| format!("Couldn't run {script}"))?;
        if !out.status.success() {
            let text = String::from_utf8_lossy(if out.stderr.is_empty() { &out.stdout } else { &out.stderr }).to_string();
            bail!("{script}: {}", text.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("failed").trim());
        }
    }
    Ok(())
}

/// Brings the default branch up to its remote copy after a fetch when that is a plain fast-forward
/// ("Auto fast-forward default branch"): in the folder where it is checked out only when
/// that folder has no changes; elsewhere its ref simply moves. Never merges or rewrites anything.
pub fn fast_forward_default(root: &Path) {
    let list = worktrees(root);
    let Some(main) = list.first().map(|w| w.path.clone()) else { return };
    let default = default_branch(&main);
    let remote = format!("refs/remotes/origin/{default}");
    if command(&main, &["rev-parse", "--verify", "--quiet", &remote]).is_err() || command(&main, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{default}")]).is_err() { return; }
    match list.iter().find(|w| w.branch.as_deref() == Some(default.as_str())) {
        Some(w) => {
            let clean = git(&w.path, &["status", "--porcelain", "--untracked-files=no"]).is_ok_and(|s| s.trim().is_empty());
            if clean { let _ = git(&w.path, &["merge", "--ff-only", "--quiet", &format!("origin/{default}")]); }
        }
        // Not checked out anywhere: `fetch .` moves the ref only if it is a fast-forward.
        None => { let _ = git(&main, &["fetch", "--quiet", ".", &format!("{remote}:refs/heads/{default}")]); }
    }
}

/// Renames the branch checked out in `root` from its temporary name to `name` (a new worktree's branch is named
/// from its first task), adding "-2", "-3"… when that name is taken. The new name.
pub fn rename_worktree_branch(root: &Path, name: &str) -> Result<String> {
    let current = branch(root).context("No branch is checked out here")?;
    let exists = |b: &str| command(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_ok();
    let mut candidate = name.to_string();
    let mut n = 2;
    while candidate != current && exists(&candidate) { candidate = format!("{name}-{n}"); n += 1; }
    if candidate == current { return Ok(current); }
    if command(root, &["check-ref-format", "--branch", &candidate]).is_err() { bail!("{candidate} isn't a valid branch name"); }
    git(root, &["branch", "-m", &current, &candidate])?;
    Ok(candidate)
}

/// What deleting a worktree would lose: changed files, and commits that no other branch or remote has.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct WorktreeRisk { pub uncommitted: usize, pub unpushed: usize }

pub fn worktree_risk(path: &Path) -> WorktreeRisk {
    let uncommitted = git(path, &["status", "--porcelain", "-z", "--untracked-files=normal"]).map(|s| s.split_terminator('\0').filter(|r| r.len() > 3 && r.as_bytes()[2] == b' ').count()).unwrap_or(0);
    let mut args = vec!["rev-list".to_string(), "--count".into(), "HEAD".into(), "--not".into()];
    // With `--branches` the pattern is matched without the `refs/heads/` prefix; with it, the branch itself was never
    // left out, HEAD was always "on a branch", and the count was always 0.
    if let Some(b) = branch(path) { args.push(format!("--exclude={b}")); }
    args.extend(["--branches".into(), "--remotes".into()]);
    let unpushed = git(path, &args.iter().map(String::as_str).collect::<Vec<_>>()).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0);
    WorktreeRisk { uncommitted, unpushed }
}

/// Deletes a worktree: its pre-cleanup scripts (a failure stops here), teardown, the
/// folder (with whatever is in it: the caller has asked), its branch when `delete_branch`, then post-cleanup in the
/// main folder. Never the main worktree. Returns a note when a script after the point of no return failed.
pub fn delete_worktree(root: &Path, path: &Path, delete_branch: bool) -> Result<Option<String>> {
    let list = worktrees(root);
    let same = |a: &Path, b: &Path| a == b || std::fs::canonicalize(a).ok().zip(std::fs::canonicalize(b).ok()).is_some_and(|(a, b)| a == b);
    let main = list.first().map(|w| w.path.clone()).unwrap_or_else(|| root.to_path_buf());
    let wt = list.iter().find(|w| same(&w.path, path)).context("That folder isn't a worktree of this project")?;
    if wt.main { bail!("The main folder can't be deleted"); }
    let scripts = worktree_scripts(path);
    let env = worktree_env(&main, path);
    run_scripts(&scripts.pre_cleanup, path, &env).context("Pre-cleanup failed, so the worktree was kept")?;
    let mut notes = vec![];
    if let Err(e) = run_scripts(&scripts.teardown, path, &env) { notes.push(format!("Teardown failed: {e}")); }
    git_long(&main, &["worktree", "remove", "--force", &wt.path.to_string_lossy()])?;
    if delete_branch {
        if let Some(b) = &wt.branch { if let Err(e) = git(&main, &["branch", "-D", b]) { notes.push(format!("The branch stayed: {e}")); } }
    }
    if let Err(e) = run_scripts(&scripts.post_cleanup, &main, &env) { notes.push(format!("Post-cleanup failed: {e}")); }
    Ok((!notes.is_empty()).then(|| notes.join(" · ")))
}

/// The branch work is merged into: the remote's default branch, else main or master.
pub fn default_branch(root: &Path) -> String {
    if let Ok(r) = git(root, &["symbolic-ref", "--quiet", "--short", "refs/remotes/origin/HEAD"]) {
        if let Some((_, b)) = r.trim().split_once('/') { return b.to_string(); }
    }
    let has = |b: &str| command(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{b}")]).is_ok();
    if has("main") { "main".into() } else if has("master") { "master".into() } else { "main".into() }
}

/// Checks out `name`; a remote branch ("origin/feature") gets a local tracking branch.
pub fn switch_branch(root: &Path, name: &str) -> Result<String> {
    if name.starts_with('-') { anyhow::bail!("Invalid branch name"); }
    let local = command(root, &["rev-parse", "--verify", "--quiet", &format!("refs/heads/{name}")]).is_ok();
    if local { git_long(root, &["switch", name])?; return Ok(format!("Switched to {name}")); }
    git_long(root, &["switch", "--track", name])?;
    Ok(format!("Switched to {}", name.split_once('/').map(|(_, b)| b).unwrap_or(name)))
}

/// The HEAD file of the repository at `root`: `.git/HEAD`, or, in a linked worktree (where `.git` is a file
/// naming its git dir), that dir's HEAD.
pub fn head_file(root: &Path) -> Option<PathBuf> {
    let dot = root.join(".git");
    if dot.is_dir() { return Some(dot.join("HEAD")); }
    let text = std::fs::read_to_string(&dot).ok()?;
    let dir = text.lines().find_map(|l| l.strip_prefix("gitdir:"))?.trim();
    let dir = Path::new(dir);
    Some(if dir.is_absolute() { dir.join("HEAD") } else { root.join(dir).join("HEAD") })
}

/// The repository's shared git dir for the folder at `root` (the main `.git`, also for a linked worktree).
fn common_dir(root: &Path) -> Option<PathBuf> {
    let gitdir = head_file(root)?.parent()?.to_path_buf();
    match std::fs::read_to_string(gitdir.join("commondir")) {
        Ok(c) => { let c = Path::new(c.trim()); Some(if c.is_absolute() { c.to_path_buf() } else { gitdir.join(c) }) }
        Err(_) => Some(gitdir),
    }
}

fn mtime(path: &Path) -> Option<std::time::SystemTime> { std::fs::metadata(path).and_then(|m| m.modified()).ok() }

/// Modification times that change whenever a worktree is added or removed or any worktree of the repository
/// checks out another branch: the worktrees folder and every worktree's HEAD. Only `stat`s, no process.
pub fn worktrees_stamp(root: &Path) -> Vec<Option<std::time::SystemTime>> {
    let Some(common) = common_dir(root) else { return vec![] };
    let wts = common.join("worktrees");
    let mut out = vec![mtime(&wts), mtime(&common.join("HEAD"))];
    if let Ok(dir) = std::fs::read_dir(&wts) {
        let mut heads: Vec<PathBuf> = dir.flatten().map(|e| e.path().join("HEAD")).collect();
        heads.sort();
        out.extend(heads.iter().map(|h| mtime(h)));
    }
    out
}

/// Modification times that change when the folder's repository state moves, whoever moved it (a terminal, an
/// editor, an agent): HEAD (switch), its reflog (commit, reset, merge, pull), the index (stage), a fetch,
/// and the remote-tracking refs (push). Only `stat`s, no process.
pub fn activity_stamp(root: &Path) -> Vec<Option<std::time::SystemTime>> {
    let Some(head) = head_file(root) else { return vec![] };
    let gitdir = head.parent().map(Path::to_path_buf).unwrap_or_default();
    let common = common_dir(root).unwrap_or_else(|| gitdir.clone());
    let mut out = vec![mtime(&head), mtime(&gitdir.join("logs").join("HEAD")), mtime(&gitdir.join("index")),
        mtime(&common.join("FETCH_HEAD")), mtime(&common.join("packed-refs")), mtime(&common.join("refs").join("heads"))];
    if let Ok(dir) = std::fs::read_dir(common.join("refs").join("remotes")) {
        let mut remotes: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
        remotes.sort();
        out.extend(remotes.iter().map(|r| mtime(r)));
    }
    out
}

pub fn branch(root: &Path) -> Option<String> { git(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) }

/// Porcelain v2 preserves whitespace, newlines, rename targets, and both sides of the index.
pub fn status_and_changes(root: &Path) -> Result<(RepoStatus, Vec<Change>)> {
    let raw = git(root, &["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"])?;
    let prefix = prefix(root)?;
    let mut state = RepoStatus::default(); let mut changes = vec![];
    let mut parts = raw.split_terminator('\0');
    while let Some(record) = parts.next() {
        if let Some(head) = record.strip_prefix("# branch.head ") { if head != "(detached)" { state.branch = Some(head.into()); } continue; }
        if let Some(upstream) = record.strip_prefix("# branch.upstream ") { state.upstream = Some(upstream.into()); continue; }
        if let Some(counts) = record.strip_prefix("# branch.ab ") {
            let mut counts = counts.split_whitespace(); state.ahead = counts.next().and_then(|n| n.strip_prefix('+')).and_then(|n| n.parse().ok()).unwrap_or(0);
            state.behind = counts.next().and_then(|n| n.strip_prefix('-')).and_then(|n| n.parse().ok()).unwrap_or(0); continue;
        }
        let (path, x, y, conflicted) = match record.as_bytes().first() {
            Some(b'1') | Some(b'2') => {
                let renamed = record.starts_with('2');
                let fields: Vec<_> = record.splitn(if renamed { 10 } else { 9 }, ' ').collect();
                if fields.len() != if renamed { 10 } else { 9 } { bail!("Git returned an incomplete status record"); }
                let xy = fields[1].as_bytes(); if xy.len() != 2 { bail!("Invalid Git status"); }
                let path = fields.last().unwrap().to_string();
                if renamed && parts.next().is_none() { bail!("Git returned an incomplete rename record"); }
                (path, xy[0] as char, xy[1] as char, false)
            }
            Some(b'?') => { state.untracked += 1; (record.get(2..).context("Invalid untracked path")?.to_string(), '?', '?', false) }
            Some(b'u') => {
                let fields: Vec<_> = record.splitn(11, ' ').collect();
                if fields.len() != 11 { bail!("Git returned an incomplete conflict record"); }
                (fields[10].to_string(), 'U', 'U', true)
            }
            _ => continue,
        };
        let staged = x != '.' && x != '?'; let unstaged = y != '.' && y != '?';
        if staged { state.staged += 1; } if unstaged { state.unstaged += 1; } if conflicted { state.conflicts += 1; }
        let status = if conflicted { '!' } else if x == '?' { 'U' } else if x == 'D' || y == 'D' { 'D' } else if x == 'A' { 'A' } else if x == 'R' { 'R' } else { 'M' };
        if let Some(path) = path.strip_prefix(&prefix) { changes.push(Change { path: path.to_string(), status, staged, unstaged, conflicted }); }
    }
    state.has_remote = state.upstream.is_some() || default_remote(root).is_some();
    if let Some(b) = &state.branch { state.pr_url = pr_url(root, b); }
    Ok((state, changes))
}
pub fn status(root: &Path) -> Result<RepoStatus> { status_and_changes(root).map(|(s, _)| s) }
pub fn changes(root: &Path) -> Result<Vec<Change>> { status_and_changes(root).map(|(_, c)| c) }

pub fn log(root: &Path, limit: usize) -> Result<Vec<Commit>> { log_range(root, &["HEAD"], limit) }
/// Every local and remote branch and tag (History's "All branches"), newest first, children before parents.
pub fn log_all(root: &Path, limit: usize) -> Result<Vec<Commit>> { log_range(root, &["HEAD", "--branches", "--remotes", "--tags"], limit) }
/// Commits on the upstream branch that this one doesn't have yet (as of the last fetch), newest first.
pub fn incoming(root: &Path, limit: usize) -> Vec<Commit> { log_range(root, &["HEAD..@{u}"], limit).unwrap_or_default() }
/// Fetches the upstream quietly, for the History list: never asks for a password (a remote that needs one is
/// skipped) and gives up after 30 seconds.
pub fn fetch_quietly(root: &Path) -> bool { fetch_within(root, 30) }

/// `fetch_quietly` with its own patience (seconds).
fn fetch_within(root: &Path, seconds: u64) -> bool {
    let args: Vec<OsString> = ["fetch", "--quiet", "--no-recurse-submodules"].into_iter().map(Into::into).collect();
    run(root, &args, Duration::from_secs(seconds), false).is_ok()
}
static UTC_OFFSET: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(i64::MIN);
static UTC_OFFSET_AT: std::sync::atomic::AtomicI64 = std::sync::atomic::AtomicI64::new(0);

/// The local time zone's offset from UTC in seconds, as last read by `refresh_utc_offset` (UTC until then).
/// Never blocks: safe in render code.
pub fn utc_offset() -> i64 { let v = UTC_OFFSET.load(std::sync::atomic::Ordering::Relaxed); if v == i64::MIN { 0 } else { v } }

/// Reads the time zone's offset again when it hasn't been read in the last hour (so a daylight-saving change is
/// picked up): `date +%z`, on Windows PowerShell's, else Git's own idea of now. Blocking: call in the background.
pub fn refresh_utc_offset() {
    use std::sync::atomic::Ordering::Relaxed;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    if UTC_OFFSET.load(Relaxed) != i64::MIN && now - UTC_OFFSET_AT.load(Relaxed) < 3600 { return; }
    let parse = |z: &str| -> Option<i64> {
        let z = z.trim();
        let (sign, digits) = match z.as_bytes().first()? { b'+' => (1, &z[1..]), b'-' => (-1, &z[1..]), _ => return None };
        if digits.len() != 4 || !digits.bytes().all(|b| b.is_ascii_digit()) { return None; }
        Some(sign * (digits[..2].parse::<i64>().ok()? * 3600 + digits[2..].parse::<i64>().ok()? * 60))
    };
    let out = |program: &str, args: &[&str]| {
        let mut cmd = std::process::Command::new(program);
        cmd.args(args).stdin(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        #[cfg(windows)] { use std::os::windows::process::CommandExt as _; cmd.creation_flags(0x0800_0000); }
        cmd.output().ok().filter(|o| o.status.success()).map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    let read = if cfg!(windows) {
        out("powershell", &["-NoProfile", "-Command", "[int][TimeZoneInfo]::Local.GetUtcOffset([DateTime]::Now).TotalSeconds"]).and_then(|s| s.parse::<i64>().ok())
    } else { out("date", &["+%z"]).and_then(|s| parse(&s)) };
    let read = read.or_else(|| out("git", &["var", "GIT_COMMITTER_IDENT"]).and_then(|s| s.split_whitespace().last().and_then(parse)));
    if let Some(v) = read { UTC_OFFSET.store(v, Relaxed); UTC_OFFSET_AT.store(now, Relaxed); }
    else if UTC_OFFSET.load(Relaxed) == i64::MIN { UTC_OFFSET.store(0, Relaxed); UTC_OFFSET_AT.store(now, Relaxed); }
}

/// The local calendar day (days since 1970 in this time zone) of a time in seconds since 1970.
pub fn local_day(time: i64) -> i64 { (time + utc_offset()).div_euclid(86_400) }

fn log_range(root: &Path, revs: &[&str], limit: usize) -> Result<Vec<Commit>> {
    if !has_head(root) { return Ok(vec![]); }
    // Worked out here, off the UI thread, before History asks for it.
    refresh_utc_offset();
    let n = format!("-n{}", limit.min(1000));
    // Date order keeps children above their parents, which the graph needs, and otherwise reads newest first.
    let mut args = vec!["log", "--date-order", "--decorate=short", n.as_str(), "-z", "--pretty=tformat:%H%x00%h%x00%s%x00%an%x00%ar%x00%ct%x00%P%x00%D"];
    args.extend_from_slice(revs);
    args.push("--");
    let raw = git(root, &args)?;
    let fields: Vec<_> = raw.split_terminator('\0').collect();
    if fields.len() % 8 != 0 { bail!("Git returned an incomplete history record"); }
    Ok(fields.chunks(8).map(|f| {
        let (refs, head) = parse_decorations(f[7]);
        Commit { hash: f[0].trim_start_matches('\n').into(), short: f[1].into(), subject: f[2].into(), author: f[3].into(), when: f[4].into(), time: f[5].trim().parse().unwrap_or(0),
            parents: f[6].split_whitespace().map(str::to_string).collect(), refs, head }
    }).collect())
}

/// Files changed, lines added and removed per commit (`--shortstat`), for the Commit Graph's Changes column.
pub fn commit_stats(root: &Path, all: bool, limit: usize) -> std::collections::HashMap<String, (u32, u32, u32)> {
    let n = format!("-n{}", limit.min(5000));
    let mut args = vec!["log", "--date-order", n.as_str(), "--format=%x01%H", "--shortstat", "HEAD"];
    if all { args.extend_from_slice(&["--branches", "--remotes", "--tags"]); }
    args.push("--");
    let raw = git(root, &args).unwrap_or_default();
    raw.split('\x01').filter_map(|block| {
        let mut lines = block.lines();
        let hash = lines.next()?.trim().to_string();
        if hash.is_empty() { return None; }
        let mut t = (0, 0, 0);
        for part in lines.flat_map(|l| l.split(',')) {
            let n: u32 = part.split_whitespace().next().and_then(|n| n.parse().ok()).unwrap_or(0);
            if part.contains("file") { t.0 = n } else if part.contains("insertion") { t.1 = n } else if part.contains("deletion") { t.2 = n }
        }
        Some((hash, t))
    }).collect()
}

/// A commit's author and email, for the Commit Graph's details.
pub fn commit_author(root: &Path, hash: &str) -> Option<(String, String)> {
    valid_commit(hash).ok()?;
    let out = git(root, &["show", "-s", "--format=%an%x00%ae", hash, "--"]).ok()?;
    let (name, mail) = out.trim_end().split_once('\0')?;
    Some((name.to_string(), mail.to_string()))
}

/// "2026-11-07 14:32" in local time, for a time in seconds since 1970.
pub fn local_datetime(time: i64) -> String {
    let t = time + utc_offset();
    let (days, secs) = (t.div_euclid(86_400), t.rem_euclid(86_400));
    // Civil date from days since 1970 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{y:04}-{m:02}-{d:02} {:02}:{:02}", secs / 3600, secs % 3600 / 60)
}

/// `%D`'s "HEAD -> main, origin/main, origin/HEAD, tag: v1.0" as the names worth showing, and whether HEAD is here.
fn parse_decorations(d: &str) -> (Vec<String>, bool) {
    let mut head = false;
    let refs = d.split(", ").map(str::trim).filter(|r| !r.is_empty()).filter_map(|r| {
        if r == "HEAD" { head = true; return None; }
        let r = match r.strip_prefix("HEAD -> ") { Some(b) => { head = true; b } None => r };
        (!r.ends_with("/HEAD")).then(|| r.to_string())
    }).collect();
    (refs, head)
}
pub fn commit_files(root: &Path, hash: &str) -> Result<Vec<Change>> {
    valid_commit(hash)?;
    let raw = git(root, &["show", "--name-status", "--format=", "--no-renames", "--diff-merges=first-parent", "-z", hash, "--"])?;
    let parts: Vec<_> = raw.split_terminator('\0').collect();
    if parts.len() % 2 != 0 { bail!("Git returned an incomplete commit file record"); }
    let prefix = prefix(root)?;
    Ok(parts.chunks(2).filter_map(|c| c[1].strip_prefix(&prefix).map(|path| Change { status: c[0].chars().next().unwrap_or('M'), path: path.into(), staged: false, unstaged: false, conflicted: false })).collect())
}
/// What a commit would contain, for drafting its message: the staged diff when something is staged,
/// else the diff of `paths` against HEAD, plus new files. Cut to about 40 KB.
/// A file's bytes as commit `hash` recorded them, for previewing a commit's change. Fails if the path isn't in it.
pub fn blob_at(root: &Path, hash: &str, path: &str) -> Result<Vec<u8>> {
    valid_commit(hash)?;
    let spec = format!("{hash}:{path}");
    command(root, &["show", spec.as_str()])
}

pub fn diff_for_message(root: &Path, paths: &[std::path::PathBuf]) -> String {
    let staged = git(root, &["diff", "--cached", "--stat"]).unwrap_or_default();
    let mut out = if !staged.trim().is_empty() {
        format!("{staged}\n{}", git(root, &["diff", "--cached"]).unwrap_or_default())
    } else {
        let rel: Vec<String> = paths.iter().map(|p| p.strip_prefix(root).unwrap_or(p).display().to_string()).collect();
        let mut args = vec!["diff", "HEAD", "--"]; args.extend(rel.iter().map(|s| s.as_str()));
        let mut stat = vec!["diff", "HEAD", "--stat", "--"]; stat.extend(rel.iter().map(|s| s.as_str()));
        let untracked = git(root, &["ls-files", "--others", "--exclude-standard"]).unwrap_or_default();
        format!("{}\n{}\nNew files:\n{untracked}", git(root, &stat).unwrap_or_default(), git(root, &args).unwrap_or_default())
    };
    if out.len() > 40_000 { let mut cut = 40_000; while !out.is_char_boundary(cut) { cut -= 1; } out.truncate(cut); out.push_str("\n[diff truncated]"); }
    out
}

/// The last few commit subjects, to match their style.
pub fn recent_subjects(root: &Path) -> String { git(root, &["log", "-8", "--format=%s"]).unwrap_or_default() }

pub fn commit_message(root: &Path, hash: &str) -> Result<String> { valid_commit(hash)?; Ok(git(root, &["show", "-s", "--format=%B", hash, "--"])?.trim_end_matches('\n').to_string()) }
/// How many commits the branch it merges into has that this one doesn't, against the copy `update_branch` brings
/// in (`origin/<base>` when there is one, as of the last fetch): "Bring in N commits from main".
/// Whether `branch` is already in `base` (every commit of it reachable from the base, and the base went on
/// past it): merged here, whatever GitHub knows. False for a branch at the base's tip, which has no work yet.
pub fn merged_into(root: &Path, branch: &str, base: &str) -> bool {
    if branch.is_empty() || base.is_empty() || branch == base || branch.starts_with('-') || base.starts_with('-') || !has_head(root) { return false; }
    let remote = format!("origin/{base}");
    let from = if command(root, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_ok() { remote } else { base.to_string() };
    let tip = |r: &str| git(root, &["rev-parse", "--verify", "--quiet", r]).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
    match (tip(branch), tip(&from)) {
        (Some(b), Some(f)) if b != f => command(root, &["merge-base", "--is-ancestor", branch, &from]).is_ok(),
        _ => false,
    }
}

pub fn behind_base(root: &Path, base: &str) -> usize {
    if base.is_empty() || base.starts_with('-') || !has_head(root) { return 0; }
    let remote = format!("origin/{base}");
    let from = if command(root, &["rev-parse", "--verify", "--quiet", &format!("refs/remotes/{remote}")]).is_ok() { remote } else { base.to_string() };
    git(root, &["rev-list", "--count", &format!("HEAD..{from}")]).ok().and_then(|n| n.trim().parse().ok()).unwrap_or(0)
}

pub fn unpushed(root: &Path) -> Option<std::collections::HashSet<String>> { Some(git(root, &["rev-list", "@{u}..HEAD"]).ok()?.lines().map(String::from).collect()) }

/// Resolve paths lexically and use literal pathspecs; never interpret a file name as a Git option.
fn paths(root: &Path, selected: &[PathBuf]) -> Result<Vec<OsString>> {
    if selected.is_empty() { bail!("Select files first"); }
    let canonical = std::fs::canonicalize(root).context("The project folder is unavailable")?;
    selected.iter().map(|path| {
        let relative = if path.is_absolute() { path.strip_prefix(root).or_else(|_| path.strip_prefix(&canonical)).context("The selected file is outside this repository")? } else { path.as_path() };
        if relative.as_os_str().is_empty() || relative.components().any(|c| !matches!(c, Component::Normal(_))) { bail!("Invalid repository file path"); }
        Ok(relative.as_os_str().to_os_string())
    }).collect()
}
/// Keep argv below macOS/Linux ARG_MAX and Windows' command-line limit.
/// All paths were validated before the first batch is allowed to mutate Git.
fn run_path_batches(root: &Path, prefix: &[&str], selected: &[OsString]) -> Result<()> {
    let mut start = 0;
    while start < selected.len() {
        let mut end = start;
        let mut bytes = 0;
        while end < selected.len() && end - start < 128 {
            let cost = selected[end].as_os_str().as_encoded_bytes().len() + 8;
            if end > start && bytes + cost > 16 * 1024 { break; }
            bytes += cost;
            end += 1;
        }
        let mut args: Vec<OsString> = prefix.iter().map(Into::into).collect();
        args.extend_from_slice(&selected[start..end]);
        run(root, &args, Duration::from_secs(30), false)?;
        start = end;
    }
    Ok(())
}
pub fn stage(root: &Path, selected: &[PathBuf]) -> Result<()> {
    run_path_batches(root, &["add", "--"], &paths(root, selected)?)
}
pub fn unstage(root: &Path, selected: &[PathBuf]) -> Result<()> {
    let selected = paths(root, selected)?;
    let prefix = if has_head(root) { vec!["reset", "--quiet", "HEAD", "--"] } else { vec!["rm", "--cached", "--ignore-unmatch", "--"] };
    run_path_batches(root, &prefix, &selected)
}
pub fn discard(root: &Path, selected: &[PathBuf]) -> Result<()> {
    let rels = paths(root, selected)?;
    let head = has_head(root);
    let mut tracked = vec![];
    for rel in rels {
        let in_head = head && run(root, &[OsString::from("cat-file"), OsString::from("-e"), OsString::from(format!("HEAD:{}", Path::new(&rel).to_string_lossy()))], Duration::from_secs(10), false).is_ok();
        if in_head {
            tracked.push(rel);
        } else {
            let _ = run(root, &[OsString::from("rm"), OsString::from("-f"), OsString::from("--cached"), OsString::from("--ignore-unmatch"), OsString::from("--"), rel.clone()], Duration::from_secs(15), false);
            let full = root.join(&rel);
            if full.is_dir() { let _ = std::fs::remove_dir_all(&full); } else { let _ = std::fs::remove_file(&full); }
        }
    }
    if !tracked.is_empty() {
        let mut reset_args: Vec<OsString> = ["reset", "--quiet", "HEAD", "--"].into_iter().map(Into::into).collect();
        reset_args.extend(tracked.clone());
        let _ = run(root, &reset_args, Duration::from_secs(30), false);
        let mut co_args: Vec<OsString> = ["checkout", "-f", "HEAD", "--"].into_iter().map(Into::into).collect();
        co_args.extend(tracked);
        run(root, &co_args, Duration::from_secs(30), false)?;
    }
    Ok(())
}
pub fn commit_staged(root: &Path, message: &str) -> Result<String> {
    if message.trim().is_empty() { bail!("Enter a commit message"); }
    if message.len() > 64 * 1024 { bail!("The commit message is too long"); }
    let state = status(root)?;
    if state.conflicts > 0 { bail!("Resolve merge conflicts before committing"); }
    if state.staged == 0 { bail!("Stage the files you want to commit first"); }
    let args = ["commit", "-m", message].into_iter().map(Into::into).collect::<Vec<_>>();
    // Hooks (lint, tests) run inside the commit and may take a while.
    text(run(root, &args, LONG, false)?)
}
/// Removes the credit lines AI coding agents add to commit messages ("Co-Authored-By: Claude …",
/// "🤖 Generated with Claude Code", Codex, Gemini, Copilot, Cursor…), and the blank lines they leave.
pub fn strip_agent_credits(message: &str) -> String {
    const AGENTS: &[&str] = &["claude", "anthropic", "openai", "codex", "chatgpt", "gemini", "copilot", "cursor", "opencode", "aider", "devin", "windsurf", "codeium", "amp", "antigravity", "kiro", "qwen", "grok"];
    let names_agent = |l: &str| AGENTS.iter().any(|a| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == *a));
    let kept: Vec<&str> = message.lines().filter(|line| {
        let l = line.trim().to_lowercase();
        let credit = (l.starts_with("co-authored-by:") || l.starts_with("generated-by:") || l.starts_with("assisted-by:")) && names_agent(&l);
        let banner = (l.contains("generated with") || l.contains("generated by") || l.contains("created with")) && names_agent(&l) && l.len() < 140;
        !(credit || banner)
    }).collect();
    let mut out = kept.join("\n");
    while out.contains("\n\n\n") { out = out.replace("\n\n\n", "\n\n"); }
    out.trim_end().to_string()
}

pub fn commit_and_push(root: &Path, to_stage: &[PathBuf], message: &str, push: bool) -> Result<String> {
    if !to_stage.is_empty() { stage(root, to_stage)?; }
    commit_staged(root, message)?;
    if push {
        remote_action(root, RemoteAction::Push).map_err(|e| anyhow::anyhow!("Committed, but the push failed: {e:#}"))?;
        Ok("Committed and pushed".into())
    } else {
        Ok("Commit created".into())
    }
}
/// Pushes the branch (setting its upstream the first time), without committing anything.
pub fn push_only(root: &Path) -> Result<String> {
    let upstream = command(root, &["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"]).is_ok();
    if upstream { git_long(root, &["push", "--quiet"])?; } else {
        let remote = default_remote(root).context("Configure a Git remote before pushing")?;
        git_long(root, &["push", "--quiet", "--set-upstream", &remote, "HEAD"])?;
    }
    Ok("Pushed".into())
}

pub fn default_remote(root: &Path) -> Option<String> {
    let raw = git(root, &["remote"]).ok()?;
    raw.lines().find(|r| *r == "origin").or_else(|| raw.lines().next()).map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}
/// The repository's web page (GitHub, GitLab…) from the default remote's URL, without any user or token
/// the URL carries.
pub fn web_url(root: &Path) -> Option<String> {
    let remote = default_remote(root)?;
    web_url_of(git(root, &["remote", "get-url", &remote]).ok()?.trim())
}

fn web_url_of(url: &str) -> Option<String> {
    let url = url.trim().trim_end_matches('/').trim_end_matches(".git");
    let (host, path) = if let Some(rest) = url.strip_prefix("git@") {
        rest.split_once(':')?
    } else if let Some(rest) = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://")).or_else(|| url.strip_prefix("ssh://")) {
        let (authority, path) = rest.split_once('/')?;
        // Drop "user:token@" and an SSH port.
        let host = authority.rsplit_once('@').map(|(_, h)| h).unwrap_or(authority);
        (if url.starts_with("ssh://") { host.split(':').next().unwrap_or(host) } else { host }, path)
    } else { return None };
    (!host.is_empty() && !path.is_empty()).then(|| format!("https://{host}/{path}"))
}

/// Brings `base`'s new commits into the current branch (fetched first): a merge, left with its conflicts for
/// Resolve when there are some.
pub fn update_branch(root: &Path, base: &str) -> Result<String> {
    let _ = run(root, &["fetch", "--quiet", "origin", base].map(OsString::from), Duration::from_secs(60), false);
    let from = if command(root, &["rev-parse", "--verify", "--quiet", &format!("origin/{base}")]).is_ok() { format!("origin/{base}") } else { base.to_string() };
    match git_long(root, &["merge", "--no-edit", &from]) {
        Ok(out) if out.contains("Already up to date") => Ok(format!("Already up to date with {base}")),
        Ok(_) => Ok(format!("Brought in {base}'s changes")),
        Err(_) if status(root).map(|s| s.conflicts > 0).unwrap_or(false) => Ok(format!("{base} merged with conflicts: resolve them, then commit")),
        Err(e) => Err(e),
    }
}

/// After a branch's pull request is merged: back to `base` (updated) and the branch deleted locally.
pub fn delete_merged_branch(root: &Path, branch: &str, base: &str) -> Result<String> {
    if branch == base || branch.starts_with('-') { anyhow::bail!("Nothing to delete"); }
    git_long(root, &["switch", base])?;
    let _ = git_long(root, &["pull", "--ff-only", "--quiet"]);
    git(root, &["branch", "-D", branch])?;
    Ok(format!("Deleted {branch}; on {base} now"))
}

/// Commits a change that undoes `hash` (a merge against its first parent). If it can't be done cleanly
/// (conflicts), it's called off and nothing changes.
pub fn revert_commit(root: &Path, hash: &str) -> Result<String> {
    valid_commit(hash)?;
    let parents = git(root, &["rev-list", "--parents", "-n", "1", hash])?.split_whitespace().count().saturating_sub(1);
    let result = if parents > 1 { git_long(root, &["revert", "--no-edit", "-m", "1", hash]) } else { git_long(root, &["revert", "--no-edit", hash]) };
    if let Err(e) = result {
        let _ = git(root, &["revert", "--abort"]);
        anyhow::bail!("It doesn't revert cleanly (later changes touch the same lines), so nothing was changed. {e:#}");
    }
    Ok("Reverted in a new commit".into())
}

/// A new branch at `hash`, switched to.
pub fn branch_at(root: &Path, name: &str, hash: &str) -> Result<String> {
    if name.starts_with('-') || name.trim().is_empty() { anyhow::bail!("Invalid branch name"); }
    git_long(root, &["switch", "-c", name.trim(), hash])?;
    Ok(format!("Switched to new branch {}", name.trim()))
}

/// A lightweight tag at `hash`.
pub fn tag_at(root: &Path, name: &str, hash: &str) -> Result<String> {
    if name.starts_with('-') || name.trim().is_empty() { anyhow::bail!("Invalid tag name"); }
    git(root, &["tag", name.trim(), hash])?;
    Ok(format!("Tagged {}", name.trim()))
}

/// Moves the branch back to `rev`, keeping every change since as staged changes (`reset --soft`). With
/// `expect_head`, only when HEAD is still that commit (it may have moved since the list was read).
pub fn reset_soft(root: &Path, rev: &str, expect_head: Option<&str>) -> Result<String> {
    if let Some(h) = expect_head {
        if git(root, &["rev-parse", "HEAD"])?.trim() != h { anyhow::bail!("The branch has moved since; nothing was undone. Look again in History."); }
    }
    git(root, &["reset", "--soft", rev])?;
    Ok("Commits undone; their changes are staged".into())
}

/// Takes back what commit `hash` changed in `path`, in the working tree only: later commits' changes and
/// your own edits stay. When the file has changed since in the same places, nothing is touched.
pub fn undo_in_file(root: &Path, hash: &str, path: &Path) -> Result<String> {
    valid_commit(hash)?;
    let rel = path.strip_prefix(root).unwrap_or(path).to_string_lossy().replace('\\', "/");
    let patch = command(root, &["diff", "--binary", &format!("{hash}^"), hash, "--", &rel])?;
    if patch.is_empty() { anyhow::bail!("This commit didn't change {rel}."); }
    let tmp = std::env::temp_dir().join(format!("parcel-undo-{}.patch", uuid::Uuid::new_v4().simple()));
    std::fs::write(&tmp, &patch)?;
    let applied = git(root, &["apply", "--reverse", &tmp.to_string_lossy()]);
    let _ = std::fs::remove_file(&tmp);
    if applied.is_err() { anyhow::bail!("{rel} has changed since in the same places, so nothing was changed."); }
    Ok(format!("Took back this commit's change to {rel}"))
}

pub fn pr_url(root: &Path, branch: &str) -> Option<String> {
    if branch.is_empty() || matches!(branch, "main" | "master" | "HEAD" | "Detached HEAD") { return None; }
    let remote = default_remote(root)?;
    let url = git(root, &["remote", "get-url", &remote]).ok()?.trim().to_string();
    let repo_url = if let Some(rest) = url.strip_prefix("git@") {
        let (host, path) = rest.split_once(':')?;
        format!("https://{host}/{}", path.trim_end_matches(".git"))
    } else if url.starts_with("https://") || url.starts_with("http://") {
        url.trim_end_matches(".git").to_string()
    } else {
        return None;
    };
    if repo_url.contains("github.com/") {
        Some(format!("{repo_url}/compare/{branch}?expand=1"))
    } else if repo_url.contains("gitlab.com/") {
        Some(format!("{repo_url}/-/merge_requests/new?merge_request[source_branch]={branch}"))
    } else {
        None
    }
}
#[derive(Clone, Copy)]
pub enum RemoteAction { Fetch, Pull, Push, PullAndPush }
pub fn remote_action(root: &Path, action: RemoteAction) -> Result<String> {
    let args: Vec<String> = match action {
        RemoteAction::Fetch => vec!["fetch".into(), "--all".into(), "--no-recurse-submodules".into()],
        RemoteAction::Pull => {
            let state = status(root)?;
            if state.upstream.is_none() { bail!("Configure an upstream branch in the terminal before pulling"); }
            // Untracked files don't stop a fast-forward (git refuses on its own if one would be overwritten).
            if state.staged + state.unstaged + state.conflicts > 0 { bail!("Commit or stash local changes before pulling"); }
            vec!["pull".into(), "--ff-only".into(), "--no-rebase".into(), "--no-recurse-submodules".into()]
        }
        RemoteAction::Push => {
            let state = status(root)?;
            if state.upstream.is_some() {
                vec!["push".into(), "--porcelain".into()]
            } else if let Some(branch) = state.branch {
                let remote = default_remote(root).context("Configure a Git remote before pushing")?;
                vec!["push".into(), "--porcelain".into(), "--set-upstream".into(), remote, branch]
            } else {
                bail!("Checkout a branch before pushing");
            }
        }
        RemoteAction::PullAndPush => {
            remote_action(root, RemoteAction::Pull)?;
            return remote_action(root, RemoteAction::Push);
        }
    };
    text(run(root, &args.iter().map(OsString::from).collect::<Vec<_>>(), LONG, false)?)
}

pub fn file_diff(root: &Path, path: &Path) -> Result<String> {
    let selected = paths(root, &[path.to_path_buf()])?;
    if has_head(root) {
        let mut args: Vec<OsString> = ["diff", "HEAD", "--no-color", "--no-ext-diff", "--no-textconv", "--"].into_iter().map(Into::into).collect(); args.extend(selected.clone());
        let diff = text(run(root, &args, Duration::from_secs(15), false)?)?; if !diff.is_empty() { return Ok(diff); }
    }
    let mut args: Vec<OsString> = ["ls-files", "--others", "--exclude-standard", "-z", "--"].into_iter().map(Into::into).collect(); args.extend(selected.clone());
    let untracked = !run(root, &args, Duration::from_secs(15), false)?.is_empty();
    if !has_head(root) || untracked {
        let path = root.join(&selected[0]);
        let metadata = std::fs::symlink_metadata(&path)?;
        if metadata.is_dir() { bail!("Choose a file to view its diff"); }
        if metadata.len() > 8 * 1024 * 1024 { bail!("This file is too large to show a diff (over 8 MB)"); }
        #[cfg(unix)] let null = "/dev/null";
        #[cfg(windows)] let null = "NUL";
        let args = vec!["diff".into(), "--no-index".into(), "--no-color".into(), "--no-ext-diff".into(), "--".into(), null.into(), path.into_os_string()];
        return text(run(root, &args, Duration::from_secs(15), true)?);
    }
    Ok(String::new())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn head_file_of_a_repo_and_a_linked_worktree() {
        let root = std::env::temp_dir().join(format!("parcel-head-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("main/.git")).unwrap();
        std::fs::create_dir_all(root.join("wt")).unwrap();
        std::fs::write(root.join("wt/.git"), "gitdir: ../main/.git/worktrees/wt\n").unwrap();
        assert_eq!(head_file(&root.join("main")), Some(root.join("main/.git/HEAD")));
        assert_eq!(head_file(&root.join("wt")), Some(root.join("wt/../main/.git/worktrees/wt/HEAD")));
        assert_eq!(head_file(&root.join("none")), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    struct Repo(PathBuf);
    impl Repo {
        fn new() -> Self {
            let root = std::env::temp_dir().join(format!("parcel-git-{}", uuid::Uuid::new_v4()));
            std::fs::create_dir_all(&root).unwrap(); let repo = Self(root);
            repo.cmd(&["init", "-q", "--initial-branch=main"]);
            repo.cmd(&["config", "user.name", "Test"]); repo.cmd(&["config", "user.email", "test@example.invalid"]);
            repo.cmd(&["config", "commit.gpgsign", "false"]); repo.cmd(&["config", "core.hooksPath", ".disabled-test-hooks"]);
            // Git for Windows converts line endings by default, which turns "v1\n" into "v1\r\n" on checkout; the
            // code under test runs with the repository's own settings, so they are pinned here.
            repo.cmd(&["config", "core.autocrlf", "false"]);
            repo
        }
        fn output(&self, args: &[&str]) -> std::process::Output {
            Command::new("git").arg("-C").arg(&self.0).args(args)
                .env("GIT_CONFIG_GLOBAL", "/dev/null").env("GIT_CONFIG_SYSTEM", "/dev/null")
                .stdin(Stdio::null()).output().unwrap()
        }
        fn cmd(&self, args: &[&str]) -> String {
            let out = self.output(args); assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8(out.stdout).unwrap()
        }
        fn write(&self, name: &str, value: &str) -> PathBuf { let path = self.0.join(name); std::fs::write(&path, value).unwrap(); path }
        fn commit(&self, path: PathBuf, message: &str) { stage(&self.0, &[path]).unwrap(); commit_staged(&self.0, message).unwrap(); }
    }
    impl Drop for Repo { fn drop(&mut self) { let _ = std::fs::remove_dir_all(&self.0); } }

    #[test]
    fn a_single_hunk_is_staged_unstaged_and_reverted() {
        let repo = Repo::new();
        let body: String = (1..=30).map(|n| format!("line {n}\n")).collect();
        let f = repo.write("a.txt", &body);
        repo.commit(f.clone(), "first");
        // Two edits far enough apart to be two hunks.
        repo.write("a.txt", &body.replace("line 2\n", "second\n").replace("line 28\n", "twenty-eight\n"));
        let diff = |scope: u8| read_file_diff(&repo.0, scope, None, "a.txt", false).unwrap();
        let headings = |d: &FileDiff| d.lines.iter().filter_map(|l| match l { DiffLine::Hunk(h) => Some(h.clone()), _ => None }).collect::<Vec<_>>();
        let hunks = headings(&diff(2));
        assert_eq!(hunks.len(), 2);

        apply_hunk(&repo.0, 2, None, "a.txt", &hunks[0], HunkAct::Stage).unwrap();
        let staged = diff(1);
        assert_eq!((staged.added, staged.removed), (1, 1));
        assert!(staged.lines.contains(&DiffLine::Add(2, "second".into())));
        assert_eq!(headings(&diff(2)).len(), 1);

        // The same hunk, taken out of the index again, is back among the not-staged ones.
        apply_hunk(&repo.0, 1, None, "a.txt", &headings(&staged)[0], HunkAct::Unstage).unwrap();
        assert_eq!(headings(&diff(1)).len(), 0);
        assert_eq!(headings(&diff(2)).len(), 2);

        // Reverting the second leaves the first edit on disk.
        let second = headings(&diff(2))[1].clone();
        apply_hunk(&repo.0, 2, None, "a.txt", &second, HunkAct::Revert).unwrap();
        let on_disk = std::fs::read_to_string(&f).unwrap();
        assert!(on_disk.contains("second\n") && on_disk.contains("line 28\n") && !on_disk.contains("twenty-eight"));

        // A heading the file no longer has is refused, and so are paths outside the project.
        assert!(apply_hunk(&repo.0, 2, None, "a.txt", &second, HunkAct::Revert).is_err());
        assert!(apply_hunk(&repo.0, 2, None, "../a.txt", &second, HunkAct::Revert).is_err());
    }

    #[test]
    fn hunks_split_at_their_headings_only() {
        let raw = "diff --git a/x b/x\n--- a/x\n+++ b/x\n@@ -1,2 +1,2 @@ f\n a\n-b\n+@@ not a heading\n@@ -9 +9 @@\n-c\n+d\n\\ No newline at end of file\n";
        let (head, hunks) = split_hunks(raw);
        assert_eq!(head, "diff --git a/x b/x\n--- a/x\n+++ b/x\n");
        assert_eq!(hunks.len(), 2);
        assert!(hunks[0].ends_with("+@@ not a heading\n"));
        assert!(hunks[1].starts_with("@@ -9 +9 @@") && hunks[1].ends_with("end of file\n"));
    }

    #[test]
    fn history_menu_actions_work_on_a_real_repository() {
        let repo = Repo::new();
        let f = repo.write("a.txt", "one\n");
        repo.commit(f.clone(), "first");
        let first = repo.cmd(&["rev-parse", "HEAD"]).trim().to_string();
        repo.write("a.txt", "two\n");
        repo.commit(f.clone(), "second");
        let second = repo.cmd(&["rev-parse", "HEAD"]).trim().to_string();

        // Tag and branch at the first commit; the branch is switched to and has no upstream.
        tag_at(&repo.0, "v1", &first).unwrap();
        assert_eq!(repo.cmd(&["rev-parse", "v1^{commit}"]).trim(), first);
        assert!(tag_at(&repo.0, "-x", &first).is_err());
        branch_at(&repo.0, "old", &first).unwrap();
        assert_eq!(repo.cmd(&["branch", "--show-current"]).trim(), "old");
        assert!(branch_tracking(&repo.0)["old"].local_only);
        repo.cmd(&["switch", "-q", "main"]);

        // Revert makes a new commit that undoes the second one.
        revert_commit(&repo.0, &second).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\n");
        assert_eq!(repo.cmd(&["rev-list", "--count", "HEAD"]).trim(), "3");

        // Undo the revert, keeping its change staged; not when HEAD has moved.
        assert!(reset_soft(&repo.0, "HEAD~1", Some(&first)).is_err());
        let third = repo.cmd(&["rev-parse", "HEAD"]).trim().to_string();
        reset_soft(&repo.0, "HEAD~1", Some(&third)).unwrap();
        assert_eq!(repo.cmd(&["rev-parse", "HEAD"]).trim(), second);
        assert_eq!(status(&repo.0).unwrap().staged, 1);
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "one\n");

        // Taking back the second commit's change keeps unrelated edits in the file.
        repo.cmd(&["reset", "-q", "--hard", "HEAD"]);
        let g = repo.write("b.txt", "a\nb\nc\nd\ne\nf\ng\n");
        repo.commit(g.clone(), "b");
        repo.write("b.txt", "a\nB\nc\nd\ne\nf\ng\n");
        repo.commit(g.clone(), "change b");
        let change = repo.cmd(&["rev-parse", "HEAD"]).trim().to_string();
        repo.write("b.txt", "a\nB\nc\nd\ne\nf\nG\n");
        undo_in_file(&repo.0, &change, &g).unwrap();
        assert_eq!(std::fs::read_to_string(&g).unwrap(), "a\nb\nc\nd\ne\nf\nG\n");
        // Changed since in the same place: refused, file untouched.
        repo.write("b.txt", "a\nX\nc\nd\ne\nf\nG\n");
        assert!(undo_in_file(&repo.0, &change, &g).is_err());
        assert_eq!(std::fs::read_to_string(&g).unwrap(), "a\nX\nc\nd\ne\nf\nG\n");
        // A conflicting revert is called off.
        assert!(revert_commit(&repo.0, &change).is_err());
        assert_eq!(std::fs::read_to_string(&g).unwrap(), "a\nX\nc\nd\ne\nf\nG\n");
    }

    #[test]
    fn web_urls_drop_credentials() {
        assert_eq!(web_url_of("https://me:ghp_secret@github.com/o/r.git").as_deref(), Some("https://github.com/o/r"));
        assert_eq!(web_url_of("git@github.com:o/r.git").as_deref(), Some("https://github.com/o/r"));
        assert_eq!(web_url_of("ssh://git@github.com:22/o/r").as_deref(), Some("https://github.com/o/r"));
        assert_eq!(web_url_of("/local/path"), None);
    }

    #[test]
    fn large_selections_are_staged_and_unstaged_in_literal_batches() {
        let repo = Repo::new();
        let files: Vec<_> = (0..400).map(|i| repo.write(&format!("[file]-{i:04}-{}.txt", "x".repeat(120)), "content\n")).collect();
        stage(&repo.0, &files).unwrap();
        assert_eq!(status(&repo.0).unwrap().staged, 400);
        unstage(&repo.0, &files).unwrap();
        let s = status(&repo.0).unwrap();
        assert_eq!(s.staged, 0);
        assert_eq!(s.untracked, 400);
    }

    #[test]
    fn fifty_thousand_files_keep_names_but_only_load_requested_diff_bodies() {
        let repo = Repo::new();
        for dir in 0..50 {
            let folder = repo.0.join(format!("group{dir:03}"));
            std::fs::create_dir(&folder).unwrap();
            for file in 0..1000 { std::fs::write(folder.join(format!("file{file:04}.txt")), "one\ntwo\n").unwrap(); }
        }
        let selected = "group049/file0999.txt".to_string();
        let start = Instant::now();
        let (status, changes) = status_and_changes(&repo.0).unwrap();
        assert_eq!(status.untracked, 50_000);
        assert_eq!(changes.len(), 50_000);
        let ((counts, _), _) = line_stats_and_hidden(&repo.0, &changes);
        assert!(counts.len() <= 512);
        let files = changes_diff_selected(&repo.0, 0, None, &[selected.clone()]);
        assert_eq!(files.len(), 50_000);
        assert_eq!(files.iter().filter(|f| !f.deferred).count(), 1);
        let file = files.iter().find(|f| f.path == selected).unwrap();
        assert_eq!(file.added, 2);
        assert!(!file.deferred);
        assert_eq!(file.lines.len(), 3);
        let other = read_file_diff(&repo.0, 0, None, "group000/file0000.txt", true).unwrap();
        assert_eq!(other.added, 2);
        eprintln!("50,000-file status, bounded details and selected diff: {:?}", start.elapsed());
    }

    #[test]
    fn literal_paths_and_whitespace_are_preserved_across_status_diff_and_history() {
        let repo = Repo::new();
        // (Windows drops a trailing space from a file name, and has no newline in one.)
        let name = if cfg!(unix) { " leading\ntrailing " } else { " leading trailing" }; let path = repo.write(name, "first\n");
        assert_eq!(changes(&repo.0).unwrap()[0].path, name);
        stage(&repo.0, &[path.clone()]).unwrap();
        let state = status(&repo.0).unwrap(); assert_eq!(state.staged, 1); assert_eq!(state.untracked, 0);
        assert!(file_diff(&repo.0, &path).unwrap().contains("+first"));
        unstage(&repo.0, &[path.clone()]).unwrap(); assert_eq!(std::fs::read_to_string(&path).unwrap(), "first\n");
        assert_eq!(status(&repo.0).unwrap().staged, 0);
        repo.commit(path.clone(), "Initial commit");
        let history = log(&repo.0, 100).unwrap(); assert_eq!(history.len(), 1); assert_eq!(history[0].subject, "Initial commit");
        let committed = commit_files(&repo.0, &history[0].hash).unwrap(); assert_eq!(committed.len(), 1); assert_eq!(committed[0].path, name);
        assert!(status(&repo.0).unwrap().clean());
        repo.write(name, "second\n"); assert!(file_diff(&repo.0, &path).unwrap().contains("+second"));
    }

    #[test]
    fn parses_diffs_with_line_numbers_renames_and_deletions() {
        let raw = "diff --git a/src/a.rs b/src/a.rs\nindex 1..2 100644\n--- a/src/a.rs\n+++ b/src/a.rs\n@@ -10,3 +10,4 @@ fn x()\n keep\n-old\n+new\n+more\n keep2\ndiff --git a/gone.txt b/gone.txt\ndeleted file mode 100644\n--- a/gone.txt\n+++ /dev/null\n@@ -1 +0,0 @@\n-bye\n";
        let files = parse_diff(raw);
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].path, "src/a.rs");
        assert_eq!((files[0].added, files[0].removed), (2, 1));
        assert_eq!(files[0].lines[1], DiffLine::Context(10, 10, "keep".into()));
        assert_eq!(files[0].lines[2], DiffLine::Del(11, "old".into()));
        assert_eq!(files[0].lines[3], DiffLine::Add(11, "new".into()));
        assert_eq!(files[0].lines[5], DiffLine::Context(12, 13, "keep2".into()));
        assert_eq!((files[1].path.as_str(), files[1].status), ("gone.txt", 'D'));
    }

    #[test]
    fn worktrees_are_added_listed_and_removed() {
        let repo = Repo::new();
        let f = repo.write("a.txt", "x\n"); repo.commit(f, "base");
        let g = repo.write(".gitignore", ".env\n"); repo.commit(g, "ignore");
        let i = repo.write(".worktreeinclude", ".env\n"); repo.commit(i, "include");
        repo.write(".env", "SECRET=1\n");
        let home = repo.0.with_extension("worktrees");
        let path = create_worktree(&repo.0, &home).unwrap();
        assert!(path.starts_with(&home));
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        assert_eq!(name.split('-').count(), 3);
        let list = worktrees(&repo.0);
        assert_eq!(list.len(), 2);
        assert!(list[0].main && !list[1].main);
        assert_eq!(list[1].branch.as_deref(), Some(name.as_str()));
        // The ignored file named in .worktreeinclude came along.
        assert_eq!(std::fs::read_to_string(path.join(".env")).unwrap(), "SECRET=1\n");
        let renamed = rename_worktree_branch(&path, "feat/upload-stall").unwrap();
        assert_eq!(renamed, "feat/upload-stall");
        assert_eq!(branch(&path).as_deref(), Some("feat/upload-stall"));
        std::fs::write(path.join("b.txt"), "y\n").unwrap();
        assert_eq!(worktree_risk(&path).uncommitted, 1);
        assert_eq!(worktree_risk(&path).unpushed, 0);
        // A commit only this branch has is what deleting it would lose.
        git(&path, &["add", "b.txt"]).unwrap();
        git(&path, &["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false", "-c", "core.hooksPath=.disabled-test-hooks", "commit", "-q", "-m", "only here"]).unwrap();
        assert_eq!(worktree_risk(&path), WorktreeRisk { uncommitted: 0, unpushed: 1 });
        std::fs::write(path.join("c.txt"), "z\n").unwrap();
        assert!(delete_worktree(&repo.0, &repo.0, true).is_err());
        assert_eq!(delete_worktree(&repo.0, &path, true).unwrap(), None);
        assert_eq!(worktrees(&repo.0).len(), 1);
        assert!(command(&repo.0, &["rev-parse", "--verify", "--quiet", "refs/heads/feat/upload-stall"]).is_err());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn stamps_change_on_outside_switch_commit_and_worktree_branch_switch() {
        let repo = Repo::new();
        let f = repo.write("a.txt", "x\n"); repo.commit(f, "base");
        let home = repo.0.with_extension("stamps");
        let path = create_worktree(&repo.0, &home).unwrap();
        let tick = || std::thread::sleep(Duration::from_millis(20));
        let (wt, act) = (worktrees_stamp(&repo.0), activity_stamp(&path));
        assert!(wt.len() >= 3 && act.iter().any(Option::is_some));
        // The same stamps are read from the linked worktree as from the main folder.
        assert_eq!(worktrees_stamp(&path), wt);
        tick(); git(&path, &["switch", "-c", "other"]).unwrap();
        assert_ne!(worktrees_stamp(&repo.0), wt, "a branch switched in a linked worktree");
        let act2 = activity_stamp(&path);
        assert_ne!(act2, act);
        tick(); let g = path.join("b.txt"); std::fs::write(&g, "y\n").unwrap(); stage(&path, &[g]).unwrap(); commit_staged(&path, "b").unwrap();
        assert_ne!(activity_stamp(&path), act2, "a commit made outside");
        let _ = delete_worktree(&repo.0, &path, true);
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn committed_changes_since_the_base_branch() {
        let repo = Repo::new();
        let a = repo.write("a.txt", "one\n"); repo.commit(a, "base");
        git(&repo.0, &["branch", "-M", "main"]).unwrap();
        git(&repo.0, &["switch", "-c", "feature"]).unwrap();
        let b = repo.write("b.txt", "x\ny\n"); repo.commit(b, "add b");
        let c2 = repo.write("c.txt", "z\n"); repo.commit(c2, "add c");
        let groups = committed_commits(&repo.0, "main");
        assert_eq!(groups.iter().map(|g| g.subject.as_str()).collect::<Vec<_>>(), ["add c", "add b"]);
        assert_eq!((groups[1].files[0].0.path.as_str(), groups[1].files[0].0.status, groups[1].files[0].1), ("b.txt", 'A', (2, 0)));
        assert_eq!((groups[1].added, groups[1].removed), (2, 0));
        // On main with no upstream there is nothing to compare with.
        git(&repo.0, &["switch", "main"]).unwrap();
        assert!(committed_commits(&repo.0, "main").is_empty());
    }

    #[test]
    fn files_changed_since_a_commit() {
        let repo = Repo::new();
        let a = repo.write("a.txt", "1\n"); repo.commit(a, "one");
        let first = head(&repo.0).unwrap();
        let b = repo.write("b.txt", "2\n"); repo.commit(b, "two");
        let a2 = repo.write("a.txt", "1b\n"); repo.commit(a2, "three");
        let mut changed = changed_since(&repo.0, &first);
        changed.sort();
        assert_eq!(changed, vec![("a.txt".to_string(), 'M'), ("b.txt".to_string(), 'A')]);
    }

    #[test]
    fn a_history_commit_shows_its_own_diff_even_when_the_tree_is_clean() {
        let repo = Repo::new();
        let a = repo.write("a.txt", "1\n"); repo.commit(a, "one");
        let first = head(&repo.0).unwrap();
        let a2 = repo.write("a.txt", "1\n2\n"); repo.commit(a2, "two");
        let files = commit_diff_selected(&repo.0, &first, &[]);
        assert_eq!(files.len(), 1); assert_eq!(files[0].path, "a.txt"); assert_eq!(files[0].status, 'A'); assert_eq!(files[0].added, 1); assert!(!files[0].deferred);
        let second = head(&repo.0).unwrap();
        let one = read_commit_file_diff(&repo.0, &second, "a.txt").unwrap();
        assert_eq!((one.status, one.added, one.removed), ('M', 1, 0));
        assert!(commit_diff_selected(&repo.0, "--all", &[]).is_empty());
    }

    #[test]
    fn history_keeps_multiple_records_and_control_separators_in_subjects() {
        let repo = Repo::new();
        let file = repo.write("file.txt", "one"); repo.commit(file.clone(), "subject\x1funit\x1erecord");
        repo.write("file.txt", "two"); repo.commit(file, "second");
        let history = log(&repo.0, 100).unwrap(); assert_eq!(history.len(), 2);
        assert_eq!(history[0].subject, "second"); assert_eq!(history[1].subject, "subject\x1funit\x1erecord");
        assert_eq!(commit_message(&repo.0, &history[1].hash).unwrap(), "subject\x1funit\x1erecord");
    }

    #[cfg(unix)]
    #[test]
    fn pathspec_syntax_in_a_file_name_is_never_expanded() {
        let repo = Repo::new(); let literal = repo.write(":(glob)*", "literal"); repo.write("unrelated", "keep unstaged");
        stage(&repo.0, &[literal]).unwrap();
        let changes = changes(&repo.0).unwrap();
        assert!(changes.iter().find(|c| c.path == ":(glob)*").unwrap().staged);
        assert!(!changes.iter().find(|c| c.path == "unrelated").unwrap().staged);
    }

    #[test]
    fn rename_has_one_destination_record_and_tracks_staged_and_unstaged_edits() {
        let repo = Repo::new(); let old = repo.write("old.txt", "line1\nline2\nline3\nline4\nline5\n"); repo.commit(old.clone(), "base");
        let new = repo.0.join("new name.txt"); std::fs::rename(&old, &new).unwrap(); stage(&repo.0, &[old, new.clone()]).unwrap();
        std::fs::write(&new, "line1\nline2\nline3\nline4\nline5\nextra\n").unwrap();
        let changes = changes(&repo.0).unwrap(); assert_eq!(changes.len(), 1); assert_eq!(changes[0].path, "new name.txt");
        assert!(changes[0].staged && changes[0].unstaged); assert_eq!(changes[0].status, 'R');
    }

    #[test]
    fn nested_project_paths_are_relative_to_the_project_and_counts_cover_the_index() {
        let repo = Repo::new(); let nested = repo.0.join("sub"); std::fs::create_dir(&nested).unwrap();
        let inside = repo.write("sub/inside.txt", "inside"); let outside = repo.write("outside.txt", "outside");
        stage(&repo.0, &[inside, outside]).unwrap();
        let (state, changes) = status_and_changes(&nested).unwrap();
        assert_eq!(state.staged, 2); assert_eq!(changes.len(), 1); assert_eq!(changes[0].path, "inside.txt");
        commit_staged(&nested, "Both staged files").unwrap();
        let commit = log(&nested, 1).unwrap(); let files = commit_files(&nested, &commit[0].hash).unwrap();
        assert_eq!(files.len(), 1); assert_eq!(files[0].path, "inside.txt");
    }

    #[test]
    fn staging_rejects_escape_paths_before_any_index_mutation() {
        let repo = Repo::new(); let good = repo.write("good.txt", "good");
        assert!(stage(&repo.0, &[good.clone(), PathBuf::from("../outside")]).is_err());
        assert_eq!(status(&repo.0).unwrap().staged, 0);
        for path in [PathBuf::from("."), PathBuf::new(), repo.0.parent().unwrap().join("outside")] { assert!(stage(&repo.0, &[path]).is_err()); }
        assert!(commit_staged(&repo.0, "").is_err()); assert!(commit_staged(&repo.0, "nothing staged").is_err());
        assert!(commit_files(&repo.0, "").is_err()); assert!(commit_message(&repo.0, "--all").is_err());
        assert_eq!(std::fs::read_to_string(good).unwrap(), "good");
    }

    #[test]
    fn conflicts_are_explicit_and_block_commit() {
        let repo = Repo::new(); let file = repo.write("conflict.txt", "base\n"); repo.commit(file.clone(), "base");
        repo.cmd(&["checkout", "-q", "-b", "other"]); repo.write("conflict.txt", "other\n"); repo.commit(file.clone(), "other");
        repo.cmd(&["checkout", "-q", "main"]); repo.write("conflict.txt", "main\n"); repo.commit(file, "main");
        assert!(!repo.output(&["merge", "other"]).status.success());
        let (state, changes) = status_and_changes(&repo.0).unwrap(); assert_eq!(state.conflicts, 1); assert!(changes[0].conflicted);
        assert!(commit_staged(&repo.0, "must not commit conflicts").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn subprocess_timeout_stops_a_blocked_hook() {
        use std::os::unix::fs::PermissionsExt as _;
        let repo = Repo::new();
        let hooks = repo.0.join("hooks"); std::fs::create_dir(&hooks).unwrap();
        let hook = hooks.join("pre-commit");
        std::fs::write(&hook, "#!/bin/sh\nexec sleep 30\n").unwrap();
        std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o700)).unwrap();
        repo.cmd(&["config", "core.hooksPath", hooks.to_str().unwrap()]);
        let started = Instant::now();
        let args = ["commit", "--allow-empty", "-m", "timeout"].into_iter().map(Into::into).collect::<Vec<_>>();
        assert!(run(&repo.0, &args, Duration::from_millis(100), false).is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
        assert!(!has_head(&repo.0));
    }

    #[test]
    fn local_remote_actions_track_ahead_behind_and_refuse_non_fast_forward_pull() {
        let remote = Repo::new(); remote.cmd(&["config", "receive.denyCurrentBranch", "ignore"]);
        let repo = Repo::new(); let file = repo.write("a.txt", "base\n"); repo.commit(file.clone(), "base");
        repo.cmd(&["remote", "add", "origin", remote.0.to_str().unwrap()]); repo.cmd(&["push", "-u", "origin", "main"]);
        assert_eq!(status(&repo.0).unwrap().upstream.as_deref(), Some("origin/main"));
        repo.write("a.txt", "local\n"); repo.commit(file.clone(), "local"); assert_eq!(status(&repo.0).unwrap().ahead, 1);
        remote_action(&repo.0, RemoteAction::Push).unwrap(); assert_eq!(status(&repo.0).unwrap().ahead, 0);
        // Materialize the received branch in the local remote, then add an independent commit.
        remote.cmd(&["reset", "--hard", "HEAD"]); let b = remote.write("b.txt", "remote\n"); remote.commit(b, "remote");
        remote_action(&repo.0, RemoteAction::Fetch).unwrap(); assert_eq!(status(&repo.0).unwrap().behind, 1);
        remote_action(&repo.0, RemoteAction::Pull).unwrap(); assert!(repo.0.join("b.txt").exists());
        repo.write("a.txt", "local divergence\n"); repo.commit(file, "diverged local");
        let c = remote.write("c.txt", "remote divergence\n"); remote.commit(c, "diverged remote");
        remote_action(&repo.0, RemoteAction::Fetch).unwrap(); let head = repo.cmd(&["rev-parse", "HEAD"]);
        assert!(remote_action(&repo.0, RemoteAction::Pull).is_err()); assert_eq!(repo.cmd(&["rev-parse", "HEAD"]), head);
    }

    #[test]
    fn strips_agent_credits() {
        let m = "Fix login\n\nHandle expired tokens.\n\n🤖 Generated with [Claude Code](https://claude.com/claude-code)\n\nCo-Authored-By: Claude Opus 5.5 <noreply@anthropic.com>\nCo-authored-by: Jane <jane@example.com>\n";
        assert_eq!(strip_agent_credits(m), "Fix login\n\nHandle expired tokens.\n\nCo-authored-by: Jane <jane@example.com>");
        assert_eq!(strip_agent_credits("Add cursor support"), "Add cursor support");
    }

    #[test]
    fn discard_and_commit_and_push_publish_new_branch_automatically() {
        let remote = Repo::new(); remote.cmd(&["config", "receive.denyCurrentBranch", "ignore"]);
        let repo = Repo::new(); let tracked = repo.write("tracked.txt", "v1\n"); repo.commit(tracked.clone(), "init");
        repo.cmd(&["remote", "add", "origin", remote.0.to_str().unwrap()]);
        repo.cmd(&["checkout", "-q", "-b", "feat/ship"]);
        // Modify tracked file and create an untracked file, then discard both.
        repo.write("tracked.txt", "dirty\n");
        let untracked = repo.write("temp.txt", "scratch\n");
        discard(&repo.0, &[tracked.clone(), untracked.clone()]).unwrap();
        assert_eq!(std::fs::read_to_string(&tracked).unwrap(), "v1\n");
        assert!(!untracked.exists());
        assert!(status(&repo.0).unwrap().clean());
        // Now edit and commit+push in one step without an upstream set yet.
        repo.write("tracked.txt", "v2\n");
        commit_and_push(&repo.0, &[tracked], "Ship feature", true).unwrap();
        let st = status(&repo.0).unwrap();
        assert!(st.clean());
        assert_eq!(st.upstream.as_deref(), Some("origin/feat/ship"));
        assert_eq!(st.ahead, 0);
    }
    #[test]
    fn parse_diff_keeps_lines_that_look_like_file_headers() {
        // A removed SQL/Lua comment ("-- note") is "--- note" in a diff, an added "++ x" is "+++ x": inside a hunk
        // they are content, never a file header.
        let raw = "diff --git a/m.sql b/m.sql\nindex 1..2 100644\n--- a/m.sql\n+++ b/m.sql\n@@ -1,2 +1,2 @@\n--- removed note\n keep\n+++ b/added\n";
        let files = parse_diff(raw);
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!(f.path, "m.sql");
        assert_eq!((f.added, f.removed), (1, 1));
        assert_eq!(f.lines, vec![
            DiffLine::Hunk("@@ -1,2 +1,2 @@".into()),
            DiffLine::Del(1, "-- removed note".into()),
            DiffLine::Context(2, 1, "keep".into()),
            DiffLine::Add(2, "++ b/added".into()),
        ]);
    }
}
