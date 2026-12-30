//! The phone companion's link: Parcel keeps one outbound WebSocket to a relay of the user's own, and a phone
//! (the page the relay serves) talks to Parcel through it. Nothing listens on this machine. Every message is
//! encrypted end to end with a key the two sides share from pairing (a QR code), so the relay carries only
//! bytes it can't read. The relay's room is the hash of that key.
use aes_gcm::{Aes256Gcm, KeyInit, aead::Aead};
use futures::{SinkExt, StreamExt, channel::mpsc};
use serde::{Deserialize, Serialize};
use std::time::Duration;

/// What the phone sees: every agent, and the projects it can start one in.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct State { pub agents: Vec<AgentInfo>, pub projects: Vec<ProjectInfo>, pub tools: Vec<String>,
    /// The workspaces in the Mac's order, for the phone's picker.
    #[serde(default)] pub workspaces: Vec<String>, #[serde(default)] pub accounts: Vec<crate::accounts::ToolAccounts>,
    /// The account being switched to ("<tool>|<profile>") while that runs.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub switching: Option<String>,
    /// Keep awake with the lid closed; absent where the Mac can't (the phone hides its switch).
    #[serde(skip_serializing_if = "Option::is_none")] pub awake: Option<AwakeInfo> }

/// Keep awake as the phone sees it: `on` is the setting, `holding` that the Mac is being kept awake right now, `ready`
/// that it was allowed once on the Mac (without that the phone can't switch it on: asking for the password needs the
/// person at the Mac, so the phone says to set it up there first).
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AwakeInfo { pub on: bool, pub holding: bool, pub ready: bool }

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct AgentInfo {
    pub id: String,
    pub project: String,
    pub title: String,
    /// 0 working, 1 waiting for you, 2 idle.
    pub state: u8,
    pub agent: Option<String>,
    pub branch: String,
    /// What it asks while waiting (state 1): its question, the approval it needs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ask: Option<String>,
    /// When it was last used (seconds since the epoch, 0 when not known): the phone says "2 min ago".
    #[serde(default)]
    pub used: u64,
    /// A second opinion this agent takes part in, or one it can be given now.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub review: Option<ReviewInfo>,
}

/// Where a second opinion stands, as the phone shows it on the agent: a line, how it reads ("offer" one can be
/// asked for, "working", "waiting" for the person in an agent, "ready" to hand back, "undecided" stopped to
/// ask), what can be done now ("start", "stop", "send", "dismiss", "more", "finish"; see `Down::Review`) and
/// the other agent's terminal, to go to.
#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ReviewInfo {
    pub text: String,
    pub tone: &'static str,
    pub actions: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub other: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq)]
pub struct ProjectInfo { pub root: String, pub name: String, #[serde(skip_serializing_if = "Option::is_none")] pub icon: Option<String>,
    /// The workspace it is listed in (the phone groups projects by it).
    #[serde(default, skip_serializing_if = "String::is_empty")] pub workspace: String,
    /// Its place in the Mac's own list (the order projects were added), and when it was last used
    /// (seconds since the epoch, 0 when never): the phone sorts by either.
    #[serde(default)] pub order: usize,
    #[serde(default)] pub used: u64 }

/// A project icon as a 64 px PNG in base64url, for the phone: its own icon (PNG, ICO, SVG, ICNS) or its
/// stack's logo. None when the file can't be read or drawn.
pub fn icon_png64(path: &std::path::Path) -> Option<String> {
    let ext = path.extension()?.to_string_lossy().to_lowercase();
    let img: image::RgbaImage = if ext == "svg" { crate::stack::svg_to_rgba(path, 64)? }
        else { let p = if ext == "png" { path.to_path_buf() } else { crate::stack::prepared(path)? }; image::open(p).ok()?.to_rgba8() };
    let img = if img.width() > 64 || img.height() > 64 { image::imageops::resize(&img, 64, 64, image::imageops::FilterType::Triangle) } else { img };
    let mut out = std::io::Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png).ok()?;
    Some(b64(&out.into_inner()))
}

/// A project's git and deploy picture, read on demand for the phone's project page.
#[derive(Clone, Debug, Default, Serialize, PartialEq)]
pub struct ProjectDetail {
    pub root: String,
    pub name: String,
    pub branch: String,
    pub base: String,
    pub worktrees: Vec<WorktreeInfo>,
    pub ahead: usize, pub behind: usize, pub behind_base: usize,
    pub staged: usize, pub unstaged: usize, pub untracked: usize, pub conflicts: usize,
    pub has_remote: bool, pub has_upstream: bool,
    pub changes: Vec<ChangeInfo>,
    pub pr: Option<PrInfo>,
    pub merged: bool,
    pub commits: Vec<CommitInfo>,
    pub deploys: Vec<DeployInfo>,
    pub servers: Vec<ServerInfo>,
    pub merge_methods: Vec<String>,
    pub web_url: Option<String>,
}
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct WorktreeInfo { pub path: String, pub name: String, pub branch: String, pub main: bool, pub current: bool }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct ChangeInfo { pub path: String, pub status: String, pub staged: bool }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct PrInfo { pub number: u64, pub title: String, pub url: String, pub draft: bool, pub checks: String, pub checks_name: String, pub merge_state: String, pub review: String }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct CommitInfo { pub short: String, pub subject: String, pub when: String, pub pushed: bool }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct DeployInfo { pub id: String, pub name: String, pub kind: String, pub commands: Vec<DeployCommand> }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct DeployCommand { pub label: String, pub command: String, pub production: bool, pub primary: bool }
#[derive(Clone, Debug, Serialize, PartialEq)] pub struct ServerInfo { pub pid: u32, pub port: u16, pub name: String, pub command: String, pub uptime: u64 }

/// Parcel → phone.
#[derive(Clone, Debug, Serialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Up {
    /// A project's page, after `Inspect` or a command on it.
    Project(ProjectDetail),
    /// A command on a project is running (the phone shows a spinner on it) or done.
    Busy { root: String, what: String, done: bool },
    State(State),
    /// Project icons (root → 64 px PNG, base64url), sent once each; the state itself carries none.
    Icons { icons: std::collections::HashMap<String, String> },
    Screen { id: String, lines: Vec<String> },
    /// The watched agent's conversation from its own log (None when the agent keeps none, or not yet).
    Chat { id: String, messages: Vec<crate::transcript::ChatMsg>, #[serde(skip_serializing_if = "Option::is_none")] session: Option<String> },
    Note { text: String },
    /// A prompt from the phone reached the agent's terminal (or could not: the terminal is gone).
    Sent { id: String, text: String, ok: bool },
    /// To the relay, not the phone: agents are waiting, send a push. The count travels in the clear; the text
    /// (`title`, `body`) only sealed with the pairing key, as `enc`, which the phone opens to show it. See `alert_frame`.
    #[serde(rename = "push")]
    Alert { waiting: usize, #[serde(skip)] title: String, #[serde(skip)] body: String, #[serde(skip)] agent: String },
}

/// A file sent with a prompt from the phone: its name and its bytes in standard base64.
#[derive(Deserialize, Debug, Clone)]
pub struct PhoneFile { pub name: String, pub data: String }

impl PhoneFile {
    /// Saves it where the agent can read it (a temporary folder of Parcel's), under its own name.
    pub fn save(&self) -> Option<std::path::PathBuf> {
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(self.data.as_bytes()).ok()?;
        let name = std::path::Path::new(&self.name).file_name().map(|n| n.to_string_lossy().to_string()).filter(|n| !n.is_empty() && !n.starts_with('.')).unwrap_or_else(|| "file".into());
        let dir = std::env::temp_dir().join("parcel-phone").join(uuid::Uuid::new_v4().simple().to_string());
        std::fs::create_dir_all(&dir).ok()?;
        let path = dir.join(name);
        std::fs::write(&path, bytes).ok()?;
        Some(path)
    }
}

/// Phone → Parcel, and what the link itself reports.
#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "t", rename_all = "lowercase")]
pub enum Down {
    /// A prompt for an agent: typed and sent, with files picked on the phone (photos, documents) attached.
    Send { id: String, text: String, #[serde(default)] files: Vec<PhoneFile> },
    /// A second opinion on an agent, or the one it is in: one of `ReviewInfo::actions`.
    Review { id: String, action: String },
    /// Close an agent's tab (the phone's swipe on a session).
    Close { id: String },
    /// One key by name ("enter", "escape", "up", "1", "y", "ctrl-c", "shift-tab").
    Key { id: String, key: String },
    /// The agent whose screen the phone shows now (None: the list).
    Watch { id: Option<String> },
    /// More of the watched agent's conversation: the window grows by a hundred turns.
    Earlier { id: String },
    /// A new agent in a project, with a first prompt.
    New { root: String, tool: String, text: String },
    /// Switch a tool to a saved account (aisw), when a limit ran out.
    Account { tool: String, profile: String },
    /// Keep the Mac awake with the lid closed while agents work: on or off (on only once allowed on the Mac).
    Awake { on: bool },
    /// The phone just connected: it wants everything again.
    Hello,
    /// The phone opened a project's page: its git and deploy picture.
    Inspect { root: String },
    /// A command on a project: stage_all, unstage_all, commit (arg: message), commit_push (arg: message), push,
    /// fetch, update (from the base branch), create_pr (arg: title), ready_pr, merge (arg: method), switch_branch
    /// (arg: name), switch_worktree (arg: path), new_worktree, deploy (arg: "<target id>|<command label>"),
    /// stop_server (arg: pid), discard_all.
    Git { root: String, action: String, #[serde(default)] arg: String },
    /// Not from the phone: the relay link came up, or went down with why (empty when it closed cleanly).
    #[serde(skip)]
    Online { on: bool, why: String },
}

/// Base64url without padding, for the secret in the pairing link.
pub fn b64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for c in bytes.chunks(3) {
        let n = ((c[0] as u32) << 16) | ((c.get(1).copied().unwrap_or(0) as u32) << 8) | c.get(2).copied().unwrap_or(0) as u32;
        out.push(A[(n >> 18) as usize & 63] as char); out.push(A[(n >> 12) as usize & 63] as char);
        if c.len() > 1 { out.push(A[(n >> 6) as usize & 63] as char); }
        if c.len() > 2 { out.push(A[n as usize & 63] as char); }
    }
    out
}

pub fn unb64(text: &str) -> Option<Vec<u8>> {
    let val = |c: u8| -> Option<u32> { Some(match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'-' => 62, b'_' => 63, _ => return None } as u32) };
    let bytes = text.trim_end_matches('=').as_bytes();
    let mut out = vec![];
    for c in bytes.chunks(4) {
        let vals: Vec<u32> = c.iter().map(|b| val(*b)).collect::<Option<_>>()?;
        let n = vals.iter().enumerate().fold(0u32, |n, (i, v)| n | v << (18 - 6 * i));
        out.push((n >> 16) as u8);
        if c.len() > 2 { out.push((n >> 8) as u8); }
        if c.len() > 3 { out.push(n as u8); }
    }
    Some(out)
}

/// A fresh 32-byte secret.
pub fn new_secret() -> [u8; 32] {
    let (a, b) = (*uuid::Uuid::new_v4().as_bytes(), *uuid::Uuid::new_v4().as_bytes());
    let mut s = [0u8; 32]; s[..16].copy_from_slice(&a); s[16..].copy_from_slice(&b); s
}

/// The relay room a secret maps to: the first 32 hex digits of its SHA-256.
pub fn room(secret: &[u8]) -> String {
    use sha2::Digest as _;
    let h = sha2::Sha256::digest(secret);
    h.iter().take(16).map(|b| format!("{b:02x}")).collect()
}

/// The pairing link the phone app reads (as a QR code): the relay's address with the secret in the fragment.
pub fn pair_link(relay: &str, secret: &[u8]) -> String {
    let base = relay.trim().trim_end_matches('/');
    let http = base.replacen("wss://", "https://", 1).replacen("ws://", "http://", 1);
    format!("{http}/#{}", b64(secret))
}

fn ws_url(relay: &str, secret: &[u8]) -> String {
    let base = relay.trim().trim_end_matches('/');
    let base = if base.starts_with("ws://") || base.starts_with("wss://") { base.to_string() } else { base.replacen("https://", "wss://", 1).replacen("http://", "ws://", 1) };
    format!("{base}/ws?room={}&role=mac", room(secret))
}

fn seal(key: &Aes256Gcm, plain: &[u8]) -> Option<Vec<u8>> {
    let nonce = uuid::Uuid::new_v4().as_bytes()[..12].to_vec();
    let mut out = key.encrypt(aes_gcm::Nonce::from_slice(&nonce), plain).ok()?;
    let mut framed = nonce; framed.append(&mut out); Some(framed)
}

/// The relay's push request: `{"t":"push","waiting":N,"enc":"…"}`, where `enc` is base64url (no padding) of
/// the sealed (nonce + ciphertext + tag, as every frame) UTF-8 JSON `{"title":"…","body":"…"}`. The relay reads
/// only `waiting`; a phone app that knows `enc` shows the text, an older one ignores it.
fn alert_frame(key: &Aes256Gcm, waiting: usize, title: &str, body: &str, agent: &str) -> Option<String> {
    // The agent's id rides sealed too, so tapping the notification opens that agent on the phone.
    let text = serde_json::to_vec(&serde_json::json!({ "title": title, "body": body, "agent": agent })).ok()?;
    let enc = b64(&seal(key, &text)?);
    serde_json::to_string(&serde_json::json!({ "t": "push", "waiting": waiting, "enc": enc })).ok()
}

fn open(key: &Aes256Gcm, framed: &[u8]) -> Option<Vec<u8>> {
    if framed.len() < 12 { return None; }
    key.decrypt(aes_gcm::Nonce::from_slice(&framed[..12]), &framed[12..]).ok()
}

/// Keeps the link to the relay up (reconnecting with a growing pause), carrying `up` out encrypted and
/// handing what the phone says to `down`. Ends when `up` closes.
pub async fn run(relay: String, secret: [u8; 32], mut up: mpsc::UnboundedReceiver<Up>, down: mpsc::UnboundedSender<Down>) -> anyhow::Result<()> {
    use tokio_tungstenite::tungstenite::Message;
    let key = Aes256Gcm::new_from_slice(&secret).map_err(|_| anyhow::anyhow!("bad key"))?;
    let url = ws_url(&relay, &secret);
    let mut pause = 2u64;
    loop {
        let conn = tokio::time::timeout(Duration::from_secs(15), tokio_tungstenite::connect_async(&url)).await;
        let (ws, _) = match conn {
            Ok(Ok(c)) => c,
            other => {
                let why = match other { Ok(Err(e)) => e.to_string(), _ => "timed out".to_string() };
                let _ = down.unbounded_send(Down::Online { on: false, why });
                tokio::time::sleep(Duration::from_secs(pause)).await;
                pause = (pause * 2).min(30);
                // Drain what piled up meanwhile: the phone only wants the latest; a closed channel ends the link.
                #[allow(deprecated)] // try_recv needs a newer futures than the lockfile pins
                loop { match up.try_next() { Ok(Some(_)) => {} Ok(None) => return Ok(()), Err(_) => break } }
                continue;
            }
        };
        pause = 2;
        let _ = down.unbounded_send(Down::Online { on: true, why: String::new() });
        let (mut tx, mut rx) = ws.split();
        let mut ping = tokio::time::interval(Duration::from_secs(25));
        ping.tick().await;
        // A connection the relay dropped (a restart, a network change) can look open for a long time; with no
        // frame (pongs included) for a while, it is given up and made again.
        let mut last_rx = tokio::time::Instant::now();
        loop {
            tokio::select! {
                _ = tokio::time::sleep_until(last_rx + Duration::from_secs(75)) => break,
                msg = up.next() => match msg {
                    Some(m) => {
                        // An alert is for the relay (it sends the push), so it goes as text; only its words are sealed.
                        let msg = if let Up::Alert { waiting, title, body, agent } = &m {
                            let Some(text) = alert_frame(&key, *waiting, title, body, agent) else { continue };
                            Message::Text(text.into())
                        } else {
                            let Ok(json) = serde_json::to_vec(&m) else { continue };
                            let Some(bytes) = seal(&key, &json) else { continue };
                            Message::Binary(bytes.into())
                        };
                        if tx.send(msg).await.is_err() { break; }
                    }
                    None => { let _ = tx.close().await; return Ok(()); }
                },
                msg = rx.next() => { last_rx = tokio::time::Instant::now(); match msg {
                    Some(Ok(Message::Binary(b))) => {
                        if let Some(plain) = open(&key, &b) { if let Ok(d) = serde_json::from_slice::<Down>(&plain) { let _ = down.unbounded_send(d); } }
                    }
                    // The relay's own notice: a phone joined, so the full state goes out again.
                    Some(Ok(Message::Text(t))) => { if t.contains("\"phone\"") { let _ = down.unbounded_send(Down::Hello); } }
                    Some(Ok(Message::Ping(p))) => { let _ = tx.send(Message::Pong(p)).await; }
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                    _ => {}
                } },
                _ = ping.tick() => { if tx.send(Message::Ping(vec![].into())).await.is_err() { break; } }
            }
        }
        let _ = down.unbounded_send(Down::Online { on: false, why: String::new() });
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alert_seals_its_text() {
        let secret = [7u8; 32];
        let key = Aes256Gcm::new_from_slice(&secret).unwrap();
        let frame = alert_frame(&key, 2, "Parcel", "Claude Code: Which database?", "t1").unwrap();
        let v: serde_json::Value = serde_json::from_str(&frame).unwrap();
        assert_eq!(v["t"], "push");
        assert_eq!(v["waiting"], 2);
        assert!(!frame.contains("database"));
        let plain = open(&key, &unb64(v["enc"].as_str().unwrap()).unwrap()).unwrap();
        let text: serde_json::Value = serde_json::from_slice(&plain).unwrap();
        assert_eq!(text, serde_json::json!({ "title": "Parcel", "body": "Claude Code: Which database?", "agent": "t1" }));
        // Serialized on its own (never sent that way), the text stays out.
        let plain_alert = serde_json::to_string(&Up::Alert { waiting: 1, title: "t".into(), body: "b".into(), agent: "a".into() }).unwrap();
        assert_eq!(plain_alert, r#"{"t":"push","waiting":1}"#);
    }
    #[test]
    fn base64url_round_trips() {
        for n in 0..40 { let v: Vec<u8> = (0..n).map(|i| (i * 37 % 256) as u8).collect(); assert_eq!(unb64(&b64(&v)).unwrap(), v); }
        assert_eq!(b64(b"hello"), "aGVsbG8");
    }
    #[test]
    fn room_and_link_derive_from_the_secret() {
        let s = [7u8; 32];
        assert_eq!(room(&s).len(), 32);
        assert!(pair_link("wss://relay.example.com", &s).starts_with("https://relay.example.com/#"));
        assert_eq!(ws_url("https://relay.example.com/", &s), format!("wss://relay.example.com/ws?room={}&role=mac", room(&s)));
    }
    #[test]
    fn sealed_messages_open_with_the_same_key() {
        let key = Aes256Gcm::new_from_slice(&[1u8; 32]).unwrap();
        let other = Aes256Gcm::new_from_slice(&[2u8; 32]).unwrap();
        let framed = seal(&key, b"hi").unwrap();
        assert_eq!(open(&key, &framed).unwrap(), b"hi");
        assert!(open(&other, &framed).is_none());
    }
}
