//! Conversations of the agents that keep them in their own formats, for the chat view: GitHub Copilot's CLI
//! (one `events.jsonl` per session under `~/.copilot/session-state`) and OpenCode 2 (its SQLite database, one
//! row per message). Only what the chat shows is read: what the person typed, the model's reasoning, its
//! replies and the tools it called. Anything of another shape is skipped, never guessed at.
use crate::transcript::ChatMsg;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

// ---- Copilot ----

fn copilot_root() -> Option<PathBuf> {
    let base = std::env::var_os("COPILOT_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
        .or_else(|| dirs::home_dir().map(|h| h.join(".copilot")))?;
    Some(base.join("session-state"))
}

/// The events file of Copilot session `id`, when there is one.
pub fn copilot_log(id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\']) || id.starts_with('.') { return None; }
    Some(copilot_root()?.join(id).join("events.jsonl")).filter(|p| p.is_file())
}

fn mtime(p: &Path) -> Option<SystemTime> { p.metadata().and_then(|m| m.modified()).ok() }

/// Copilot's sessions in `cwd` written since `since`, newest first.
pub fn copilot_in(cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let want = cwd.to_string_lossy();
    let Some(root) = copilot_root() else { return vec![] };
    let Ok(entries) = std::fs::read_dir(root) else { return vec![] };
    let mut logs: Vec<(SystemTime, PathBuf)> = entries.flatten()
        .map(|e| e.path().join("events.jsonl"))
        .filter_map(|p| Some((mtime(&p)?, p)))
        .filter(|(t, _)| since.is_none_or(|s| *t >= s))
        .collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    logs.into_iter().take(60).filter_map(|(_, p)| {
        use std::io::BufRead as _;
        let mut line = String::new();
        std::io::BufReader::new(std::fs::File::open(&p).ok()?).read_line(&mut line).ok()?;
        let v: serde_json::Value = serde_json::from_str(&line).ok()?;
        let d = &v["data"];
        (v["type"] == "session.start" && d["context"]["cwd"].as_str() == Some(&*want)).then(|| d["sessionId"].as_str().map(String::from)).flatten()
    }).collect()
}

pub fn copilot_changed(log: &Path) -> Option<SystemTime> { mtime(log) }

/// The last `max` turns of a Copilot session.
pub fn copilot_chat(log: &Path, max: usize) -> Vec<ChatMsg> {
    let Ok(text) = std::fs::read_to_string(log) else { return vec![] };
    copilot_turns(&text, max)
}

fn copilot_turns(text: &str, max: usize) -> Vec<ChatMsg> {
    let mut out: Vec<ChatMsg> = vec![];
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { continue };
        let d = &v["data"];
        // A sub-agent's own turns stay out of the conversation.
        if d.get("parentToolCallId").is_some_and(|p| !p.is_null()) { continue; }
        let id = v["id"].as_str().map(String::from);
        match v["type"].as_str().unwrap_or("") {
            "user.message" => if let Some(t) = d["content"].as_str().filter(|t| !t.trim().is_empty()) {
                let mut m = ChatMsg::new("user", t); m.id = id; out.push(m);
            },
            "assistant.reasoning" => if let Some(t) = d["content"].as_str().filter(|t| !t.trim().is_empty()) {
                let mut m = ChatMsg::new("thinking", t); m.id = id; out.push(m);
            },
            "assistant.message" => {
                if let Some(t) = d["reasoningText"].as_str().filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("thinking", t); m.id = id.as_ref().map(|i| format!("{i}-t")); out.push(m);
                }
                if let Some(t) = d["content"].as_str().filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("assistant", t); m.id = id.clone(); out.push(m);
                }
                for call in d["toolRequests"].as_array().into_iter().flatten() {
                    let Some(name) = call["name"].as_str() else { continue };
                    let args = match &call["arguments"] { serde_json::Value::String(s) => serde_json::from_str(s).unwrap_or_default(), a => a.clone() };
                    let mut m = ChatMsg::new("tool", tool_line(name, &args));
                    m.id = call["toolCallId"].as_str().map(String::from);
                    m.answered = true;
                    out.push(m);
                }
            }
            _ => {}
        }
    }
    let from = out.len().saturating_sub(max);
    out.split_off(from)
}

// ---- OpenCode ----

fn opencode_db() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("OPENCODE_DB").map(PathBuf::from).filter(|p| p.is_file()) { return Some(p); }
    let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| !p.as_os_str().is_empty())
        .or_else(|| dirs::home_dir().map(|h| h.join(".local").join("share")))?;
    Some(data.join("opencode").join("opencode.db")).filter(|p| p.is_file())
}

fn open(db: &Path) -> Option<rusqlite::Connection> {
    let c = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX).ok()?;
    let _ = c.busy_timeout(Duration::from_millis(300));
    Some(c)
}

fn from_ms(ms: i64) -> SystemTime { UNIX_EPOCH + Duration::from_millis(ms.max(0) as u64) }
fn to_ms(t: SystemTime) -> i64 { t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }

/// Whether `id` is an OpenCode session (its ids start with `ses_`).
pub fn opencode_session(id: &str) -> bool { id.starts_with("ses_") && id.len() < 80 && opencode_db().is_some() }

/// When the session's newest message was written.
pub fn opencode_changed(id: &str) -> Option<SystemTime> {
    let c = open(&opencode_db()?)?;
    let ms: Option<i64> = c.query_row("SELECT max(time_updated) FROM session_message WHERE session_id = ?1", [id], |r| r.get(0)).ok()?;
    ms.map(from_ms)
}

/// OpenCode's top-level sessions in `cwd` updated since `since`, newest first.
pub fn opencode_in(cwd: &Path, since: Option<SystemTime>) -> Vec<String> {
    let Some(c) = opencode_db().and_then(|db| open(&db)) else { return vec![] };
    let after = since.map(to_ms).unwrap_or(0);
    let Ok(mut stmt) = c.prepare("SELECT id FROM session_v2 WHERE directory = ?1 AND parent_id IS NULL AND time_updated >= ?2 ORDER BY time_updated DESC LIMIT 20") else { return vec![] };
    let rows = stmt.query_map((cwd.to_string_lossy().as_ref(), after), |r| r.get::<_, String>(0));
    let Ok(rows) = rows else { return vec![] };
    let ids: Vec<String> = rows.flatten().collect();
    ids
}

/// The last `max` turns of an OpenCode session.
pub fn opencode_chat(id: &str, max: usize) -> Vec<ChatMsg> {
    let Some(c) = opencode_db().and_then(|db| open(&db)) else { return vec![] };
    // An assistant message holds its reasoning, reply and tool calls: a few rows make many turns.
    let limit = (max * 2).max(40) as i64;
    let Ok(mut stmt) = c.prepare("SELECT id, type, data FROM session_message WHERE session_id = ?1 AND type IN ('user', 'assistant') ORDER BY seq DESC LIMIT ?2") else { return vec![] };
    let rows = stmt.query_map((id, limit), |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?)));
    let Ok(rows) = rows else { return vec![] };
    let mut rows: Vec<(String, String, String)> = rows.flatten().collect();
    rows.reverse();
    let mut out = vec![];
    for (mid, kind, data) in rows { opencode_turns(&mid, &kind, &data, &mut out); }
    let from = out.len().saturating_sub(max);
    out.split_off(from)
}

fn opencode_turns(mid: &str, kind: &str, data: &str, out: &mut Vec<ChatMsg>) {
    let Ok(v) = serde_json::from_str::<serde_json::Value>(data) else { return };
    match kind {
        "user" => if let Some(t) = v["text"].as_str().filter(|t| !t.trim().is_empty()) {
            let mut m = ChatMsg::new("user", t); m.id = Some(mid.to_string()); out.push(m);
        },
        "assistant" => for (i, part) in v["content"].as_array().into_iter().flatten().enumerate() {
            let pid = Some(format!("{mid}-{i}"));
            match part["type"].as_str().unwrap_or("") {
                "reasoning" => if let Some(t) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("thinking", t); m.id = pid; out.push(m);
                },
                "text" => if let Some(t) = part["text"].as_str().filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("assistant", t); m.id = pid; out.push(m);
                },
                "tool" => if let Some(name) = part["name"].as_str() {
                    let mut m = ChatMsg::new("tool", tool_line(name, &part["state"]["input"]));
                    m.id = part["id"].as_str().map(String::from).or(pid);
                    m.answered = part["state"]["status"].as_str() != Some("running");
                    out.push(m);
                },
                _ => {}
            }
        },
        _ => {}
    }
}

/// A tool call in one line: its name and what it worked on (a command, a path, a pattern).
fn tool_line(name: &str, args: &serde_json::Value) -> String {
    let what = ["command", "description", "file_path", "filePath", "path", "pattern", "url", "query"].iter()
        .find_map(|k| args.get(*k).and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()).map(String::from)).unwrap_or_default();
    let what: String = what.lines().next().unwrap_or("").chars().take(120).collect();
    if what.is_empty() { name.to_string() } else { format!("{name} {what}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copilot_turns_in_order() {
        let log = [
            r#"{"type":"session.start","data":{"sessionId":"s1","context":{"cwd":"/a"}},"id":"e0"}"#,
            r#"{"type":"user.message","data":{"content":"fix it"},"id":"e1"}"#,
            r#"{"type":"assistant.message","data":{"content":"","reasoningText":"look first","toolRequests":[{"toolCallId":"c1","name":"bash","arguments":{"command":"ls -la\nmore"}}]},"id":"e2"}"#,
            r#"{"type":"assistant.message","data":{"content":"inner","parentToolCallId":"c9"},"id":"e3"}"#,
            r#"{"type":"assistant.message","data":{"content":"Done.","toolRequests":[]},"id":"e4"}"#,
            "not json",
        ].join("\n");
        let t = copilot_turns(&log, 10);
        let got: Vec<(&str, &str)> = t.iter().map(|m| (m.role.as_str(), m.text.as_str())).collect();
        assert_eq!(got, [("user", "fix it"), ("thinking", "look first"), ("tool", "bash ls -la"), ("assistant", "Done.")]);
        assert_eq!(copilot_turns(&log, 2).len(), 2);
        assert!(copilot_log("../x").is_none());
    }

    #[test]
    fn opencode_parts_become_turns() {
        let mut out = vec![];
        opencode_turns("m1", "user", r#"{"text":"hello","files":[]}"#, &mut out);
        opencode_turns("m2", "assistant", r#"{"content":[{"type":"reasoning","text":"hmm"},{"type":"tool","id":"call_1","name":"shell","state":{"status":"completed","input":{"command":"ls"}}},{"type":"text","text":"Here."},{"type":"other"}]}"#, &mut out);
        let got: Vec<(&str, &str)> = out.iter().map(|m| (m.role.as_str(), m.text.as_str())).collect();
        assert_eq!(got, [("user", "hello"), ("thinking", "hmm"), ("tool", "shell ls"), ("assistant", "Here.")]);
        assert_eq!(out[2].id.as_deref(), Some("call_1"));
    }
}
