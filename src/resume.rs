//! Continuing a CLI agent's conversation when its tab is reopened. Each CLI keeps its conversations in its
//! own folder; a conversation id is only passed back when that CLI has it on disk (an id reported for a
//! session that never got a message has no transcript, and `--resume <id>` fails with "No conversation
//! found"). Otherwise the folder's latest conversation is continued, or the agent starts fresh.
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// The executable's name without folder or extension, lowercased: `/opt/bin/claude.exe` → `claude`.
pub fn base(command: &str) -> String {
    Path::new(command).file_stem().and_then(|n| n.to_str()).unwrap_or(command).to_ascii_lowercase()
}

fn home() -> PathBuf { dirs::home_dir().unwrap_or_default() }
fn env_dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var).map(PathBuf::from).filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| home().join(fallback))
}
fn claude_dir() -> PathBuf { env_dir("CLAUDE_CONFIG_DIR", ".claude") }
fn codex_dir() -> PathBuf { env_dir("CODEX_HOME", ".codex") }
fn opencode_dir() -> PathBuf {
    std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".local").join("share")).join("opencode")
}

fn subdirs(dir: &Path) -> impl Iterator<Item = PathBuf> + use<> {
    std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path())
}

/// Whether any file below `dir` (at most `depth` folders down) has a name `matches` accepts.
fn any_file(dir: &Path, depth: usize, matches: &dyn Fn(&str) -> bool) -> bool {
    let Ok(rd) = std::fs::read_dir(dir) else { return false };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { if depth > 0 && any_file(&e.path(), depth - 1, matches) { return true; } }
        else if matches(&e.file_name().to_string_lossy()) { return true; }
    }
    false
}

/// Claude Code's folder name for a project: every character but letters and digits becomes `-`.
fn claude_project(cwd: &Path) -> String {
    // Per UTF-16 unit, as Claude Code (JavaScript) does: an emoji becomes two dashes.
    cwd.to_string_lossy().chars().flat_map(|c| if c.is_ascii_alphanumeric() { vec![c] } else { vec!['-'; c.len_utf16()] }).collect()
}

/// The name Claude Code lists a running session under (other sessions' lists, `/resume`): the one the person gave it,
/// else its folder and two letters. None for other agents, and for a session not running now.
pub fn session_name(agent: &str, id: &str) -> Option<String> {
    if base(agent) != "claude" { return None; }
    name_in(&claude_dir().join("sessions"), id)
}

/// `session_name` among the registry files of `dir` (one small JSON file per running session).
fn name_in(dir: &Path, id: &str) -> Option<String> {
    for entry in std::fs::read_dir(dir).ok()?.flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|e| e != "json") { continue; }
        let Some(v) = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()) else { continue };
        if v.get("sessionId").and_then(|s| s.as_str()) == Some(id) {
            return v.get("name").and_then(|n| n.as_str()).filter(|n| !n.is_empty()).map(str::to_string);
        }
    }
    None
}

/// Whether the CLI has conversation `id` on disk. None when Parcel doesn't know where it keeps them
/// (the id is then trusted).
pub fn exists(agent: &str, id: &str) -> Option<bool> {
    if id.is_empty() || id.starts_with('.') || id.contains(['/', '\\']) { return Some(false); }
    match base(agent).as_str() {
        "claude" => Some(subdirs(&claude_dir().join("projects")).any(|d| d.join(format!("{id}.jsonl")).is_file())),
        "codex" => Some(any_file(&codex_dir().join("sessions"), 4, &|n| n.ends_with(&format!("{id}.jsonl")))),
        "copilot" => Some(home().join(".copilot").join("session-state").join(id).exists()),
        "cursor-agent" => Some(subdirs(&home().join(".cursor").join("chats")).any(|d| d.join(id).is_dir())),
        "agy" => Some(crate::agy::db(id).is_some()),
        "kimi" => Some(subdirs(&home().join(".kimi").join("sessions")).any(|d| d.join(id).is_dir())),
        "qwen" => Some(subdirs(&home().join(".qwen").join("projects")).any(|d| d.join("chats").join(format!("{id}.jsonl")).is_file())),
        "droid" => Some(any_file(&home().join(".factory").join("sessions"), 1, &|n| n.strip_suffix(".jsonl") == Some(id))),
        "opencode" => {
            let sessions = opencode_dir().join("storage").join("session");
            // Newer versions keep sessions in a database Parcel doesn't read.
            if !sessions.is_dir() { return None; }
            Some(subdirs(&sessions).any(|d| d.join(format!("{id}.json")).is_file()))
        }
        _ => None,
    }
}

/// The folder a conversation must be continued from, when the CLI only finds it there: Claude Code looks
/// for `--resume <id>` among the current folder's conversations, and a tab's folder can drift (the agent
/// `cd`s, the hook reports it). Read from the transcript's own `cwd`.
pub fn folder(agent: &str, id: &str, cwd: &Path) -> Option<PathBuf> {
    if base(agent) != "claude" { return None; }
    let projects = claude_dir().join("projects");
    if projects.join(claude_project(cwd)).join(format!("{id}.jsonl")).is_file() { return None; }
    let file = subdirs(&projects).map(|d| d.join(format!("{id}.jsonl"))).find(|f| f.is_file())?;
    use std::io::BufRead as _;
    // The first few lines carry it; transcripts can be large.
    std::io::BufReader::new(std::fs::File::open(file).ok()?).lines().take(30).map_while(Result::ok).find_map(|line| {
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        v["cwd"].as_str().map(PathBuf::from).filter(|p| p.is_dir())
    })
}

/// The conversations being brought back at once, so tabs never share one: several tabs may run the same CLI
/// in the same folder, each with its own conversation.
#[derive(Default)]
pub struct Claims {
    /// Every saved id the CLIs still have: never picked as some other tab's "latest".
    saved: HashSet<String>,
    /// Ids already given to a tab in this restore.
    used: HashSet<String>,
}

impl Claims {
    /// Claims for the saved tabs' `(agent, conversation id)` pairs.
    pub fn new<'a>(tabs: impl IntoIterator<Item = (&'a str, &'a str)>) -> Self {
        Self { saved: tabs.into_iter().filter(|(a, id)| exists(a, id) != Some(false)).map(|(_, id)| id.to_string()).collect(), used: HashSet::new() }
    }
    fn free(&self, id: &str) -> bool { !self.saved.contains(id) && !self.used.contains(id) }
}

fn newest_first(mut files: Vec<PathBuf>) -> Vec<PathBuf> {
    let mtime = |p: &PathBuf| std::fs::metadata(p).and_then(|m| m.modified()).ok();
    let mut keyed: Vec<_> = files.drain(..).map(|p| (mtime(&p), p)).collect();
    keyed.sort_by(|a, b| b.0.cmp(&a.0));
    keyed.into_iter().map(|(_, p)| p).collect()
}

fn files_below(dir: &Path, depth: usize, out: &mut Vec<PathBuf>, keep: &dyn Fn(&str) -> bool) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let Ok(t) = e.file_type() else { continue };
        if t.is_dir() { if depth > 0 { files_below(&e.path(), depth - 1, out, keep); } }
        else if keep(&e.file_name().to_string_lossy()) { out.push(e.path()); }
    }
}

/// The CLI's most recent conversation in `cwd` that no other tab has: for a tab whose own id was lost.
fn latest(agent: &str, cwd: &Path, claims: &Claims) -> Option<String> {
    let mut files = vec![];
    match base(agent).as_str() {
        "claude" => {
            files_below(&claude_dir().join("projects").join(claude_project(cwd)), 0, &mut files, &|n| n.ends_with(".jsonl"));
            newest_first(files).into_iter().filter_map(|p| p.file_stem().map(|s| s.to_string_lossy().to_string())).find(|id| claims.free(id))
        }
        "codex" => {
            files_below(&codex_dir().join("sessions"), 4, &mut files, &|n| n.starts_with("rollout-") && n.ends_with(".jsonl"));
            let want = cwd.to_string_lossy();
            // The first line names the conversation and its folder. Only recent files are opened.
            newest_first(files).into_iter().take(300).find_map(|p| {
                use std::io::BufRead as _;
                let mut line = String::new();
                std::io::BufReader::new(std::fs::File::open(&p).ok()?).read_line(&mut line).ok()?;
                let v: serde_json::Value = serde_json::from_str(&line).ok()?;
                let meta = &v["payload"];
                let id = meta["id"].as_str().or(meta["session_id"].as_str())?;
                (meta["cwd"].as_str() == Some(&*want) && claims.free(id)).then(|| id.to_string())
            })
        }
        // The CLIs that never say which conversation a tab is in: the folder's newest one nobody else has.
        _ if reports_nothing(agent) => candidates_in(agent, cwd, None).into_iter().find(|id| claims.free(id)),
        _ => None,
    }
}

/// Arguments (put before the tool's own) that bring a tab's conversation back, and that conversation's id:
/// `id` when the CLI still has it and no earlier tab took it, else (only for a tab that had one, now lost)
/// the folder's latest conversation no other tab has, else none (a fresh start). A tab that never had a
/// conversation starts fresh rather than taking one that may be open elsewhere.
pub fn args(agent: &str, id: Option<&str>, cwd: &Path, claims: &mut Claims) -> (Vec<String>, Option<String>) {
    let Some(id) = id else { return (vec![], None) };
    let own = Some(id).filter(|id| !claims.used.contains(*id) && exists(agent, id) != Some(false)).map(String::from);
    let Some(id) = own.or_else(|| latest(agent, cwd, claims)) else { return (vec![], None) };
    let Some(args) = resume_args(agent, &id) else { return (vec![], None) };
    claims.used.insert(id.clone());
    (args, Some(id))
}

/// The command-line arguments (before the tool's own) with which `agent` continues conversation `id`.
/// Each was read off the CLI's own `--help` or documentation; None for a CLI that can't continue a given one.
fn resume_args(agent: &str, id: &str) -> Option<Vec<String>> {
    let id = id.to_string();
    Some(match base(agent).as_str() {
        "claude" | "cursor-agent" | "qwen" | "droid" => vec!["--resume".into(), id],
        // `--resume [value]` takes an optional value: joined with `=`, it can't be taken for a separate argument.
        "copilot" => vec![format!("--resume={id}")],
        "codex" => vec!["resume".into(), id],
        "opencode" | "kimi" => vec!["--session".into(), id],
        "agy" => vec!["--conversation".into(), id],
        _ => return None,
    })
}

/// The CLI's conversations in `cwd` written since `since` (when its agent started in the tab), newest first, for a
/// tab whose agent never reports its own (or Codex, whose hook didn't). A conversation older than the agent is
/// another tab's or an earlier one's, not this one. Empty for Claude Code, which always reports its own.
pub fn candidates_in(agent: &str, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    match base(agent).as_str() {
        "codex" => codex_in(&codex_dir().join("sessions"), cwd, since),
        "agy" => crate::agy::latest_in(cwd, since).into_iter().collect(),
        "copilot" => crate::agent_logs::copilot_in(cwd, since),
        "opencode" => crate::agent_logs::opencode_in(cwd, since),
        "cursor-agent" => cursor_in(&home().join(".cursor").join("chats"), cwd, since),
        "kimi" => kimi_in(&home().join(".kimi").join("sessions"), cwd, since),
        "qwen" => qwen_in(&home().join(".qwen").join("projects"), cwd, since),
        "droid" => droid_in(&home().join(".factory").join("sessions"), cwd, since),
        _ => vec![],
    }
}

/// The CLI's most recent conversation in `cwd` written since `since`: for a tab whose agent never reports its own
/// (and Codex before Parcel's hooks were in place).
pub fn latest_in(agent: &str, cwd: &Path, since: Option<SystemTime>) -> Option<String> {
    if reports_nothing(agent) { candidates_in(agent, cwd, since).into_iter().next() } else { latest(agent, cwd, &Claims::default()) }
}

/// Like `latest_in`, but not one of `taken` (the conversations other tabs are in), so two tabs of one CLI in one
/// folder each get their own.
pub fn latest_free_in(agent: &str, cwd: &Path, since: Option<SystemTime>, taken: &HashSet<String>) -> Option<String> {
    candidates_in(agent, cwd, since).into_iter().find(|id| !taken.contains(id))
}

/// Agents whose tab finds its conversation by its folder when it has none: the ones that never say it, and Codex,
/// whose hook says it but may not reach Parcel (hooks untrusted, an older Codex).
pub fn found_by_folder(agent: &str) -> bool { reports_nothing(agent) || base(agent) == "codex" }

/// Codex conversations in `cwd` written since `since`, newest first: the first line of each names its id and folder.
fn codex_in(sessions: &Path, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let mut files = vec![];
    files_below(sessions, 4, &mut files, &|n| n.starts_with("rollout-") && n.ends_with(".jsonl"));
    let want = cwd.to_string_lossy();
    let mut found = changed_since(files, since);
    found.sort_by(|a, b| b.0.cmp(&a.0));
    found.into_iter().take(100).filter_map(|(_, p)| {
        let v = first_line(&p)?;
        let meta = &v["payload"];
        let id = meta["id"].as_str().or(meta["session_id"].as_str())?;
        (meta["cwd"].as_str() == Some(&*want)).then(|| id.to_string())
    }).collect()
}

/// Agents that never say which conversation they are in: their tab finds it by its folder.
pub fn reports_nothing(agent: &str) -> bool { matches!(base(agent).as_str(), "agy" | "copilot" | "opencode" | "cursor-agent" | "kimi" | "qwen" | "droid") }

fn mtime(p: &Path) -> Option<SystemTime> { p.metadata().and_then(|m| m.modified()).ok() }

/// `paths` that changed since `since`, newest first.
fn changed_since(paths: impl IntoIterator<Item = PathBuf>, since: Option<SystemTime>) -> Vec<(SystemTime, PathBuf)> {
    let mut v: Vec<_> = paths.into_iter().filter_map(|p| Some((mtime(&p)?, p))).filter(|(t, _)| since.is_none_or(|s| *t >= s)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v
}

/// The first line of a file as JSON (a transcript's header). Only the first quarter megabyte is read.
fn first_line(p: &Path) -> Option<serde_json::Value> {
    use std::io::{BufRead as _, Read as _};
    let mut line = String::new();
    std::io::BufReader::new(std::fs::File::open(p).ok()?.take(256 * 1024)).read_line(&mut line).ok()?;
    serde_json::from_str(&line).ok()
}

/// Hex MD5 of a folder's path: what Cursor and Kimi name the folder that holds that project's conversations.
fn path_hash(p: &Path) -> String {
    use md5::{Digest, Md5};
    Md5::digest(p.to_string_lossy().as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn folder_name(p: &Path) -> Option<String> { p.file_name().map(|n| n.to_string_lossy().to_string()) }

/// Cursor's chats: `chats/<hash of the folder>/<chat id>/meta.json`, which says its folder and whether anything was said.
fn cursor_in(chats: &Path, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let want = cwd.to_string_lossy();
    let metas = subdirs(&chats.join(path_hash(cwd))).map(|d| d.join("meta.json"));
    changed_since(metas, since).into_iter().take(30).filter_map(|(_, meta)| {
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(&meta).ok()?).ok()?;
        let ours = v["cwd"].as_str().is_none_or(|c| c == want) && v["hasConversation"].as_bool() != Some(false);
        if ours { folder_name(meta.parent()?) } else { None }
    }).collect()
}

/// Kimi's sessions: `sessions/<hash of the folder>/<session id>/` with its `context.jsonl` and `wire.jsonl`.
fn kimi_in(sessions: &Path, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let changed = |d: &PathBuf| ["context.jsonl", "wire.jsonl"].iter().filter_map(|f| mtime(&d.join(f))).max().or_else(|| mtime(d));
    let mut v: Vec<_> = subdirs(&sessions.join(path_hash(cwd))).filter_map(|d| Some((changed(&d)?, d))).filter(|(t, _)| since.is_none_or(|s| *t >= s)).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0));
    v.into_iter().filter_map(|(_, d)| folder_name(&d)).collect()
}

/// Qwen Code's sessions: `projects/<folder>/chats/<session id>.jsonl`, every line saying its `cwd`.
fn qwen_in(projects: &Path, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let want = cwd.to_string_lossy();
    let mut files = vec![];
    for project in subdirs(projects) { files_below(&project.join("chats"), 0, &mut files, &|n| n.ends_with(".jsonl")); }
    changed_since(files, since).into_iter().take(60).filter_map(|(_, f)| {
        let v = first_line(&f)?;
        if v["cwd"].as_str() != Some(&*want) { return None; }
        v["sessionId"].as_str().map(String::from).or_else(|| f.file_stem().map(|s| s.to_string_lossy().to_string()))
    }).collect()
}

/// Droid's sessions: `sessions/[<folder>/]<session id>.jsonl`, the first line a `session_start` with its `cwd`.
/// A sub-agent's session (it names the one that called it) is not the tab's.
fn droid_in(sessions: &Path, cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let want = cwd.to_string_lossy();
    let mut files = vec![];
    files_below(sessions, 1, &mut files, &|n| n.ends_with(".jsonl"));
    changed_since(files, since).into_iter().take(60).filter_map(|(_, f)| {
        let v = first_line(&f)?;
        let ours = v["type"] == "session_start" && v["cwd"].as_str() == Some(&*want) && v["callingSessionId"].is_null();
        if ours { f.file_stem().map(|s| s.to_string_lossy().to_string()) } else { None }
    }).collect()
}

/// Where this CLI keeps conversation `id`, when Parcel knows (Claude Code).
pub fn transcript(agent: &str, id: &str) -> Option<PathBuf> {
    if base(agent) != "claude" || id.is_empty() || id.contains(['/', '\\']) { return None; }
    subdirs(&claude_dir().join("projects")).map(|d| d.join(format!("{id}.jsonl"))).find(|f| f.is_file())
}

/// Whether Parcel can move this CLI's conversations from one project to another (see `move_conversation`).
pub fn can_move(agent: &str) -> bool { base(agent) == "claude" }

/// Moves conversation `id` to the project at `to`, so the CLI continues it there: Claude Code keeps each
/// folder's conversations apart and only resumes one from its own folder. The transcript and the folder
/// beside it (subagents, large tool output) move together. Ok(false) when Parcel can't move this CLI's
/// conversations or there is none by that id.
pub fn move_conversation(agent: &str, id: &str, to: &Path) -> std::io::Result<bool> {
    if !can_move(agent) { return Ok(false); }
    move_claude(&claude_dir().join("projects"), id, to)
}

fn move_claude(projects: &Path, id: &str, to: &Path) -> std::io::Result<bool> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') { return Ok(false); }
    let Some(from) = subdirs(projects).find(|d| d.join(format!("{id}.jsonl")).is_file()) else { return Ok(false) };
    let dest = projects.join(claude_project(to));
    if from == dest { return Ok(true); }
    std::fs::create_dir_all(&dest)?;
    for name in [format!("{id}.jsonl"), id.to_string()] {
        let (a, b) = (from.join(&name), dest.join(&name));
        if !a.exists() { continue; }
        if b.is_dir() { std::fs::remove_dir_all(&b)?; } else if b.exists() { std::fs::remove_file(&b)?; }
        std::fs::rename(&a, &b)?;
    }
    Ok(true)
}

/// Whether a hook's conversation id is one worth keeping: the agent wrote its transcript (Claude Code and
/// Codex name it in `transcript_path`). A session that never got a message has none yet; keeping its id
/// would replace the real conversation's.
pub fn transcript_written(transcript_path: Option<&str>) -> bool {
    transcript_path.map_or(true, |p| Path::new(p).is_file())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_running_session_is_found_by_its_id_in_the_registry() {
        let dir = std::env::temp_dir().join(format!("parcel-sessions-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("101.json"), r#"{"sessionId":"aaa-111","name":"insyafatura-ab","status":"idle"}"#).unwrap();
        std::fs::write(dir.join("102.json"), r#"{"sessionId":"bbb-222","name":"ihracat-gcb-kdv-istisna-donem"}"#).unwrap();
        std::fs::write(dir.join("103.json"), r#"{"sessionId":"ccc-333","name":""}"#).unwrap();
        std::fs::write(dir.join("104.json"), "not json").unwrap();
        std::fs::write(dir.join("101.key"), r#"{"sessionId":"zzz-999","name":"a key file is no session"}"#).unwrap();
        assert_eq!(name_in(&dir, "aaa-111").as_deref(), Some("insyafatura-ab"));
        assert_eq!(name_in(&dir, "bbb-222").as_deref(), Some("ihracat-gcb-kdv-istisna-donem"));
        assert_eq!(name_in(&dir, "ccc-333"), None, "an empty name says nothing");
        assert_eq!(name_in(&dir, "zzz-999"), None);
        assert_eq!(name_in(&dir, "nope"), None);
        assert_eq!(name_in(&dir.join("missing"), "aaa-111"), None);
        assert_eq!(session_name("codex", "aaa-111"), None, "only Claude Code keeps such a registry");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn claude_folder_names() {
        assert_eq!(claude_project(Path::new("/Users/me/DEV/~acme/a.b")), "-Users-me-DEV--acme-a-b");
        assert_eq!(claude_project(Path::new("/a/😀")), "-a---");
    }

    #[test]
    fn bases_and_missing_transcripts() {
        assert_eq!(base("/opt/homebrew/bin/claude"), "claude");
        assert!(transcript_written(None));
        assert!(!transcript_written(Some("/nonexistent/parcel/x.jsonl")));
        assert_eq!(exists("claude", "../x"), Some(false));
        assert_eq!(exists("unknown-cli", "abc"), None);
    }

    #[test]
    fn unknown_conversation_is_not_resumed() {
        let cwd = std::env::temp_dir().join(format!("parcel-resume-{}", uuid::Uuid::new_v4().simple()));
        let mut claims = Claims::default();
        assert_eq!(args("claude", Some("00000000-0000-0000-0000-000000000000"), &cwd, &mut claims), (vec![], None));
        // A CLI Parcel can't continue a conversation of.
        assert_eq!(args("grok", Some("abc"), &cwd, &mut claims), (vec![], None));
    }

    #[test]
    fn two_tabs_never_share_a_conversation() {
        let mut claims = Claims::default();
        claims.used.insert("ses_1".into());
        // An id one tab took (saved, or picked as its folder's latest) is not handed to another.
        assert!(!claims.free("ses_1") && claims.free("ses_2"));
        assert_eq!(args("agy", Some("ses_1"), Path::new("/nowhere"), &mut claims), (vec![], None));
    }

    #[test]
    fn each_cli_continues_a_conversation_its_own_way() {
        let a = |agent: &str| resume_args(agent, "ID").unwrap();
        assert_eq!(a("claude"), ["--resume", "ID"]);
        assert_eq!(a("/usr/local/bin/codex"), ["resume", "ID"]);
        assert_eq!(a("agy"), ["--conversation", "ID"]);
        assert_eq!(a("copilot"), ["--resume=ID"]);
        assert_eq!(a("opencode"), ["--session", "ID"]);
        assert_eq!(a("kimi"), ["--session", "ID"]);
        assert_eq!(a("cursor-agent"), ["--resume", "ID"]);
        assert_eq!(a("qwen"), ["--resume", "ID"]);
        assert_eq!(a("droid"), ["--resume", "ID"]);
        assert!(resume_args("grok", "ID").is_none());
        // Every CLI whose conversation a tab finds by its folder can also be told to continue one.
        for agent in ["agy", "copilot", "opencode", "cursor-agent", "kimi", "qwen", "droid"] {
            assert!(reports_nothing(agent) && resume_args(agent, "x").is_some(), "{agent}");
        }
        assert!(!reports_nothing("claude") && !reports_nothing("codex") && !reports_nothing("grok"));
    }

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Writes `text` to `path` (folders made) and dates it `secs_ago` seconds back.
    fn put(path: &Path, text: &str, secs_ago: u64) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
        let at = SystemTime::now() - std::time::Duration::from_secs(secs_ago);
        std::fs::OpenOptions::new().write(true).open(path).unwrap().set_modified(at).unwrap();
    }

    fn ago(secs: u64) -> Option<SystemTime> { Some(SystemTime::now() - std::time::Duration::from_secs(secs)) }

    #[test]
    fn codex_conversations_of_a_folder_since_the_agent_started() {
        let root = scratch("codex");
        let meta = |id: &str, cwd: &str| format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\",\"cwd\":\"{cwd}\"}}}}\nmore\n");
        put(&root.join("2026/12/20/rollout-a-new.jsonl"), &meta("new", "/w/app"), 10);
        put(&root.join("2026/12/20/rollout-b-other.jsonl"), &meta("other", "/w/site"), 5);
        put(&root.join("2026/12/19/rollout-c-old.jsonl"), &meta("old", "/w/app"), 4000);
        put(&root.join("2026/12/20/rollout-d-newer.jsonl"), &meta("newer", "/w/app"), 2);
        assert_eq!(codex_in(&root, Path::new("/w/app"), ago(600)), ["newer", "new"]);
        assert_eq!(codex_in(&root, Path::new("/w/app"), None), ["newer", "new", "old"]);
        assert!(found_by_folder("/usr/local/bin/codex") && found_by_folder("opencode") && !found_by_folder("claude"));
    }

    #[test]
    fn folders_are_named_by_the_md5_of_their_path() {
        // RFC 1321's test vector: Cursor and Kimi name a project's folder after exactly this.
        assert_eq!(path_hash(Path::new("abc")), "900150983cd24fb0d6963f7d28e17f72");
    }

    #[test]
    fn cursor_chats_of_a_folder_newest_first() {
        let (chats, cwd) = (scratch("cursor"), Path::new("/work/shop"));
        let dir = chats.join(path_hash(cwd));
        put(&dir.join("old").join("meta.json"), r#"{"cwd":"/work/shop","hasConversation":true}"#, 3600);
        put(&dir.join("new").join("meta.json"), r#"{"cwd":"/work/shop","hasConversation":true}"#, 10);
        // Opened but nothing said yet, and a chat that says another folder.
        put(&dir.join("empty").join("meta.json"), r#"{"cwd":"/work/shop","hasConversation":false}"#, 5);
        put(&dir.join("elsewhere").join("meta.json"), r#"{"cwd":"/work/other","hasConversation":true}"#, 5);
        assert_eq!(cursor_in(&chats, cwd, None), ["new", "old"]);
        // Only what changed since the agent started in the tab.
        assert_eq!(cursor_in(&chats, cwd, ago(60)), ["new"]);
        assert!(cursor_in(&chats, Path::new("/work/none"), None).is_empty());
        let _ = std::fs::remove_dir_all(chats);
    }

    #[test]
    fn kimi_sessions_of_a_folder_newest_first() {
        let (sessions, cwd) = (scratch("kimi"), Path::new("/work/shop"));
        let dir = sessions.join(path_hash(cwd));
        put(&dir.join("s-old").join("context.jsonl"), "{}\n", 3600);
        put(&dir.join("s-new").join("wire.jsonl"), "{}\n", 10);
        put(&sessions.join(path_hash(Path::new("/work/other"))).join("s-other").join("context.jsonl"), "{}\n", 5);
        assert_eq!(kimi_in(&sessions, cwd, None), ["s-new", "s-old"]);
        assert_eq!(kimi_in(&sessions, cwd, ago(60)), ["s-new"]);
        let _ = std::fs::remove_dir_all(sessions);
    }

    #[test]
    fn qwen_sessions_say_their_folder_on_every_line() {
        let (projects, cwd) = (scratch("qwen"), Path::new("/work/shop"));
        put(&projects.join("-work-shop").join("chats").join("aaa.jsonl"), "{\"sessionId\":\"aaa\",\"cwd\":\"/work/shop\"}\n{\"x\":1}\n", 100);
        put(&projects.join("-work-shop").join("chats").join("bbb.jsonl"), "{\"sessionId\":\"bbb\",\"cwd\":\"/work/shop\"}\n", 10);
        // The folder name is ambiguous ("/work-shop" flattens the same way): the record decides.
        put(&projects.join("-work-shop").join("chats").join("ccc.jsonl"), "{\"sessionId\":\"ccc\",\"cwd\":\"/work-shop\"}\n", 1);
        assert_eq!(qwen_in(&projects, cwd, None), ["bbb", "aaa"]);
        assert_eq!(qwen_in(&projects, cwd, ago(50)), ["bbb"]);
        let _ = std::fs::remove_dir_all(projects);
    }

    #[test]
    fn droid_sessions_flat_or_one_folder_deep() {
        let (sessions, cwd) = (scratch("droid"), Path::new("/work/shop"));
        let start = |cwd: &str, extra: &str| format!("{{\"type\":\"session_start\",\"cwd\":\"{cwd}\"{extra}}}\n{{\"type\":\"message\"}}\n");
        put(&sessions.join("flat.jsonl"), &start("/work/shop", ""), 100);
        put(&sessions.join("-work-shop").join("deep.jsonl"), &start("/work/shop", ""), 10);
        // A sub-agent's session names the one that called it; another folder's is not ours.
        put(&sessions.join("-work-shop").join("sub.jsonl"), &start("/work/shop", ",\"callingSessionId\":\"deep\""), 1);
        put(&sessions.join("-work-shop").join("other.jsonl"), &start("/work/other", ""), 1);
        put(&sessions.join("flat.settings.json"), "{}", 1);
        assert_eq!(droid_in(&sessions, cwd, None), ["deep", "flat"]);
        let _ = std::fs::remove_dir_all(sessions);
    }

    #[test]
    fn conversations_move_between_projects() {
        let root = std::env::temp_dir().join(format!("parcel-move-{}", uuid::Uuid::new_v4().simple()));
        let projects = root.join("projects");
        let from = projects.join(claude_project(Path::new("/a/one")));
        std::fs::create_dir_all(from.join("abc").join("subagents")).unwrap();
        std::fs::write(from.join("abc.jsonl"), "{}\n").unwrap();
        std::fs::write(from.join("other.jsonl"), "{}\n").unwrap();
        assert!(move_claude(&projects, "abc", Path::new("/b/two")).unwrap());
        let dest = projects.join(claude_project(Path::new("/b/two")));
        assert!(dest.join("abc.jsonl").is_file() && dest.join("abc").join("subagents").is_dir());
        assert!(!from.join("abc.jsonl").exists() && from.join("other.jsonl").is_file());
        assert!(!move_claude(&projects, "missing", Path::new("/b/two")).unwrap());
        assert!(!move_claude(&projects, "../abc", Path::new("/b/two")).unwrap());
        let _ = std::fs::remove_dir_all(root);
    }
}
