//! An agent conversation's last reply, from the agent's own log: Claude Code's
//! `~/.claude/projects/<folder>/<session>.jsonl` or Codex's `~/.codex/sessions/**/rollout-…-<session>.jsonl`.
use std::io::{Read as _, Seek as _, SeekFrom};
use std::path::{Path, PathBuf};

/// The last text the agent wrote in conversation `session`, shortened to about `max` characters.
pub fn last_reply(session: &str, max: usize) -> Option<String> {
    if session.is_empty() || session.contains(['/', '\\']) { return None; }
    let home = dirs::home_dir()?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")).join("projects");
    if let Some(file) = claude_log(&claude, session) { if let Some(t) = last_text(&file, false) { return Some(shorten(&t, max)); } }
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("sessions");
    let file = codex_log(&codex, session)?;
    last_text(&file, true).map(|t| shorten(&t, max))
}

/// The agent's own log file for `session` (Claude Code's or Codex's JSONL), for showing it to the person.
pub fn log_path(session: &str) -> Option<PathBuf> {
    if session.is_empty() || session.contains(['/', '\\']) { return None; }
    let home = dirs::home_dir()?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")).join("projects");
    if let Some(p) = claude_log(&claude, session) { return Some(p); }
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("sessions");
    codex_log(&codex, session)
}

fn claude_log(projects: &Path, session: &str) -> Option<PathBuf> {
    let name = format!("{session}.jsonl");
    std::fs::read_dir(projects).ok()?.flatten().map(|e| e.path().join(&name)).find(|p| p.is_file())
}

fn codex_log(sessions: &Path, session: &str) -> Option<PathBuf> {
    let suffix = format!("{session}.jsonl");
    let mut stack = vec![sessions.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() { stack.push(p); } else if p.file_name().is_some_and(|n| n.to_string_lossy().ends_with(&suffix)) { return Some(p); }
        }
    }
    None
}

/// The newest assistant text in the last half megabyte of a log.
fn last_text(path: &Path, codex: bool) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let start = len.saturating_sub(512 * 1024);
    f.seek(SeekFrom::Start(start)).ok()?;
    let mut bytes = vec![];
    f.read_to_end(&mut bytes).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    for line in text.lines().rev() {
        let found = if codex { codex_text(line) } else { claude_text(line) };
        if let Some(t) = found.filter(|t| !t.trim().is_empty()) { return Some(t); }
    }
    None
}

fn claude_text(line: &str) -> Option<String> {
    if !line.contains("\"assistant\"") || !line.contains("\"text\"") { return None; }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v["type"] != "assistant" { return None; }
    let parts: Vec<&str> = v["message"]["content"].as_array()?.iter().filter(|c| c["type"] == "text").filter_map(|c| c["text"].as_str()).collect();
    (!parts.is_empty()).then(|| parts.join("\n\n"))
}

fn codex_text(line: &str) -> Option<String> {
    if !line.contains("\"agent_message\"") && !line.contains("\"assistant\"") { return None; }
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let p = &v["payload"];
    if p["type"] == "agent_message" { return p["message"].as_str().map(str::to_string); }
    if p["type"] == "message" && p["role"] == "assistant" {
        let parts: Vec<&str> = p["content"].as_array()?.iter().filter_map(|c| c["text"].as_str()).collect();
        return (!parts.is_empty()).then(|| parts.join("\n\n"));
    }
    None
}

/// Keeps the end of a long reply (where the conclusion usually is), cut at a word.
fn shorten(text: &str, max: usize) -> String {
    let t = text.trim();
    let count = t.chars().count();
    if count <= max { return t.to_string(); }
    let tail: String = t.chars().skip(count - max).collect();
    let cut = tail.find(char::is_whitespace).map(|i| &tail[i..]).unwrap_or(&tail);
    format!("…{}", cut.trim_start())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_newest_reply() {
        let dir = std::env::temp_dir().join(format!("parcel-transcript-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let claude = dir.join("c.jsonl");
        std::fs::write(&claude, [
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"First"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","name":"Bash"}]}}"#,
            r#"{"type":"assistant","message":{"content":[{"type":"text","text":"Done: tests pass."}]}}"#,
            r#"{"type":"user","message":{"content":[{"type":"tool_result","content":"ok"}]}}"#,
        ].join("\n")).unwrap();
        assert_eq!(last_text(&claude, false).as_deref(), Some("Done: tests pass."));
        let codex = dir.join("x.jsonl");
        std::fs::write(&codex, [
            r#"{"type":"response_item","payload":{"type":"message","role":"assistant","content":[{"type":"output_text","text":"Fixed it."}]}}"#,
            r#"{"type":"event_msg","payload":{"type":"token_count"}}"#,
        ].join("\n")).unwrap();
        assert_eq!(last_text(&codex, true).as_deref(), Some("Fixed it."));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn long_replies_keep_their_end() {
        assert_eq!(shorten("one two three four", 9), "…four");
        assert_eq!(shorten("short", 9), "short");
    }
}

/// A picture in a turn (pasted or attached by the person), decoded from the log's base64 block. Not sent to the
/// phone: it gets the text and the "[Image #1]" marks.
#[derive(Clone, Debug, PartialEq)]
pub struct ChatImage {
    /// "image/png", "image/jpeg"…
    pub media_type: String,
    pub data: Vec<u8>,
}

/// One turn of an agent's conversation, for the chat views (desktop and phone).
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct ChatMsg {
    /// "user", "assistant", "thinking" (the model's thinking / Codex reasoning summary, before the reply it led
    /// to), "tool" (a call, one line), "question" (AskUserQuestion, with its options) or "subagent" (a Task/Agent
    /// call, Codex `spawn_agent`).
    pub role: String,
    /// The turn's text; for a sub-agent, what it was asked to do (its description, else the prompt's first line).
    pub text: String,
    /// A question's options; for a sub-agent, its own tool calls as one-liners ("Read src/x.rs"), the newest 40.
    pub options: Vec<String>,
    /// The tool call's id (tool, question and subagent turns), so its result can be matched; for the other turns
    /// the log entry's own id (a user entry's uuid, a reply's message id), so a turn keeps its identity on the
    /// phone while its text still grows.
    pub id: Option<String>,
    /// A question that got its answer, a sub-agent that finished (a result for its id is in the log).
    pub answered: bool,
    /// What was chosen, when the log says (from the tool_result); a sub-agent's final report.
    pub answer: Option<String>,
    /// Pictures in the turn, in the order of their "[Image #n]" marks.
    #[serde(skip)]
    pub images: Vec<ChatImage>,
}

impl ChatMsg {
    pub fn new(role: &str, text: impl Into<String>) -> Self { ChatMsg { role: role.into(), text: text.into(), options: vec![], id: None, answered: false, answer: None, images: vec![] } }
}

/// The last `max` turns of conversation `session`, from the agent's own log (Claude Code or Codex).
/// Tool results and the agents' own bookkeeping lines are left out; a tool call becomes one line, a sub-agent
/// one "subagent" turn, thinking a "thinking" turn.
///
/// The log is read incrementally: the parsed turns are kept per session, and when the file only grew, just the
/// appended lines are parsed (see `Cached`).
pub fn chat(session: &str, max: usize) -> Option<Vec<ChatMsg>> {
    if let Some(db) = crate::agy::db(session) { return Some(crate::agy::chat(&db, max)); }
    if let Some(log) = crate::agent_logs::copilot_log(session) { return Some(crate::agent_logs::copilot_chat(&log, max)); }
    if crate::agent_logs::opencode_session(session) { return Some(crate::agent_logs::opencode_chat(session, max)); }
    let (file, codex) = locate(session)?;
    let slot = cache_slot(session);
    let mut entry = slot.lock().unwrap_or_else(|e| e.into_inner());
    Some(read_cached(&mut entry, session, &file, codex, max))
}

/// When the conversation's log (or the log of one of its sub-agents) last changed, to read it again only then.
pub fn chat_changed(session: &str) -> Option<std::time::SystemTime> {
    if let Some(db) = crate::agy::db(session) { return crate::agy::changed(&db); }
    if let Some(log) = crate::agent_logs::copilot_log(session) { return crate::agent_logs::copilot_changed(&log); }
    if crate::agent_logs::opencode_session(session) { return crate::agent_logs::opencode_changed(session); }
    let (file, codex) = locate(session)?;
    let mut stamp = file.metadata().ok()?.modified().ok()?;
    let mut bump = |p: &Path| if let Ok(m) = p.metadata().and_then(|m| m.modified()) { stamp = stamp.max(m); };
    if codex {
        // Codex sub-agents write their own rollouts; the ones already found are in the cache.
        let slot = cache_slot(session);
        if let Ok(entry) = slot.try_lock() {
            for p in entry.as_ref().map(|c| c.links.values().cloned().collect::<Vec<_>>()).unwrap_or_default() { bump(&p); }
        }
    } else if let Ok(rd) = std::fs::read_dir(file.with_extension("").join("subagents")) {
        for e in rd.flatten() {
            let p = e.path();
            if p.extension().is_some_and(|x| x == "jsonl") { bump(&p); }
        }
    }
    Some(stamp)
}

/// The log file of `session` and whether it is a Codex rollout.
fn locate(session: &str) -> Option<(PathBuf, bool)> {
    if session.is_empty() || session.contains(['/', '\\']) { return None; }
    let home = dirs::home_dir()?;
    let claude = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home.join(".claude")).join("projects");
    if let Some(file) = claude_log(&claude, session) { return Some((file, false)); }
    let codex = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home.join(".codex")).join("sessions");
    codex_log(&codex, session).map(|f| (f, true))
}

/// The first log window read is this big; it grows (×4, up to `MAX_WINDOW`) while it holds fewer turns than asked,
/// since a few huge bookkeeping lines can fill it.
const FIRST_WINDOW: u64 = 1024 * 1024;
const MAX_WINDOW: u64 = 16 * 1024 * 1024;
/// A session's cache is dropped when nobody read it for this long.
const CACHE_IDLE: std::time::Duration = std::time::Duration::from_secs(600);
/// At most this many tool lines are listed for a sub-agent (the newest).
const SUB_LINES: usize = 40;
/// Thinking turns are cut at this many characters.
const MAX_THINKING: usize = 4000;

type Slot = std::sync::Arc<std::sync::Mutex<Option<Cached>>>;

/// The cache of one session, created on first use; idle ones are dropped on the way.
fn cache_slot(session: &str) -> Slot {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, Slot)>>> = std::sync::OnceLock::new();
    let mut map = CACHE.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let now = std::time::Instant::now();
    map.retain(|k, (used, _)| k == session || now.duration_since(*used) < CACHE_IDLE);
    let (used, slot) = map.entry(session.to_string()).or_insert_with(|| (now, Default::default()));
    *used = now;
    slot.clone()
}

/// What is kept of a session between reads: the turns parsed so far and where in the file parsing stopped.
struct Cached {
    path: PathBuf,
    codex: bool,
    /// The file's first bytes when it was read: a different head means the file was replaced.
    head: Vec<u8>,
    /// Bytes consumed so far (up to the end of the last complete line).
    end: u64,
    /// Parsing started at the file's beginning and no turn was dropped since.
    whole: bool,
    /// The `max` the window was sized for.
    built_for: usize,
    b: Builder,
    /// Sub-agent logs read so far.
    subs: std::collections::HashMap<PathBuf, SubLog>,
    /// A sub-agent's call id → its own log.
    links: std::collections::HashMap<String, PathBuf>,
    /// Claude `agent-*.meta.json` / Codex rollouts already looked at for links.
    looked: std::collections::HashSet<PathBuf>,
}

const HEAD: usize = 256;

fn read_head(f: &mut std::fs::File) -> Vec<u8> {
    let mut head = vec![0; HEAD];
    let mut n = 0;
    if f.seek(SeekFrom::Start(0)).is_ok() {
        while n < HEAD { match f.read(&mut head[n..]) { Ok(0) | Err(_) => break, Ok(k) => n += k } }
    }
    head.truncate(n);
    head
}

fn read_cached(entry: &mut Option<Cached>, session: &str, path: &Path, codex: bool, max: usize) -> Vec<ChatMsg> {
    let Ok(mut f) = std::fs::File::open(path) else { *entry = None; return vec![] };
    let len = f.metadata().map(|m| m.len()).unwrap_or(0);
    let head = read_head(&mut f);
    let fresh = entry.as_ref().is_some_and(|c| {
        c.path == path && c.codex == codex && len >= c.end && head.starts_with(&c.head[..c.head.len().min(head.len())]) && c.head.len() <= head.len()
            // "Show earlier": more turns than the window holds, and the file has more.
            && !(max > c.built_for && c.b.out.len() < max && !c.whole)
    });
    if !fresh { *entry = Some(build(&mut f, path, codex, len, head.clone(), max)); }
    let Some(c) = entry.as_mut() else { return vec![] };
    if fresh && len > c.end {
        let mut bytes = vec![];
        if f.seek(SeekFrom::Start(c.end)).is_ok() && f.read_to_end(&mut bytes).is_ok() {
            c.end += feed(&mut c.b, &bytes, codex) as u64;
        }
    }
    if c.head.len() < HEAD { c.head = head; }
    c.built_for = c.built_for.max(max);
    if codex { c.codex_subs(session) } else { c.claude_subs() }
    // Memory stays bounded: a long-running session keeps only its newer turns.
    let keep = c.built_for.max(200) * 2;
    if c.b.out.len() > keep { c.b.trim(c.b.out.len() - keep); c.whole = false; }
    let from = c.b.out.len().saturating_sub(max);
    c.b.out[from..].to_vec()
}

/// Parses the end of a log from scratch: the last megabyte, grown while it holds fewer than `max` turns.
fn build(f: &mut std::fs::File, path: &Path, codex: bool, len: u64, head: Vec<u8>, max: usize) -> Cached {
    let mut window = FIRST_WINDOW;
    loop {
        let start = len.saturating_sub(window);
        let mut bytes = vec![];
        let ok = f.seek(SeekFrom::Start(start)).is_ok() && f.read_to_end(&mut bytes).is_ok();
        // Cut to what the size said: the file may have grown meanwhile, the rest is read next time.
        bytes.truncate((len - start) as usize);
        // A window that starts mid-file starts mid-line: that line is skipped.
        let skip = if start > 0 { bytes.iter().position(|&c| c == b'\n').map_or(bytes.len(), |i| i + 1) } else { 0 };
        let mut b = Builder::default();
        let used = if ok { feed(&mut b, &bytes[skip..], codex) } else { 0 };
        if !ok || b.out.len() >= max || start == 0 || window >= MAX_WINDOW {
            return Cached {
                path: path.to_path_buf(), codex, head, end: start + (skip + used) as u64, whole: start == 0, built_for: max, b,
                subs: Default::default(), links: Default::default(), looked: Default::default(),
            };
        }
        window *= 4;
    }
}

/// Feeds the complete lines of `bytes` to the builder and says how many bytes they took. A last line without its
/// newline counts only when it is whole JSON already; otherwise it is being written and is read next time.
fn feed(b: &mut Builder, bytes: &[u8], codex: bool) -> usize {
    let mut used = 0;
    while used < bytes.len() {
        let rest = &bytes[used..];
        let (line, next) = match rest.iter().position(|&c| c == b'\n') { Some(i) => (&rest[..i], used + i + 1), None => (rest, bytes.len()) };
        let parsed = serde_json::from_slice::<serde_json::Value>(line);
        if next == bytes.len() && !bytes.ends_with(b"\n") && parsed.is_err() { break; }
        if let Ok(v) = parsed { b.line(&v, codex); }
        used = next;
    }
    used
}

impl Cached {
    /// Claude Code writes each sub-agent to `<session>/subagents/agent-<agentId>.jsonl`, next to an
    /// `agent-<agentId>.meta.json` naming the Task/Agent call (`toolUseId`). The call's result names the agent too.
    fn claude_subs(&mut self) {
        let ids: Vec<String> = self.b.out.iter().filter(|m| m.role == "subagent").filter_map(|m| m.id.clone()).collect();
        if ids.is_empty() { return; }
        let dir = self.path.with_extension("").join("subagents");
        for (agent, call) in &self.b.agents { self.links.entry(call.clone()).or_insert_with(|| dir.join(format!("agent-{agent}.jsonl"))); }
        if ids.iter().any(|i| !self.links.contains_key(i)) {
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                let Some(name) = p.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".meta.json")) else { continue };
                if self.looked.contains(&p) { continue; }
                // A meta file being written doesn't parse yet; it is read again next time.
                let Some(meta) = std::fs::read(&p).ok().and_then(|b| serde_json::from_slice::<serde_json::Value>(&b).ok()) else { continue };
                if let Some(call) = meta["toolUseId"].as_str() { self.links.insert(call.to_string(), dir.join(format!("{name}.jsonl"))); }
                self.looked.insert(p);
            }
        }
        self.fill_subs(&ids, false);
    }

    /// Codex sub-agents run in their own rollouts (usually in the same day folder), whose `session_meta` names
    /// this session as `parent_thread_id` and the agent's path (`/root/<task_name>`).
    fn codex_subs(&mut self, session: &str) {
        let ids: Vec<String> = self.b.out.iter().filter(|m| m.role == "subagent").filter_map(|m| m.id.clone()).collect();
        if ids.is_empty() { return; }
        if ids.iter().any(|i| !self.links.contains_key(i)) {
            let dir = self.path.parent().map(Path::to_path_buf).unwrap_or_default();
            for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                let p = e.path();
                if p == self.path || self.looked.contains(&p) || p.extension().is_none_or(|x| x != "jsonl") { continue; }
                let Some(first) = first_line(&p) else { continue };
                self.looked.insert(p.clone());
                let Ok(v) = serde_json::from_str::<serde_json::Value>(&first) else { continue };
                let m = &v["payload"];
                let spawn = &m["source"]["subagent"]["thread_spawn"];
                let parent = spawn["parent_thread_id"].as_str().or(m["parent_thread_id"].as_str());
                if parent != Some(session) { continue; }
                let Some(agent) = spawn["agent_path"].as_str().or(m["agent_path"].as_str()) else { continue };
                if let Some(call) = self.b.spawned_call(agent) { self.links.insert(call, p); }
            }
        }
        self.fill_subs(&ids, true);
    }

    /// Reads what is new in each linked sub-agent log and lists its tool calls on the sub-agent's turn.
    fn fill_subs(&mut self, ids: &[String], codex: bool) {
        for id in ids {
            let Some(path) = self.links.get(id) else { continue };
            let sub = self.subs.entry(path.clone()).or_default();
            if !sub.update(path, codex) { continue; }
            let lines: Vec<String> = sub.lines.iter().cloned().collect();
            if let Some(t) = self.b.out.iter_mut().find(|m| m.role == "subagent" && m.id.as_deref() == Some(id)) { t.options = lines; }
        }
    }
}

/// A file's first line (up to 1 MB), when it is complete.
fn first_line(path: &Path) -> Option<String> {
    use std::io::BufRead as _;
    let f = std::fs::File::open(path).ok()?;
    let mut line = String::new();
    std::io::BufReader::new(f).take(1024 * 1024).read_line(&mut line).ok()?;
    line.ends_with('\n').then_some(line)
}

/// A sub-agent's own log, read incrementally: its newest tool calls as one-liners.
#[derive(Default)]
struct SubLog {
    end: u64,
    lines: std::collections::VecDeque<String>,
}

impl SubLog {
    /// Reads what was appended since last time. False when the log can't be read (not there yet).
    fn update(&mut self, path: &Path, codex: bool) -> bool {
        let Ok(mut f) = std::fs::File::open(path) else { return false };
        let len = f.metadata().map(|m| m.len()).unwrap_or(0);
        if len < self.end { *self = SubLog::default(); }
        if len == self.end { return true; }
        let mut bytes = vec![];
        if f.seek(SeekFrom::Start(self.end)).is_err() || f.read_to_end(&mut bytes).is_err() { return true; }
        bytes.truncate((len - self.end) as usize);
        // Only whole lines; a line being written is read next time.
        let Some(cut) = bytes.iter().rposition(|&c| c == b'\n') else { return true };
        self.end += cut as u64 + 1;
        for line in bytes[..cut].split(|&c| c == b'\n') {
            let s = String::from_utf8_lossy(line);
            if !s.contains(if codex { "_call\"" } else { "\"tool_use\"" }) { continue; }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&s) else { continue };
            let found: Vec<String> = if codex {
                codex_turn(&v).into_iter().filter(|t| t.role == "tool" || t.role == "subagent").map(|t| t.text).collect()
            } else if v["type"] == "assistant" {
                let cwd = v["cwd"].as_str();
                v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use")
                    .map(|b| tool_line(b["name"].as_str().unwrap_or("tool"), &b["input"], cwd)).collect()
            } else { vec![] };
            for l in found {
                self.lines.push_back(l);
                if self.lines.len() > SUB_LINES { self.lines.pop_front(); }
            }
        }
        true
    }
}

/// Builds the conversation from log lines and keeps the last `max` turns, in order.
#[cfg(test)]
fn turns_of<'a>(lines: impl Iterator<Item = &'a str>, codex: bool, max: usize) -> Vec<ChatMsg> {
    let mut b = Builder::default();
    for line in lines {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        b.line(&v, codex);
    }
    let mut out = b.out;
    if out.len() > max { out.drain(..out.len() - max); }
    out
}

#[derive(Default)]
struct Builder {
    out: Vec<ChatMsg>,
    /// Entries already read (a resumed session writes some lines again).
    seen: std::collections::HashSet<String>,
    /// The assistant message being streamed (its `message.id`) and its turns so far.
    streaming: Option<Streaming>,
    /// Claude: a sub-agent's `agentId` → the Task/Agent call that started it (from the call's result).
    agents: std::collections::HashMap<String, String>,
    /// Claude, older logs: sidechain records in the session file, by `agentId` → the call they are grouped under.
    sidechains: std::collections::HashMap<String, String>,
    /// Codex: spawned agents, (task name or `/root/…` path, spawn call id).
    spawned: Vec<(String, String)>,
}

struct Streaming {
    id: String,
    /// Index of the message's text turn, and of its thinking turn.
    text: Option<usize>,
    thinking: Option<usize>,
}

impl Builder {
    fn push(&mut self, t: ChatMsg) { self.push_turn(t, true) }

    /// `dedupe`: the same text right after itself is a resume's copy and shows once. Claude's prompts skip it:
    /// each entry has its own uuid (a resume's copies are already left out by theirs), so the same prompt twice is
    /// the person sending it again (after an interrupted turn), and it shows twice.
    fn push_turn(&mut self, t: ChatMsg, dedupe: bool) {
        if dedupe && t.role != "tool" && self.out.last().is_some_and(|l| l.role == t.role && l.text == t.text) { return; }
        if t.role == "user" {
            // The person wrote instead of picking an option: the question is behind them.
            for q in self.out.iter_mut().filter(|m| m.role == "question" && !m.answered) { q.answered = true; }
        }
        self.out.push(t);
    }

    /// Pushes `t` and returns its index (or the index of the identical turn it repeats).
    fn push_at(&mut self, t: ChatMsg) -> usize {
        let before = self.out.len();
        self.push(t);
        if self.out.len() > before { before } else { before.saturating_sub(1) }
    }

    /// Drops the first `n` turns (memory bound for long sessions).
    fn trim(&mut self, n: usize) {
        let n = n.min(self.out.len());
        self.out.drain(..n);
        if let Some(s) = self.streaming.as_mut() {
            s.text = s.text.and_then(|i| i.checked_sub(n));
            s.thinking = s.thinking.and_then(|i| i.checked_sub(n));
        }
    }

    fn line(&mut self, v: &serde_json::Value, codex: bool) {
        if codex { self.codex(v) } else { self.claude(v) }
    }

    fn sub_turn(&mut self, id: &str) -> Option<&mut ChatMsg> {
        self.out.iter_mut().rev().find(|m| m.role == "subagent" && m.id.as_deref() == Some(id))
    }

    fn claude(&mut self, v: &serde_json::Value) {
        let kind = v["type"].as_str().unwrap_or("");
        // A background sub-agent's end can also come as a queued command (folded into a running turn).
        let queued = match kind { "queue-operation" => v["content"].as_str(), "attachment" => v["attachment"]["prompt"].as_str(), _ => None };
        if let Some(q) = queued.filter(|q| q.contains("<task-notification>")) { self.notification(q); return; }
        // What the person typed while the agent worked (pictures included) comes as a queued command, not a
        // user entry: it is a turn of theirs all the same.
        if kind == "attachment" && v["attachment"]["type"] == "queued_command" && (v["attachment"]["origin"]["kind"] == "human" || v["attachment"]["humanTurn"] == true) {
            if let Some(uuid) = v["uuid"].as_str() { if !self.seen.insert(uuid.to_string()) { return; } }
            let prompt = &v["attachment"]["prompt"];
            let mut text: Vec<String> = prompt.as_str().map(|s| vec![s.trim().to_string()]).unwrap_or_default();
            let mut pics = vec![];
            for b in prompt.as_array().into_iter().flatten() {
                match b["type"].as_str() {
                    Some("text") => if let Some(t) = b["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) { text.push(t.to_string()); },
                    Some("image") => if pics.len() < MAX_IMAGES { pics.extend(claude_image(b)); },
                    _ => {}
                }
            }
            let text = text.join("\n\n");
            if text.is_empty() && pics.is_empty() { return; }
            self.streaming = None;
            let mut m = ChatMsg::new("user", if text.is_empty() { "[image]".to_string() } else { text });
            m.images = pics;
            m.id = v["uuid"].as_str().map(|u| format!("u:{u}"));
            self.push(m);
            return;
        }
        if kind != "user" && kind != "assistant" { return; }
        if let Some(uuid) = v["uuid"].as_str() { if !self.seen.insert(uuid.to_string()) { return; } }
        // Sub-agents (Task/Agent tool) of older Claude Code talk in the same file: their calls go on the sub-agent's turn.
        if v["isSidechain"].as_bool() == Some(true) { self.sidechain(v); return; }
        if kind == "user" { self.claude_user(v) } else { self.claude_assistant(v) }
    }

    /// A sidechain record: its tool calls are listed on the sub-agent turn it belongs to, found by `agentId`
    /// (from the call's result) or else the newest unfinished sub-agent not yet taken by another sidechain.
    fn sidechain(&mut self, v: &serde_json::Value) {
        if v["type"] != "assistant" { return; }
        let agent = v["agentId"].as_str().unwrap_or("").to_string();
        let owner = match self.agents.get(&agent).or_else(|| self.sidechains.get(&agent)) {
            Some(call) => call.clone(),
            None => {
                let taken: std::collections::HashSet<&String> = self.sidechains.values().collect();
                let Some(call) = self.out.iter().rev()
                    .find(|m| m.role == "subagent" && !m.answered && m.id.as_ref().is_some_and(|i| !taken.contains(i)))
                    .and_then(|m| m.id.clone()) else { return };
                self.sidechains.insert(agent, call.clone());
                call
            }
        };
        let cwd = v["cwd"].as_str();
        let lines: Vec<String> = v["message"]["content"].as_array().into_iter().flatten().filter(|b| b["type"] == "tool_use")
            .map(|b| tool_line(b["name"].as_str().unwrap_or("tool"), &b["input"], cwd)).collect();
        let Some(t) = self.sub_turn(&owner) else { return };
        t.options.extend(lines);
        if t.options.len() > SUB_LINES { t.options.drain(..t.options.len() - SUB_LINES); }
    }

    fn claude_user(&mut self, v: &serde_json::Value) {
        let content = &v["message"]["content"];
        // Answers to questions come back as tool results, whatever else the entry is.
        for b in content.as_array().into_iter().flatten().filter(|b| b["type"] == "tool_result") {
            let Some(id) = b["tool_use_id"].as_str() else { continue };
            if self.sub_turn(id).is_some() { self.sub_result(id, b, &v["toolUseResult"]); continue; }
            self.answer(id, &result_text(&b["content"]), &v["toolUseResult"], b["is_error"].as_bool() == Some(true));
            // Pictures a tool returned (Read on a PNG, a screenshot) go with its call.
            let pics: Vec<ChatImage> = b["content"].as_array().into_iter().flatten().filter_map(claude_image).collect();
            self.attach(id, pics);
        }
        let texts: Vec<&str> = content.as_str().into_iter()
            .chain(content.as_array().into_iter().flatten().filter(|b| b["type"] == "text").filter_map(|b| b["text"].as_str()))
            .collect();
        // A background sub-agent's end comes back as a notification in a user entry.
        for t in &texts { if t.contains("<task-notification>") { self.notification(t); } }
        // "[Image: source: /path]": where a pasted picture was saved. The turn before shows it when its own copy is missing.
        for t in &texts {
            let Some(p) = t.trim().strip_prefix("[Image: source:").and_then(|r| r.strip_suffix(']')) else { continue };
            let Some(u) = self.out.iter_mut().rev().find(|m| m.role == "user") else { continue };
            let marks = u.text.matches("[Image #").count().min(MAX_IMAGES);
            if u.images.len() < marks { u.images.extend(image_file(Path::new(p.trim()))); }
        }
        if v["isMeta"].as_bool() == Some(true) || v["isCompactSummary"].as_bool() == Some(true) { return; }
        let mut parts: Vec<String> = vec![];
        let mut keep = |t: &str| {
            let t = t.trim();
            // Slash commands and the harness's own notes come wrapped in tags; the person's words don't.
            if !t.is_empty() && !t.starts_with('<') && !t.starts_with("[Request interrupted") && !t.starts_with("[Image: source:") { parts.push(t.to_string()); }
        };
        if let Some(s) = content.as_str() { keep(s); }
        let mut images = 0;
        let mut pics = vec![];
        for b in content.as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("text") => keep(b["text"].as_str().unwrap_or("")),
                Some("image") => {
                    images += 1;
                    if pics.len() < MAX_IMAGES { pics.extend(claude_image(b)); }
                }
                _ => {}
            }
        }
        if images > 0 { parts.push(vec!["[image]"; images].join(" ")); }
        if parts.is_empty() { return; }
        self.streaming = None;
        let mut m = ChatMsg::new("user", parts.join("\n\n"));
        m.images = pics;
        m.id = v["uuid"].as_str().map(|u| format!("u:{u}"));
        let dedupe = m.id.is_none();
        self.push_turn(m, dedupe);
    }

    /// The result of a Task/Agent call: the sub-agent's report, or (background agents) only that it started.
    fn sub_result(&mut self, id: &str, b: &serde_json::Value, extra: &serde_json::Value) {
        if let Some(agent) = extra["agentId"].as_str() { self.agents.insert(agent.to_string(), id.to_string()); }
        let raw = result_text(&b["content"]);
        let started = extra["status"] == "async_launched" || raw.trim_start().starts_with("Async agent launched");
        if started && b["is_error"].as_bool() != Some(true) { return; }
        let report = result_text(&extra["content"]);
        let text = if report.trim().is_empty() { handback(&raw) } else { report.trim().to_string() };
        let Some(t) = self.sub_turn(id) else { return };
        t.answered = true;
        t.answer = Some(text).filter(|s| !s.is_empty());
    }

    /// `<task-notification>`s: a background sub-agent stopped (completed, failed, killed), with its result.
    fn notification(&mut self, text: &str) {
        for block in text.split("<task-notification>").skip(1) {
            let block = block.split("</task-notification>").next().unwrap_or(block);
            let call = tag(block, "tool-use-id").map(str::to_string)
                .or_else(|| tag(block, "task-id").and_then(|a| self.agents.get(a).cloned()));
            let Some(call) = call else { continue };
            let status = tag(block, "status").unwrap_or("completed").to_string();
            let result = tag(block, "result").map(|r| r.trim().to_string()).filter(|r| !r.is_empty());
            let Some(t) = self.sub_turn(&call) else { continue };
            if status == "running" { continue; }
            t.answered = true;
            if result.is_some() { t.answer = result; }
        }
    }

    fn claude_assistant(&mut self, v: &serde_json::Value) {
        // One reply streams as several lines sharing `message.id`; they make one turn (and one thinking turn).
        let msg_id = v["message"]["id"].as_str().unwrap_or("").to_string();
        if msg_id.is_empty() || self.streaming.as_ref().is_none_or(|s| s.id != msg_id) {
            self.streaming = Some(Streaming { id: msg_id.clone(), text: None, thinking: None });
        }
        let cwd = v["cwd"].as_str();
        for b in v["message"]["content"].as_array().into_iter().flatten() {
            match b["type"].as_str() {
                Some("thinking") => {
                    // Thinking is often logged empty (only its signature): nothing to show then.
                    let Some(t) = b["thinking"].as_str().map(str::trim).filter(|t| !t.is_empty()) else { continue };
                    // More thinking before the message's text goes on the same turn.
                    let at = self.streaming.as_ref().filter(|s| s.text.is_none()).and_then(|s| s.thinking)
                        .filter(|&i| self.out.get(i).is_some_and(|m| m.role == "thinking"));
                    match at {
                        Some(i) => { let m = &mut self.out[i]; m.text = cap(&format!("{}\n\n{t}", m.text), MAX_THINKING); }
                        None => {
                            let mut turn = ChatMsg::new("thinking", cap(t, MAX_THINKING));
                            if !msg_id.is_empty() { turn.id = Some(format!("k:{msg_id}")); }
                            let idx = self.push_at(turn);
                            if let Some(s) = self.streaming.as_mut() { s.thinking = Some(idx); }
                        }
                    }
                }
                Some("text") => {
                    let Some(t) = b["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) else { continue };
                    let at = self.streaming.as_ref().and_then(|s| s.text).filter(|&i| self.out.get(i).is_some_and(|m| m.role == "assistant"));
                    match at {
                        Some(i) => { let m = &mut self.out[i]; m.text.push_str("\n\n"); m.text.push_str(t); }
                        None => {
                            let mut turn = ChatMsg::new("assistant", t);
                            if !msg_id.is_empty() { turn.id = Some(format!("a:{msg_id}")); }
                            let idx = self.push_at(turn);
                            if let Some(s) = self.streaming.as_mut() { s.text = Some(idx); }
                        }
                    }
                }
                Some("tool_use") => {
                    let name = b["name"].as_str().unwrap_or("tool");
                    let input = &b["input"];
                    let id = b["id"].as_str().map(String::from);
                    if name == "AskUserQuestion" {
                        for q in input["questions"].as_array().into_iter().flatten() {
                            let options = q["options"].as_array().into_iter().flatten().filter_map(|o| o["label"].as_str().map(String::from)).collect();
                            self.out.push(ChatMsg { role: "question".into(), text: q["question"].as_str().unwrap_or("").to_string(), options, id: id.clone(), answered: false, answer: None, images: vec![] });
                        }
                    } else if name == "Task" || name == "Agent" {
                        let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty());
                        let what = s("description").map(str::to_string)
                            .or_else(|| s("prompt").and_then(|p| p.lines().map(str::trim).find(|l| !l.is_empty())).map(|l| one_line(l, 120)))
                            .unwrap_or_else(|| name.to_string());
                        let mut t = ChatMsg::new("subagent", what);
                        t.id = id;
                        self.out.push(t);
                    } else {
                        let mut t = ChatMsg::new("tool", tool_line(name, input, cwd));
                        t.id = id;
                        self.out.push(t);
                    }
                }
                _ => {}
            }
        }
    }

    fn codex(&mut self, v: &serde_json::Value) {
        if let Some((id, pics)) = codex_output_images(v) { self.attach(&id, pics); }
        if v["type"] != "response_item" { return; }
        let p = &v["payload"];
        match p["type"].as_str().unwrap_or("") {
            // The spawn's output gives the agent's full path ("/root/task").
            "function_call_output" => {
                let Some(call) = p["call_id"].as_str() else { return };
                let Some(i) = self.spawned.iter().position(|(_, c)| c == call) else { return };
                let out = p["output"].as_str().and_then(|o| serde_json::from_str::<serde_json::Value>(o).ok()).unwrap_or_default();
                if let Some(path) = out["task_name"].as_str() { self.spawned[i].0 = path.to_string(); }
                return;
            }
            // What a sub-agent sends back; its FINAL_ANSWER ends it.
            "agent_message" => {
                let Some(call) = p["author"].as_str().and_then(|a| self.spawned_call(a)) else { return };
                let texts: Vec<&str> = p["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect();
                let all = texts.join("");
                if !all.starts_with("Message Type: FINAL_ANSWER") { return; }
                let payload = all.split_once("Payload:").map(|(_, r)| r.trim().to_string()).filter(|r| !r.is_empty());
                if let Some(t) = self.sub_turn(&call) { t.answered = true; t.answer = payload; }
                return;
            }
            _ => {}
        }
        let stamp = v["timestamp"].as_str().map(String::from);
        for mut t in codex_turn(v) {
            if t.id.is_none() { if let Some(s) = &stamp { t.id = Some(format!("{}:{s}", &t.role[..1])); } }
            match t.role.as_str() {
                "subagent" => {
                    if let Some(id) = &t.id {
                        let args = p["arguments"].as_str().and_then(|a| serde_json::from_str::<serde_json::Value>(a).ok()).unwrap_or_default();
                        let name = args["task_name"].as_str().unwrap_or(&t.text).to_string();
                        self.spawned.push((name, id.clone()));
                    }
                    self.out.push(t);
                }
                // Reasoning items in a row read as one thinking turn.
                "thinking" if self.out.last().is_some_and(|l| l.role == "thinking") => {
                    let l = self.out.last_mut().unwrap();
                    l.text = cap(&format!("{}\n\n{}", l.text, t.text), MAX_THINKING);
                }
                _ => self.push(t),
            }
        }
    }

    /// The spawn call of the Codex agent at `path` ("/root/task", or a bare task name).
    fn spawned_call(&self, path: &str) -> Option<String> {
        let last = path.rsplit('/').next().unwrap_or(path);
        self.spawned.iter().rev().find(|(n, _)| n == path || (!n.contains('/') && n == last)).map(|(_, c)| c.clone())
    }

    /// Pictures from the result of tool call `id`, added to that call's turn (up to `MAX_IMAGES`).
    fn attach(&mut self, id: &str, pics: Vec<ChatImage>) {
        if pics.is_empty() { return; }
        let Some(t) = self.out.iter_mut().rev().find(|m| m.role == "tool" && m.id.as_deref() == Some(id)) else { return };
        let room = MAX_IMAGES.saturating_sub(t.images.len());
        t.images.extend(pics.into_iter().take(room));
    }

    /// A tool result for `id`: when it answers questions, they are marked with what was picked.
    fn answer(&mut self, id: &str, text: &str, extra: &serde_json::Value, error: bool) {
        for q in self.out.iter_mut().filter(|m| m.role == "question" && m.id.as_deref() == Some(id)) {
            q.answered = true;
            q.answer = pick_answer(&q.text, &q.options, text, extra, error);
        }
    }
}

/// The text inside `<name>…</name>` in `s`.
fn tag<'a>(s: &'a str, name: &str) -> Option<&'a str> {
    let open = format!("<{name}>");
    let i = s.find(&open)? + open.len();
    let j = s[i..].find(&format!("</{name}>"))?;
    Some(&s[i..i + j])
}

/// A sub-agent's report as its Task result gives it: the harness's frame ("[Subagent hand-back] … The report
/// follows:", every line indented) and trailer (`agentId: …`, `<usage>…</usage>`) taken off.
fn handback(raw: &str) -> String {
    let mut body = raw;
    let framed = raw.trim_start().starts_with("[Subagent hand-back]");
    if framed { if let Some((_, r)) = raw.split_once("The report follows:") { body = r.strip_prefix('\n').unwrap_or(r); } }
    if let Some(i) = body.rfind("<usage>") { body = &body[..i]; }
    let mut lines: Vec<&str> = body.lines().map(|l| if framed { l.strip_prefix("  ").unwrap_or(l) } else { l }).collect();
    while lines.last().is_some_and(|l| l.trim().is_empty() || l.starts_with("agentId:")) { lines.pop(); }
    lines.join("\n").trim().to_string()
}

/// `s` cut at `max` characters (with "…").
fn cap(s: &str, max: usize) -> String {
    if s.chars().count() <= max { return s.to_string(); }
    let mut t: String = s.chars().take(max - 1).collect();
    t.push('…');
    t
}

/// A picture file on disk (≤ `MAX_IMAGE_BYTES`, typed by its extension).
fn image_file(path: &Path) -> Option<ChatImage> {
    let ext = path.extension()?.to_str()?.to_ascii_lowercase();
    let media_type = match ext.as_str() {
        "png" => "image/png", "jpg" | "jpeg" => "image/jpeg", "gif" => "image/gif", "webp" => "image/webp",
        "bmp" => "image/bmp", "tif" | "tiff" => "image/tiff", "heic" => "image/heic",
        _ => return None,
    };
    if !path.is_absolute() || path.metadata().ok()?.len() > MAX_IMAGE_BYTES as u64 { return None; }
    let data = std::fs::read(path).ok()?;
    (data.len() <= MAX_IMAGE_BYTES).then(|| ChatImage { media_type: media_type.to_string(), data })
}

/// At most this many pictures are kept per turn, each at most `MAX_IMAGE_BYTES` decoded; the rest are left out.
const MAX_IMAGES: usize = 8;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

/// Base64 bytes of a picture, decoded: standard alphabet, padding optional. None when it is too big or broken.
fn decode_image(media_type: &str, data: &str) -> Option<ChatImage> {
    use base64::Engine as _;
    const ENGINE: base64::engine::GeneralPurpose = base64::engine::GeneralPurpose::new(
        &base64::alphabet::STANDARD,
        base64::engine::GeneralPurposeConfig::new().with_decode_padding_mode(base64::engine::DecodePaddingMode::Indifferent),
    );
    let media_type = media_type.trim();
    if !media_type.starts_with("image/") { return None; }
    let data = data.trim();
    // Checked before decoding, so an oversized picture costs nothing.
    if data.is_empty() || data.len() / 4 * 3 > MAX_IMAGE_BYTES { return None; }
    let bytes = ENGINE.decode(data).ok()?;
    (bytes.len() <= MAX_IMAGE_BYTES).then(|| ChatImage { media_type: media_type.to_string(), data: bytes })
}

/// A Claude `{"type":"image","source":{"type":"base64","media_type":…,"data":…}}` block as a picture.
fn claude_image(b: &serde_json::Value) -> Option<ChatImage> {
    if b["type"] != "image" || b["source"]["type"] != "base64" { return None; }
    decode_image(b["source"]["media_type"].as_str()?, b["source"]["data"].as_str()?)
}

/// A Codex `{"type":"input_image","image_url":"data:image/png;base64,…"}` item as a picture (data URLs only).
fn codex_image(c: &serde_json::Value) -> Option<ChatImage> {
    if c["type"] != "input_image" { return None; }
    let url = c["image_url"].as_str().or_else(|| c["image_url"]["url"].as_str())?;
    let (head, data) = url.strip_prefix("data:")?.split_once(',')?;
    let media_type = head.strip_suffix(";base64")?;
    decode_image(media_type, data)
}

/// A tool result's text, whether it is a string or a list of blocks.
fn result_text(content: &serde_json::Value) -> String {
    if let Some(s) = content.as_str() { return s.to_string(); }
    content.as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).collect::<Vec<_>>().join("\n")
}

/// What was picked for `question`, best effort: the structured answers, then `"question"="label"`
/// in the result text, then any option named in it, then the result's first line.
fn pick_answer(question: &str, options: &[String], text: &str, extra: &serde_json::Value, error: bool) -> Option<String> {
    let clean = |s: &str| Some(s.trim().to_string()).filter(|s| !s.is_empty());
    if let Some(a) = extra["answers"][question].as_str() { return clean(a); }
    if let Ok(j) = serde_json::from_str::<serde_json::Value>(text.trim()) {
        if let Some(a) = j["answers"][question].as_str() { return clean(a); }
    }
    let mut by_length: Vec<&String> = options.iter().collect();
    by_length.sort_by_key(|o| std::cmp::Reverse(o.len()));
    let key = format!("\"{question}\"=\"");
    if let Some(i) = text.find(&key) {
        let rest = &text[i + key.len()..];
        if let Some(o) = by_length.iter().find(|o| rest.starts_with(o.as_str())) { return Some(o.to_string()); }
        if let Some(end) = rest.find('"') { return clean(&rest[..end]); }
    }
    if let Some(o) = by_length.iter().find(|o| !o.is_empty() && text.contains(o.as_str())) { return Some(o.to_string()); }
    if error { return None; }
    text.lines().map(str::trim).find(|l| !l.is_empty()).map(|l| one_line(l, 120))
}

/// Whitespace folded to single spaces, cut at `max` characters.
fn one_line(s: &str, max: usize) -> String {
    let s = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.chars().count() <= max { return s; }
    let mut t: String = s.chars().take(max - 1).collect();
    t.push('…');
    t
}

/// A path as short as still says which file: relative to the session's folder, else its last three parts.
fn short_path(p: &str, cwd: Option<&str>) -> String {
    if let Some(rel) = cwd.and_then(|c| p.strip_prefix(c.trim_end_matches(['/', '\\']))).and_then(|r| r.strip_prefix(['/', '\\'])) {
        if !rel.is_empty() { return rel.to_string(); }
    }
    let parts: Vec<&str> = p.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
    parts[parts.len().saturating_sub(3)..].join("/")
}

/// A tool call as one short line: "Read src/main.rs", "Bash: cargo check", "Agent: Find the row".
fn tool_line(name: &str, input: &serde_json::Value, cwd: Option<&str>) -> String {
    let s = |k: &str| input[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let path = |k: &str| s(k).map(|p| short_path(&p, cwd));
    let first_line = |t: String| t.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("").to_string();
    let line = match name {
        "Bash" => s("command").map(first_line).or_else(|| s("description")).map(|c| format!("Bash: {c}")),
        "Read" | "Edit" | "MultiEdit" | "Write" => path("file_path").map(|p| format!("{name} {p}")),
        "NotebookEdit" | "NotebookRead" => path("notebook_path").map(|p| format!("{name} {p}")),
        "Grep" => s("pattern").map(|q| match path("path") { Some(p) => format!("Grep \"{q}\" in {p}"), None => format!("Grep \"{q}\"") }),
        "Glob" => s("pattern").map(|q| match path("path") { Some(p) => format!("Glob {q} in {p}"), None => format!("Glob {q}") }),
        "WebFetch" => s("url").map(|u| format!("WebFetch {u}")),
        "WebSearch" => s("query").map(|q| format!("WebSearch: {q}")),
        "Agent" | "Task" => s("description").or_else(|| s("prompt").map(first_line)).map(|d| format!("{name}: {d}")),
        "Skill" => s("skill").map(|k| format!("Skill {k}")),
        "TodoWrite" => input["todos"].as_array().map(|todos| {
            let done = todos.iter().filter(|t| t["status"] == "completed").count();
            match todos.iter().find(|t| t["status"] == "in_progress") {
                Some(t) => format!("TodoWrite: {} ({done}/{})", t["activeForm"].as_str().or(t["content"].as_str()).unwrap_or(""), todos.len()),
                None => format!("TodoWrite: {done}/{} done", todos.len()),
            }
        }),
        // MCP tools: mcp__server__tool reads as "server · tool".
        n if n.starts_with("mcp__") => { let mut it = n.trim_start_matches("mcp__").splitn(2, "__"); let server = it.next().unwrap_or(""); Some(match it.next() { Some(t) => format!("{server} · {t}"), None => server.to_string() }) }
        _ => None,
    };
    one_line(&line.unwrap_or_else(|| name.to_string()), 120)
}

/// One Codex rollout entry as turns. Only `response_item`s count: the `event_msg` copies would show twice.
fn codex_turn(v: &serde_json::Value) -> Vec<ChatMsg> {
    if v["type"] != "response_item" { return vec![]; }
    let p = &v["payload"];
    let call_id = || p["call_id"].as_str().map(String::from);
    match p["type"].as_str().unwrap_or("") {
        "message" => {
            let role = p["role"].as_str().unwrap_or("");
            if role != "user" && role != "assistant" { return vec![]; }
            let mut parts: Vec<String> = vec![];
            let mut images = 0;
            let mut pics = vec![];
            for c in p["content"].as_array().into_iter().flatten() {
                if c["type"] == "input_image" {
                    images += 1;
                    if pics.len() < MAX_IMAGES { pics.extend(codex_image(c)); }
                    continue;
                }
                let Some(t) = c["text"].as_str().map(str::trim).filter(|t| !t.is_empty()) else { continue };
                // The harness's context (environment, AGENTS.md, instructions) rides along as user messages.
                if role == "user" && (t.starts_with('<') || t.starts_with("# AGENTS.md instructions")) { continue; }
                parts.push(t.to_string());
            }
            if images > 0 { parts.push(vec!["[image]"; images].join(" ")); }
            if parts.is_empty() { return vec![]; }
            let mut m = ChatMsg::new(role, parts.join("\n\n"));
            m.images = pics;
            vec![m]
        }
        "reasoning" => {
            // The summary when there is one; the raw reasoning text otherwise (often only encrypted: nothing then).
            let mut parts: Vec<&str> = p["summary"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).map(str::trim).filter(|t| !t.is_empty()).collect();
            if parts.is_empty() {
                parts = p["content"].as_array().into_iter().flatten().filter_map(|c| c["text"].as_str()).map(str::trim).filter(|t| !t.is_empty()).collect();
            }
            if parts.is_empty() { return vec![]; }
            vec![ChatMsg::new("thinking", cap(&parts.join("\n\n"), MAX_THINKING))]
        }
        "function_call" => {
            let name = p["name"].as_str().unwrap_or("tool");
            let args = p["arguments"].as_str().and_then(|a| serde_json::from_str::<serde_json::Value>(a).ok()).unwrap_or_default();
            if name == "spawn_agent" {
                // The task's message is usually encrypted in the rollout; its name says what it is for.
                let task = args["task_name"].as_str().map(|n| n.trim().replace(['_', '-'], " ")).filter(|n| !n.is_empty());
                let plain = args["message"].as_str().and_then(|m| m.lines().map(str::trim).find(|l| !l.is_empty())).filter(|l| l.contains(' ')).map(|l| one_line(l, 120));
                let mut t = ChatMsg::new("subagent", task.or(plain).unwrap_or_else(|| "Sub-agent".to_string()));
                t.id = call_id();
                return vec![t];
            }
            let mut t = ChatMsg::new("tool", codex_tool_line(name, &args));
            t.id = call_id();
            vec![t]
        }
        "custom_tool_call" => {
            let name = p["name"].as_str().unwrap_or("tool");
            let input = p["input"].as_str().unwrap_or("");
            // Codex's `exec` is JavaScript around shell commands; the first command says what it does.
            let line = match js_cmd(input) {
                Some(cmd) => format!("Bash: {cmd}"),
                None => match input.lines().map(str::trim).find(|l| !l.is_empty()) { Some(l) => format!("{name}: {l}"), None => name.to_string() },
            };
            let mut t = ChatMsg::new("tool", one_line(&line, 120));
            t.id = call_id();
            vec![t]
        }
        "local_shell_call" => {
            let cmd = command_text(&p["action"]["command"]);
            let mut t = ChatMsg::new("tool", one_line(&format!("Bash: {cmd}"), 120));
            t.id = call_id();
            vec![t]
        }
        _ => vec![],
    }
}

/// Pictures in a Codex tool output (`function_call_output` / `custom_tool_call_output` whose output is a list
/// of items, e.g. a screenshot), with the call id they belong to.
fn codex_output_images(v: &serde_json::Value) -> Option<(String, Vec<ChatImage>)> {
    if v["type"] != "response_item" { return None; }
    let p = &v["payload"];
    if p["type"] != "function_call_output" && p["type"] != "custom_tool_call_output" { return None; }
    let id = p["call_id"].as_str()?;
    let items = p["output"].as_array().or_else(|| p["output"]["content"].as_array())?;
    let pics: Vec<ChatImage> = items.iter().filter(|c| c["type"] == "input_image").take(MAX_IMAGES).filter_map(codex_image).collect();
    (!pics.is_empty()).then(|| (id.to_string(), pics))
}

/// The first `cmd:"…"` (or `cmd: '…'`) in a Codex `exec` script, unescaped, its first line.
fn js_cmd(src: &str) -> Option<String> {
    let i = src.find("cmd:")?;
    let rest = src[i + 4..].trim_start();
    let quote = rest.chars().next().filter(|c| matches!(c, '"' | '\'' | '`'))?;
    let mut out = String::new();
    let mut chars = rest[1..].chars();
    while let Some(c) = chars.next() {
        match c {
            '\\' => match chars.next() { Some('n') => out.push('\n'), Some(e) => out.push(e), None => break },
            c if c == quote => break,
            c => out.push(c),
        }
    }
    out.lines().map(str::trim).find(|l| !l.is_empty()).map(str::to_string)
}

/// A command given as a string or as an argv list (`["bash", "-lc", "cargo check"]` reads as the script).
fn command_text(c: &serde_json::Value) -> String {
    if let Some(s) = c.as_str() { return s.to_string(); }
    let argv: Vec<&str> = c.as_array().into_iter().flatten().filter_map(|a| a.as_str()).collect();
    match argv.as_slice() {
        [sh, flag, script] if (sh.ends_with("sh")) && flag.starts_with('-') => script.to_string(),
        _ => argv.join(" "),
    }
}

fn codex_tool_line(name: &str, args: &serde_json::Value) -> String {
    let s = |k: &str| args[k].as_str().map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
    let line = match name {
        "shell" | "exec_command" | "container.exec" => {
            let c = if args["command"].is_null() { args["cmd"].clone() } else { args["command"].clone() };
            let cmd = command_text(&c);
            (!cmd.trim().is_empty()).then(|| format!("Bash: {}", cmd.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("")))
        }
        "apply_patch" => Some("Edit (patch)".to_string()),
        _ => s("path").or_else(|| s("file_path")).or_else(|| s("query")).or_else(|| s("url")).map(|d| format!("{name} {d}")),
    };
    one_line(&line.unwrap_or_else(|| name.to_string()), 120)
}

#[cfg(test)]
mod chat_tests {
    use super::*;
    use serde_json::json;

    fn claude(lines: &[serde_json::Value]) -> Vec<ChatMsg> {
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        turns_of(text.iter().map(String::as_str), false, 100)
    }

    fn roles(t: &[ChatMsg]) -> Vec<&str> { t.iter().map(|m| m.role.as_str()).collect() }

    #[test]
    fn claude_lines_become_turns() {
        let t = claude(&[
            json!({"type": "user", "message": {"role": "user", "content": "fix the bug"}}),
            json!({"type": "user", "isMeta": true, "message": {"role": "user", "content": "<system-reminder>x</system-reminder>"}}),
            json!({"type": "user", "message": {"role": "user", "content": "<command-message>init</command-message>"}}),
            json!({"type": "summary", "summary": "x"}),
            json!({"type": "system", "subtype": "stop_hook_summary"}),
            json!({"type": "assistant", "cwd": "/a/b", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "hmm"}, {"type": "text", "text": "On it."}, {"type": "text", "text": "  "},
                {"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/a/b/src/main.rs"}},
                {"type": "tool_use", "id": "q1", "name": "AskUserQuestion", "input": {"questions": [{"question": "Which?", "options": [{"label": "A"}, {"label": "B"}]}]}}]}}),
        ]);
        assert_eq!(roles(&t), ["user", "thinking", "assistant", "tool", "question"]);
        assert_eq!(t[1].text, "hmm");
        assert_eq!(t[3].text, "Read src/main.rs");
        assert_eq!(t[3].id.as_deref(), Some("t1"));
        assert_eq!(t[4].options, ["A", "B"]);
        assert!(!t[4].answered);
    }

    #[test]
    fn sidechains_stay_out() {
        let t = claude(&[
            json!({"type": "user", "message": {"content": "go"}}),
            json!({"type": "user", "isSidechain": true, "message": {"content": "sub-agent prompt"}}),
            json!({"type": "assistant", "isSidechain": true, "message": {"id": "s1", "content": [{"type": "text", "text": "sub-agent reply"}]}}),
            json!({"type": "assistant", "isSidechain": false, "message": {"id": "m1", "content": [{"type": "text", "text": "done"}]}}),
        ]);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["go", "done"]);
    }

    #[test]
    fn answered_questions_carry_the_pick() {
        let ask = json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "q1", "name": "AskUserQuestion",
            "input": {"questions": [{"question": "Ship it?", "options": [{"label": "Yes, now"}, {"label": "Later"}]}]}}]}});
        // Claude Code's wording, without the structured copy.
        let t = claude(&[ask.clone(), json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "q1",
            "content": "The user answered: \"Ship it?\"=\"Later\". Read the answers carefully."}]}})]);
        assert_eq!(roles(&t), ["question"]);
        assert!(t[0].answered);
        assert_eq!(t[0].answer.as_deref(), Some("Later"));
        // The structured copy wins.
        let t = claude(&[ask.clone(), json!({"type": "user", "toolUseResult": {"answers": {"Ship it?": "Yes, now"}},
            "message": {"content": [{"type": "tool_result", "tool_use_id": "q1", "content": "whatever"}]}})]);
        assert_eq!(t[0].answer.as_deref(), Some("Yes, now"));
        // JSON in the result.
        let t = claude(&[ask.clone(), json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "q1",
            "content": [{"type": "text", "text": "{\"answers\": {\"Ship it?\": \"Later\"}}"}]}]}})]);
        assert_eq!(t[0].answer.as_deref(), Some("Later"));
        // Typed a reply instead.
        let t = claude(&[ask, json!({"type": "user", "message": {"content": "do something else"}})]);
        assert_eq!(roles(&t), ["question", "user"]);
        assert!(t[0].answered);
        assert_eq!(t[0].answer, None);
    }

    #[test]
    fn images_show_as_placeholders() {
        let t = claude(&[
            json!({"type": "user", "message": {"content": [{"type": "image", "source": {"type": "base64", "data": "xx"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "text", "text": "look"}, {"type": "image", "source": {}}]}}),
        ]);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["[image]", "look\n\n[image]"]);
    }

    /// A 1x1 PNG (70 bytes decoded).
    const PNG: &str = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

    #[test]
    fn a_message_typed_while_the_agent_works_is_a_user_turn_with_its_picture() {
        let png = PNG;
        let out = claude(&[
            json!({"type": "user", "uuid": "u1", "message": {"content": "start"}}),
            json!({"type": "attachment", "uuid": "q1", "attachment": {"type": "queued_command", "origin": {"kind": "human"}, "humanTurn": true,
                "prompt": [{"type": "text", "text": "[Image #2] this overlaps"}, {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": png}}]}}),
        ]);
        let last = out.last().unwrap();
        assert_eq!((last.role.as_str(), last.text.as_str(), last.images.len()), ("user", "[Image #2] this overlaps", 1));
    }

    #[test]
    fn claude_images_are_kept() {
        let img = |data: &str| json!({"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": data}});
        let t = claude(&[json!({"type": "user", "message": {"content": [
            {"type": "text", "text": "[Image #1] [Image #2] too tall"}, img(PNG), img(PNG.trim_end_matches('=')), img("!!not base64!!"),
        ]}})]);
        assert_eq!(roles(&t), ["user"]);
        assert!(t[0].text.contains("[Image #1] [Image #2] too tall"));
        assert_eq!(t[0].images.len(), 2);
        assert!(t[0].images.iter().all(|i| i.media_type == "image/png" && i.data.len() == 70 && i.data.starts_with(b"\x89PNG")));
        // At most MAX_IMAGES per turn.
        let many: Vec<serde_json::Value> = (0..12).map(|_| img(PNG)).collect();
        let t = claude(&[json!({"type": "user", "message": {"content": many}})]);
        assert_eq!(t[0].images.len(), MAX_IMAGES);
    }

    #[test]
    fn claude_tool_result_images_go_with_the_call() {
        let t = claude(&[
            json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Read", "input": {"file_path": "/a/shot.png"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": [
                {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG}}]}]}}),
        ]);
        assert_eq!(roles(&t), ["tool"]);
        assert_eq!(t[0].images.len(), 1);
        assert_eq!(t[0].images[0].data.len(), 70);
    }

    #[test]
    fn codex_images_are_kept() {
        let url = format!("data:image/png;base64,{PNG}");
        let lines = [
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [
                {"type": "input_text", "text": "<image name=[Image #1] path=\"/tmp/a.png\">"}, {"type": "input_image", "image_url": url, "detail": "high"},
                {"type": "input_text", "text": "</image>"}, {"type": "input_text", "text": "[Image #1] too tall"}]}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "exec", "call_id": "c1", "input": "x"}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "c1", "output": [
                {"type": "input_text", "text": "Script completed"}, {"type": "input_image", "image_url": url}]}}),
        ];
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        let t = turns_of(text.iter().map(String::as_str), true, 100);
        assert_eq!(roles(&t), ["user", "tool"]);
        assert!(t[0].text.contains("[Image #1] too tall"));
        assert_eq!(t[0].images.len(), 1);
        assert_eq!(t[0].images[0].media_type, "image/png");
        assert_eq!(t[0].images[0].data.len(), 70);
        assert_eq!(t[1].images.len(), 1);
    }

    #[test]
    fn streamed_replies_are_one_turn() {
        let t = claude(&[
            json!({"type": "user", "uuid": "u1", "message": {"content": "hi"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": ""}]}}),
            json!({"type": "assistant", "uuid": "a2", "message": {"id": "m1", "content": [{"type": "text", "text": "Part one."}]}}),
            json!({"type": "assistant", "uuid": "a3", "message": {"id": "m1", "content": [{"type": "text", "text": "Part two."}]}}),
            json!({"type": "assistant", "uuid": "a3", "message": {"id": "m1", "content": [{"type": "text", "text": "Part two."}]}}),
            json!({"type": "assistant", "uuid": "a4", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Bash", "input": {"command": "cargo check\ncargo test", "description": "Check"}}]}}),
            json!({"type": "assistant", "uuid": "a5", "message": {"id": "m2", "content": [{"type": "text", "text": "Next."}]}}),
        ]);
        assert_eq!(roles(&t), ["user", "assistant", "tool", "assistant"]);
        assert_eq!(t[1].text, "Part one.\n\nPart two.");
        assert_eq!(t[2].text, "Bash: cargo check");
        assert_eq!(t[3].text, "Next.");
    }

    #[test]
    fn tool_results_are_not_user_turns() {
        let t = claude(&[
            json!({"type": "assistant", "message": {"id": "m1", "content": [{"type": "tool_use", "id": "t1", "name": "Grep", "input": {"pattern": "fn main"}}]}}),
            json!({"type": "user", "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": "src/main.rs:1"}]}}),
        ]);
        assert_eq!(roles(&t), ["tool"]);
        assert_eq!(t[0].text, "Grep \"fn main\"");
    }

    #[test]
    fn tool_lines_stay_short() {
        let none = None;
        assert_eq!(tool_line("Agent", &json!({"description": "Find the row", "prompt": "long"}), none), "Agent: Find the row");
        assert_eq!(tool_line("Glob", &json!({"pattern": "**/*.rs"}), none), "Glob **/*.rs");
        assert_eq!(tool_line("WebFetch", &json!({"url": "https://x.dev"}), none), "WebFetch https://x.dev");
        assert_eq!(tool_line("WebSearch", &json!({"query": "gpui"}), none), "WebSearch: gpui");
        assert_eq!(tool_line("Write", &json!({"file_path": "/u/p/src/ui/view.rs"}), Some("/u/p")), "Write src/ui/view.rs");
        assert_eq!(tool_line("Edit", &json!({"file_path": "/x/y/src/ui/view.rs"}), Some("/u/p")), "Edit src/ui/view.rs");
        assert_eq!(tool_line("TodoWrite", &json!({"todos": [{"status": "completed", "content": "a"}, {"status": "in_progress", "content": "b", "activeForm": "Doing b"}]}), none), "TodoWrite: Doing b (1/2)");
        assert_eq!(tool_line("mcp__sentry__search", &json!({}), none), "sentry · search");
        let long = tool_line("Bash", &json!({"command": "x".repeat(300)}), none);
        assert_eq!(long.chars().count(), 120);
    }

    #[test]
    fn keeps_the_last_turns() {
        let lines: Vec<String> = (0..10).map(|i| json!({"type": "user", "message": {"content": format!("m{i}")}}).to_string()).collect();
        let t = turns_of(lines.iter().map(String::as_str), false, 3);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["m7", "m8", "m9"]);
    }

    #[test]
    fn codex_rollouts_become_turns() {
        let lines = [
            json!({"type": "session_meta", "payload": {"id": "x"}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "developer", "content": [{"type": "input_text", "text": "You are Codex"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>x</environment_context>"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "fix login"}]}}),
            json!({"type": "event_msg", "payload": {"type": "user_message", "message": "fix login"}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": []}}),
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "shell", "call_id": "c1", "arguments": "{\"command\":[\"bash\",\"-lc\",\"cargo check\"]}"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "ok"}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call", "name": "exec", "call_id": "c2", "input": "\nconst r = await tools.exec_command({cmd: \"ls\"})"}}),
            json!({"type": "response_item", "payload": {"type": "custom_tool_call_output", "call_id": "c2", "output": []}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Fixed it."}]}}),
            json!({"type": "event_msg", "payload": {"type": "agent_message", "message": "Fixed it."}}),
        ];
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        let t = turns_of(text.iter().map(String::as_str), true, 100);
        assert_eq!(roles(&t), ["user", "tool", "tool", "assistant"]);
        assert_eq!(t[0].text, "fix login");
        assert_eq!(t[1].text, "Bash: cargo check");
        assert_eq!(t[1].id.as_deref(), Some("c1"));
        assert_eq!(t[2].text, "Bash: ls");
        assert_eq!(t[3].text, "Fixed it.");
    }
    #[test]
    fn thinking_comes_before_its_reply_once() {
        let t = claude(&[
            json!({"type": "user", "uuid": "u1", "message": {"content": "hi"}}),
            json!({"type": "assistant", "uuid": "a1", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "First, look."}]}}),
            json!({"type": "assistant", "uuid": "a2", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "Then decide."}]}}),
            // A resume writes a line again.
            json!({"type": "assistant", "uuid": "a2", "message": {"id": "m1", "content": [{"type": "thinking", "thinking": "Then decide."}]}}),
            json!({"type": "assistant", "uuid": "a3", "message": {"id": "m1", "content": [{"type": "text", "text": "Done."}]}}),
            json!({"type": "assistant", "uuid": "a4", "message": {"id": "m2", "content": [{"type": "thinking", "thinking": ""}, {"type": "thinking", "thinking": "x".repeat(5000)}, {"type": "text", "text": "More."}]}}),
        ]);
        assert_eq!(roles(&t), ["user", "thinking", "assistant", "thinking", "assistant"]);
        assert_eq!(t[1].text, "First, look.\n\nThen decide.");
        assert_eq!(t[2].text, "Done.");
        assert_eq!(t[3].text.chars().count(), MAX_THINKING);
        // Codex: reasoning summaries, consecutive items as one turn; encrypted-only ones show nothing.
        let lines = [
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "**Plan** read the file"}]}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [], "encrypted_content": "gAAA"}}),
            json!({"type": "response_item", "payload": {"type": "reasoning", "summary": [{"type": "summary_text", "text": "then fix"}]}}),
            json!({"type": "response_item", "payload": {"type": "message", "role": "assistant", "content": [{"type": "output_text", "text": "Fixed."}]}}),
        ];
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        let t = turns_of(text.iter().map(String::as_str), true, 100);
        assert_eq!(roles(&t), ["thinking", "assistant"]);
        assert_eq!(t[0].text, "**Plan** read the file\n\nthen fix");
    }

    fn task(id: &str, input: serde_json::Value) -> serde_json::Value {
        json!({"type": "assistant", "uuid": format!("a-{id}"), "message": {"id": format!("m-{id}"), "content": [{"type": "tool_use", "id": id, "name": "Agent", "input": input}]}})
    }

    #[test]
    fn subagents_in_the_log_are_one_turn() {
        // Older Claude Code: the sub-agent's records are sidechains in the same file; the result is framed.
        let t = claude(&[
            json!({"type": "user", "uuid": "u1", "message": {"content": "review it"}}),
            task("t1", json!({"description": "Review the diff", "prompt": "Look at it", "subagent_type": "general-purpose"})),
            json!({"type": "user", "uuid": "s1", "isSidechain": true, "agentId": "ag1", "message": {"content": "Look at it"}}),
            json!({"type": "assistant", "uuid": "s2", "isSidechain": true, "agentId": "ag1", "cwd": "/p", "message": {"id": "sm1", "content": [
                {"type": "text", "text": "reading"}, {"type": "tool_use", "id": "x1", "name": "Read", "input": {"file_path": "/p/src/x.rs"}}]}}),
            json!({"type": "assistant", "uuid": "s3", "isSidechain": true, "agentId": "ag1", "message": {"id": "sm2", "content": [
                {"type": "tool_use", "id": "x2", "name": "Bash", "input": {"command": "cargo test"}}]}}),
            json!({"type": "user", "uuid": "u2", "toolUseResult": {"status": "completed", "agentId": "ag1"}, "message": {"content": [{"type": "tool_result", "tool_use_id": "t1", "content": [{"type": "text", "text":
                "[Subagent hand-back] The text below is the final report. The report follows:\n  Found 2 issues.\n  \n  1. one\nagentId: ag1 (use SendMessage)\n<usage>tool_uses: 2</usage>"}]}]}}),
            json!({"type": "assistant", "uuid": "a9", "message": {"id": "m9", "content": [{"type": "text", "text": "It found two."}]}}),
        ]);
        assert_eq!(roles(&t), ["user", "subagent", "assistant"]);
        assert_eq!(t[1].text, "Review the diff");
        assert_eq!(t[1].id.as_deref(), Some("t1"));
        assert_eq!(t[1].options, ["Read src/x.rs", "Bash: cargo test"]);
        assert!(t[1].answered);
        assert_eq!(t[1].answer.as_deref(), Some("Found 2 issues.\n\n1. one"));
        // The structured report wins over the framed text; no description: the prompt's first line.
        let t = claude(&[
            task("t2", json!({"prompt": "\n  Find the bug\nmore"})),
            json!({"type": "user", "toolUseResult": {"status": "completed", "content": [{"type": "text", "text": "The bug is in x."}]},
                "message": {"content": [{"type": "tool_result", "tool_use_id": "t2", "content": "[Subagent hand-back] whatever"}]}}),
        ]);
        assert_eq!(t[0].text, "Find the bug");
        assert_eq!(t[0].answer.as_deref(), Some("The bug is in x."));
    }

    #[test]
    fn background_subagents_finish_by_notification() {
        let launched = json!({"type": "user", "uuid": "u2", "toolUseResult": {"isAsync": true, "status": "async_launched", "agentId": "ag7"},
            "message": {"content": [{"type": "tool_result", "tool_use_id": "t7", "content": [{"type": "text", "text": "Async agent launched successfully.\nagentId: ag7"}]}]}});
        let t = claude(&[task("t7", json!({"description": "Phone composer"})), launched.clone()]);
        assert_eq!(roles(&t), ["subagent"]);
        assert!(!t[0].answered);
        assert_eq!(t[0].answer, None);
        let t = claude(&[task("t7", json!({"description": "Phone composer"})), launched,
            json!({"type": "user", "uuid": "u3", "message": {"content": "<task-notification>\n<task-id>ag7</task-id>\n<tool-use-id>t7</tool-use-id>\n<status>completed</status>\n<summary>Agent finished</summary>\n<result>All 10 items are in.</result>\n</task-notification>"}}),
        ]);
        assert_eq!(roles(&t), ["subagent"]);
        assert!(t[0].answered);
        assert_eq!(t[0].answer.as_deref(), Some("All 10 items are in."));
        // Folded into a running turn: only a queued command says it.
        let t = claude(&[task("t8", json!({"description": "Audit"})),
            json!({"type": "attachment", "uuid": "x1", "attachment": {"type": "queued_command", "prompt": "<task-notification>\n<tool-use-id>t8</tool-use-id>\n<status>failed</status>\n</task-notification>"}}),
        ]);
        assert!(t[0].answered);
        assert_eq!(t[0].answer, None);
    }

    #[test]
    fn codex_spawned_agents_are_one_turn() {
        let lines = [
            json!({"type": "response_item", "payload": {"type": "function_call", "name": "spawn_agent", "call_id": "c1", "arguments": "{\"task_name\":\"terminal_quality\",\"message\":\"gAAAAABq5zBADqh4jzzu\"}"}}),
            json!({"type": "response_item", "payload": {"type": "function_call_output", "call_id": "c1", "output": "{\"task_name\":\"/root/terminal_quality\"}"}}),
            json!({"type": "response_item", "payload": {"type": "agent_message", "author": "/root/terminal_quality", "recipient": "/root", "content": [
                {"type": "input_text", "text": "Message Type: MESSAGE\nTask name: /root\nSender: /root/terminal_quality\nPayload:\n"}, {"type": "encrypted_content", "encrypted_content": "x"}]}}),
        ];
        let text: Vec<String> = lines.iter().map(|v| v.to_string()).collect();
        let t = turns_of(text.iter().map(String::as_str), true, 100);
        assert_eq!(roles(&t), ["subagent"]);
        assert_eq!(t[0].text, "terminal quality");
        assert!(!t[0].answered);
        let done = json!({"type": "response_item", "payload": {"type": "agent_message", "author": "/root/terminal_quality", "content": [
            {"type": "input_text", "text": "Message Type: FINAL_ANSWER\nTask name: /root\nSender: /root/terminal_quality\nPayload:\nAll fixed."}]}});
        let text: Vec<String> = lines.iter().chain([&done]).map(|v| v.to_string()).collect();
        let t = turns_of(text.iter().map(String::as_str), true, 100);
        assert!(t[0].answered);
        assert_eq!(t[0].answer.as_deref(), Some("All fixed."));
    }

    fn temp_dir() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("parcel-chat-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn append(path: &Path, text: &str) {
        use std::io::Write as _;
        std::fs::OpenOptions::new().create(true).append(true).open(path).unwrap().write_all(text.as_bytes()).unwrap();
    }

    fn user_line(text: &str) -> String { format!("{}\n", json!({"type": "user", "message": {"content": text}})) }

    #[test]
    fn subagent_logs_beside_the_session_are_read() {
        let dir = temp_dir();
        let log = dir.join("s1.jsonl");
        append(&log, &format!("{}\n", task("t1", json!({"description": "Study the UI"}))));
        let subs = dir.join("s1").join("subagents");
        std::fs::create_dir_all(&subs).unwrap();
        std::fs::write(subs.join("agent-ab12.meta.json"), r#"{"agentType":"general-purpose","description":"Study the UI","toolUseId":"t1"}"#).unwrap();
        let tool = |id: &str, name: &str, input: serde_json::Value| format!("{}\n", json!({"type": "assistant", "isSidechain": true, "agentId": "ab12", "cwd": "/p",
            "message": {"id": format!("m{id}"), "content": [{"type": "tool_use", "id": id, "name": name, "input": input}]}}));
        let sub = subs.join("agent-ab12.jsonl");
        append(&sub, &format!("{}\n", json!({"type": "user", "isSidechain": true, "agentId": "ab12", "message": {"content": "Study the UI"}})));
        append(&sub, &tool("x1", "Read", json!({"file_path": "/p/src/ui/chat_view.rs"})));
        let mut entry = None;
        let t = read_cached(&mut entry, "s1", &log, false, 50);
        assert_eq!(roles(&t), ["subagent"]);
        assert_eq!(t[0].options, ["Read src/ui/chat_view.rs"]);
        // The sub-agent goes on; a line being written shows once complete.
        let more = tool("x2", "Grep", json!({"pattern": "fn render"}));
        append(&sub, &more[..20]);
        let t = read_cached(&mut entry, "s1", &log, false, 50);
        assert_eq!(t[0].options.len(), 1);
        append(&sub, &more[20..]);
        for i in 0..45 { append(&sub, &tool(&format!("y{i}"), "Bash", json!({"command": format!("step {i}")}))); }
        let t = read_cached(&mut entry, "s1", &log, false, 50);
        assert_eq!(t[0].options.len(), SUB_LINES);
        assert_eq!(t[0].options.last().map(String::as_str), Some("Bash: step 44"));
        assert!(!t[0].answered);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn appended_lines_are_read_incrementally() {
        let dir = temp_dir();
        let log = dir.join("s2.jsonl");
        append(&log, &(user_line("one") + &user_line("two")));
        let mut entry = None;
        let t = read_cached(&mut entry, "s2", &log, false, 50);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["one", "two"]);
        // A marker in the builder shows it was extended, not rebuilt.
        entry.as_mut().unwrap().b.seen.insert("kept".into());
        append(&log, &user_line("three"));
        let t = read_cached(&mut entry, "s2", &log, false, 50);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["one", "two", "three"]);
        assert!(entry.as_ref().unwrap().b.seen.contains("kept"));
        // Half a line: nothing yet; the rest: exactly one new turn.
        let four = user_line("four");
        append(&log, &four[..10]);
        let t = read_cached(&mut entry, "s2", &log, false, 50);
        assert_eq!(t.len(), 3);
        append(&log, &four[10..]);
        let t = read_cached(&mut entry, "s2", &log, false, 50);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["one", "two", "three", "four"]);
        assert!(entry.as_ref().unwrap().b.seen.contains("kept"));
        // Fewer asked: the last ones; more asked again: still all of them.
        assert_eq!(read_cached(&mut entry, "s2", &log, false, 2).len(), 2);
        assert_eq!(read_cached(&mut entry, "s2", &log, false, 100).len(), 4);
        // The file replaced by a shorter one: read again from scratch.
        std::fs::write(&log, user_line("new")).unwrap();
        let t = read_cached(&mut entry, "s2", &log, false, 50);
        assert_eq!(t.iter().map(|m| m.text.as_str()).collect::<Vec<_>>(), ["new"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn pasted_image_sources_are_not_turns() {
        use base64::Engine as _;
        let dir = temp_dir();
        let png = dir.join("1.png");
        std::fs::write(&png, base64::engine::general_purpose::STANDARD.decode(PNG).unwrap()).unwrap();
        let src = |p: &Path| json!({"type": "user", "isMeta": true, "message": {"content": [{"type": "text", "text": format!("[Image: source: {}]", p.display())}]}});
        // The turn has its mark but no picture: the file is shown.
        let t = claude(&[json!({"type": "user", "message": {"content": [{"type": "text", "text": "[Image #1] too wide"}]}}), src(&png)]);
        assert_eq!(roles(&t), ["user"]);
        assert_eq!(t[0].images.len(), 1);
        assert_eq!(t[0].images[0].media_type, "image/png");
        // It has its own copy already: not loaded twice. Without isMeta it still isn't a turn.
        let mut plain = src(&png);
        plain.as_object_mut().unwrap().remove("isMeta");
        let t = claude(&[json!({"type": "user", "message": {"content": [{"type": "text", "text": "[Image #1]"},
            {"type": "image", "source": {"type": "base64", "media_type": "image/png", "data": PNG}}]}}), plain]);
        assert_eq!(roles(&t), ["user"]);
        assert_eq!(t[0].images.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_prompt_sent_again_shows_twice() {
        let t = claude(&[
            json!({"type": "user", "uuid": "a", "message": {"content": "continue"}}),
            json!({"type": "user", "uuid": "b", "message": {"content": [{"type": "text", "text": "[Request interrupted by user]"}]}}),
            json!({"type": "user", "uuid": "c", "message": {"content": "continue"}}),
            // A resume writing an entry again keeps its uuid: still once.
            json!({"type": "user", "uuid": "c", "message": {"content": "continue"}}),
        ]);
        assert_eq!(roles(&t), ["user", "user"]);
    }
}
