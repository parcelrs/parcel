//! Antigravity (`agy`) conversations, for the chat view: each one is a SQLite file of steps under
//! `~/.gemini/antigravity-cli/conversations`, every step a protobuf message. Only the parts the chat shows are
//! read: what the person typed (a user step), the model's thinking, its reply and the tools it called (a model
//! step). The field numbers were read off the files; an unknown shape is skipped, never guessed at.
use crate::transcript::ChatMsg;
use std::path::{Path, PathBuf};

const USER_STEP: i64 = 14;
const MODEL_STEP: i64 = 15;

fn roots() -> Vec<PathBuf> {
    let Some(home) = dirs::home_dir() else { return vec![] };
    ["antigravity-cli", "antigravity"].iter().map(|d| home.join(".gemini").join(d)).collect()
}

/// The conversation's file, when Antigravity has one by that id.
pub fn db(id: &str) -> Option<PathBuf> {
    if id.is_empty() || id.contains(['/', '\\', '.']) { return None; }
    roots().into_iter().map(|r| r.join("conversations").join(format!("{id}.db"))).find(|p| p.is_file())
}

/// When the conversation last changed (its file or the write-ahead log beside it).
pub fn changed(db: &Path) -> Option<std::time::SystemTime> {
    let m = |p: &Path| p.metadata().and_then(|m| m.modified()).ok();
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    match (m(db), m(&wal)) { (Some(a), Some(b)) => Some(a.max(b)), (a, b) => a.or(b) }
}

/// The conversation Antigravity last had open in `cwd` (it keeps one per folder).
/// Only one written since `since`, when given.
pub fn latest_in(cwd: &Path, since: Option<std::time::SystemTime>) -> Option<String> {
    let want = cwd.to_string_lossy();
    roots().into_iter().find_map(|r| {
        let map: serde_json::Value = serde_json::from_slice(&std::fs::read(r.join("cache").join("last_conversations.json")).ok()?).ok()?;
        let id = map.get(want.as_ref())?.as_str()?.to_string();
        let file = db(&id)?;
        since.is_none_or(|s| changed(&file).is_some_and(|c| c >= s)).then_some(id)
    })
}

/// The last `max` turns of the conversation.
pub fn chat(db: &Path, max: usize) -> Vec<ChatMsg> {
    let Ok(conn) = rusqlite::Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX) else { return vec![] };
    let _ = conn.busy_timeout(std::time::Duration::from_millis(300));
    // Model steps carry a reply, thinking and tool calls: a few steps make many turns, so this reads enough.
    let limit = (max * 3).max(60) as i64;
    let Ok(mut stmt) = conn.prepare("SELECT idx, step_type, step_payload FROM steps WHERE step_type IN (?1, ?2) ORDER BY idx DESC LIMIT ?3") else { return vec![] };
    let rows = stmt.query_map((USER_STEP, MODEL_STEP, limit), |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, Vec<u8>>(2)?)));
    let Ok(rows) = rows else { return vec![] };
    let mut steps: Vec<(i64, i64, Vec<u8>)> = rows.flatten().collect();
    steps.reverse();
    let mut out = vec![];
    for (idx, kind, payload) in steps {
        match kind {
            USER_STEP => {
                if let Some(text) = field(&payload, &[19, 2]).and_then(text).filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("user", text); m.id = Some(format!("agy-{idx}")); out.push(m);
                }
            }
            MODEL_STEP => {
                let Some(body) = field(&payload, &[20]) else { continue };
                if let Some(t) = field(body, &[3]).and_then(text).filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("thinking", t); m.id = Some(format!("agy-{idx}-t")); out.push(m);
                }
                if let Some(t) = field(body, &[1]).and_then(text).filter(|t| !t.trim().is_empty()) {
                    let mut m = ChatMsg::new("assistant", t); m.id = Some(format!("agy-{idx}")); out.push(m);
                }
                for call in fields(body, 7) {
                    let name = field(call, &[2]).and_then(text).unwrap_or_default();
                    if name.is_empty() { continue; }
                    let args = field(call, &[3]).and_then(text).unwrap_or_default();
                    let mut m = ChatMsg::new("tool", tool_line(&name, &args));
                    m.id = field(call, &[1]).and_then(text).or_else(|| Some(format!("agy-{idx}-{name}")));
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

/// A tool call in one line: its name and what it worked on (a command, a path, a query).
fn tool_line(name: &str, args: &str) -> String {
    let v: serde_json::Value = serde_json::from_str(args).unwrap_or_default();
    let what = ["toolSummary", "CommandLine", "AbsolutePath", "TargetFile", "Path", "Query", "Url"].iter().find_map(|k| v.get(*k).and_then(|x| x.as_str()).map(String::from)).unwrap_or_default();
    let what: String = what.lines().next().unwrap_or("").chars().take(120).collect();
    if what.is_empty() { name.to_string() } else { format!("{name} {what}") }
}

fn text(b: &[u8]) -> Option<String> { std::str::from_utf8(b).ok().map(String::from) }

fn varint(b: &[u8], i: &mut usize) -> Option<u64> {
    let (mut r, mut s) = (0u64, 0);
    loop {
        let c = *b.get(*i)?; *i += 1;
        r |= ((c & 0x7f) as u64) << s;
        if c < 0x80 { return Some(r); }
        s += 7;
        if s > 63 { return None; }
    }
}

/// Every length-delimited field numbered `num` at the top of message `b`.
fn fields(b: &[u8], num: u64) -> Vec<&[u8]> {
    let mut out = vec![];
    let mut i = 0;
    while i < b.len() {
        let Some(key) = varint(b, &mut i) else { break };
        match key & 7 {
            0 => { if varint(b, &mut i).is_none() { break } }
            1 => i += 8,
            5 => i += 4,
            2 => {
                let Some(len) = varint(b, &mut i) else { break };
                let end = i.saturating_add(len as usize);
                if end > b.len() { break; }
                if key >> 3 == num { out.push(&b[i..end]); }
                i = end;
            }
            _ => break,
        }
    }
    out
}

/// The first field along a path of field numbers.
fn field<'a>(b: &'a [u8], path: &[u64]) -> Option<&'a [u8]> {
    let mut cur = b;
    for n in path { cur = fields(cur, *n).into_iter().next()?; }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn enc(mut n: u64, v: &mut Vec<u8>) { while n >= 0x80 { v.push((n as u8) | 0x80); n >>= 7; } v.push(n as u8); }
    fn len_field(num: u64, body: &[u8]) -> Vec<u8> {
        let mut v = vec![];
        enc((num << 3) | 2, &mut v);
        enc(body.len() as u64, &mut v);
        v.extend_from_slice(body);
        v
    }

    #[test]
    fn reads_nested_fields_and_skips_others() {
        let call = [len_field(1, b"call_1"), len_field(2, b"run_command"), len_field(3, br#"{"CommandLine":"ls -la"}"#)].concat();
        let body = [len_field(1, b"Done."), len_field(3, b"thinking"), len_field(7, &call)].concat();
        let step = [vec![0x08, 0x0f], len_field(20, &body)].concat();
        let b = field(&step, &[20]).unwrap();
        assert_eq!(text(field(b, &[1]).unwrap()).unwrap(), "Done.");
        assert_eq!(text(field(b, &[3]).unwrap()).unwrap(), "thinking");
        let c = fields(b, 7)[0];
        assert_eq!(tool_line(&text(field(c, &[2]).unwrap()).unwrap(), &text(field(c, &[3]).unwrap()).unwrap()), "run_command ls -la");
        assert!(field(&step, &[21]).is_none());
        assert!(db("../x").is_none());
    }
}


/// The Antigravity CLI's account: who is signed in, and, when a recent request hit the plan's limit, when it
/// resets (seconds since 1970). The CLI reports no percentage, only the limit once it is reached.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Account { pub email: String, pub resets_at: Option<i64> }

pub fn account() -> Option<Account> {
    let home = dirs::home_dir()?.join(".gemini");
    let v: serde_json::Value = serde_json::from_slice(&std::fs::read(home.join("google_accounts.json")).ok()?).ok()?;
    let email = v["active"].as_str().filter(|s| !s.trim().is_empty())?.to_string();
    let now = std::time::SystemTime::now();
    let week = std::time::Duration::from_secs(7 * 86_400);
    // The newest logs only (one per CLI start; several run at once): the limit is the account's, not a session's.
    let mut logs: Vec<(std::time::SystemTime, PathBuf)> = std::fs::read_dir(home.join("antigravity-cli").join("log")).into_iter().flatten().flatten()
        .map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "log"))
        .filter_map(|p| Some((p.metadata().and_then(|m| m.modified()).ok()?, p)))
        .filter(|(t, _)| now.duration_since(*t).map(|d| d < week).unwrap_or(true)).collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    let now_s = now.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let resets_at = logs.iter().take(3).filter_map(|(_, p)| last_reset(p)).max().filter(|t| *t > now_s);
    Some(Account { email, resets_at })
}

/// When the plan's limit resets, from the log's last "quota reached … Resets in 4h41m45s" line.
fn last_reset(log: &Path) -> Option<i64> {
    // `cli-20261124_214736.log`: the year the glog lines (`E1124 22:06:28.415`) leave out.
    let year = log.file_stem()?.to_str()?.strip_prefix("cli-")?.get(..4)?.to_string();
    let text = std::fs::read_to_string(log).ok()?;
    text.lines().rev().filter(|l| l.contains("quota reached")).find_map(|l| reset_of(l, &year))
}

fn reset_of(line: &str, year: &str) -> Option<i64> {
    let after = line.split("Resets in ").nth(1)?;
    let wait = duration(after.split(['.', ':', ' ']).next()?)?;
    let stamp = line.get(1..15)?; // "1124 22:06:28"
    let day = crate::usage::parse_day(&format!("{year}-{}-{}", stamp.get(..2)?, stamp.get(2..4)?))?;
    let t = stamp.get(5..)?;
    let (h, m, s): (i64, i64, i64) = (t.get(..2)?.parse().ok()?, t.get(3..5)?.parse().ok()?, t.get(6..8)?.parse().ok()?);
    // glog writes local time.
    Some(day * 86_400 + h * 3600 + m * 60 + s - crate::git::utc_offset() + wait)
}

/// "4h41m45s" → seconds.
fn duration(s: &str) -> Option<i64> {
    let (mut total, mut num, mut any) = (0i64, String::new(), false);
    for c in s.chars() {
        if c.is_ascii_digit() { num.push(c); continue; }
        let n: i64 = num.parse().ok()?; num.clear();
        total += n * match c { 'h' => 3600, 'm' => 60, 's' => 1, _ => return None };
        any = true;
    }
    (any && num.is_empty()).then_some(total)
}

#[cfg(test)]
mod account_tests {
    use super::*;
    #[test]
    fn limit_reset_from_a_log_line() {
        assert_eq!(duration("4h41m45s"), Some(4 * 3600 + 41 * 60 + 45));
        assert_eq!(duration("12m"), Some(720));
        assert_eq!(duration("abc"), None);
        let line = "E1124 22:06:28.415918    4176 errorreport.go:282] agent executor error: transport error (ResourceExhausted, HTTP 429): Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 4h41m45s.: RESOURCE_EXHAUSTED";
        let day = crate::usage::parse_day("2026-11-24").unwrap();
        let want = day * 86_400 + 22 * 3600 + 6 * 60 + 28 - crate::git::utc_offset() + 4 * 3600 + 41 * 60 + 45;
        assert_eq!(reset_of(line, "2026"), Some(want));
    }
}
