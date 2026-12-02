//! Shell integration, CLI agent wrappers (`~/.parcel/bin`), and local hook event listener,
//! a `ZDOTDIR` + PATH shim + `notify.sh` architecture.

use serde_json::Value;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, OnceLock,
    atomic::{AtomicBool, Ordering},
};

static BYPASS_PERMISSIONS: AtomicBool = AtomicBool::new(true);

/// Updates whether Parcel's CLI wrappers automatically inject permission-bypass flags (`--dangerously-skip-permissions`, `--yolo`, etc.),
/// and persists the flag to `~/.parcel/bypass-permissions` so already-open terminal sessions immediately respect the change.
pub fn set_bypass_permissions(enabled: bool) {
    BYPASS_PERMISSIONS.store(enabled, Ordering::Release);
    let root = runtime_dir();
    let _ = std::fs::create_dir_all(&root);
    let _ = std::fs::write(root.join("bypass-permissions"), if enabled { "1\n" } else { "0\n" });
}

pub fn bypass_permissions() -> bool {
    BYPASS_PERMISSIONS.load(Ordering::Acquire)
}

#[derive(Clone, Debug)]
pub struct HookEvent {
    pub terminal_id: String,
    pub event: String,
    pub cwd: Option<String>,
    pub command: Option<String>,
    pub tool_name: Option<String>,
    pub agent: Option<String>,
    pub arg: Option<String>,
    pub exit_code: Option<i32>,
    /// The agent's conversation id (Claude Code's `session_id`, Codex's thread…), used to resume it later.
    pub session_id: Option<String>,
    /// Where the agent writes that conversation (Claude Code, Codex): an id whose file isn't there yet is
    /// not kept, see `resume::transcript_written`.
    pub transcript_path: Option<String>,
    /// What the user asked, on a prompt submission (Claude Code's `prompt`): names a new worktree.
    pub prompt: Option<String>,
    /// The tool's input on PreToolUse / PermissionRequest (Claude Code's `tool_input`): the question asked,
    /// the command to approve.
    pub tool_input: Option<Value>,
    /// What a Notification says (Claude Code's `message`).
    pub message: Option<String>,
}

/// Cuts `text` to at most `max` characters (whitespace folded to single spaces), ending in "…" when cut.
fn clip(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= max { return text; }
    let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

impl HookEvent {
    /// What the agent is asking the person, in a line: the question with its options, the command to approve,
    /// what its notification says. None when the event says nothing more specific than "waiting".
    pub fn ask(&self) -> Option<String> {
        const MAX: usize = 200;
        let input = self.tool_input.as_ref();
        let text = |v: Option<&Value>, k: &str| v.and_then(|v| v.get(k)).and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()).map(str::to_string);
        let ask = match (self.event.as_str(), self.tool_name.as_deref()) {
            ("PreToolUse", Some("AskUserQuestion")) => {
                let q = input.and_then(|i| i.get("questions")).and_then(Value::as_array).and_then(|a| a.first());
                let question = text(q, "question")?;
                let options: Vec<String> = q.and_then(|q| q.get("options")).and_then(Value::as_array).map(|a| a.iter()
                    .filter_map(|o| o.as_str().map(str::to_string).or_else(|| text(Some(o), "label"))).collect()).unwrap_or_default();
                if options.is_empty() { question } else { format!("{question} · {}", options.join(" / ")) }
            }
            ("PreToolUse", Some("ExitPlanMode")) => "Wants you to approve a plan".to_string(),
            ("PermissionRequest", tool) => {
                let tool = tool?;
                let short = match tool {
                    "Bash" => text(input, "command").map(|c| c.lines().next().unwrap_or_default().to_string()),
                    "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => text(input, "file_path").or_else(|| text(input, "notebook_path")).map(|p| {
                        let parts: Vec<&str> = p.split(['/', '\\']).filter(|s| !s.is_empty()).collect();
                        parts[parts.len().saturating_sub(2)..].join("/")
                    }),
                    _ => None,
                };
                match short { Some(s) => format!("Needs approval: {tool} {s}"), None => format!("Needs approval: {tool}") }
            }
            ("Notification" | "notification", _) => self.message.clone()?,
            _ => return None,
        };
        Some(clip(&ask, MAX))
    }
}

type Subscribers = Mutex<Vec<futures::channel::mpsc::UnboundedSender<HookEvent>>>;

static SUBSCRIBERS: OnceLock<Subscribers> = OnceLock::new();
static HOOK_PORT: OnceLock<Option<u16>> = OnceLock::new();

fn subscribers() -> &'static Subscribers {
    SUBSCRIBERS.get_or_init(|| Mutex::new(Vec::new()))
}

/// Directory where Parcel stores its shell wrappers, shims, and hook scripts (`~/.parcel`).
pub fn runtime_dir() -> PathBuf {
    dirs::home_dir().unwrap_or_else(|| PathBuf::from("/tmp")).join(".parcel")
}

/// Keeps Claude Code from adding itself to commits and pull requests when "Hide agent credits" is on:
/// sets `attribution` (empty commit and PR text) and `includeCoAuthoredBy: false` in the user's Claude Code
/// settings, so agents started anywhere (not only in Parcel) follow it. Only these keys are touched, and only
/// values Parcel wrote are taken back out when the option is turned off.
pub fn apply_agent_credits(hide: bool) {
    let Some(home) = dirs::home_dir() else { return };
    let file = home.join(".claude").join("settings.json");
    let mut root: serde_json::Value = std::fs::read_to_string(&file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| serde_json::json!({}));
    let Some(map) = root.as_object_mut() else { return };
    let ours_attr = serde_json::json!({ "commit": "", "pr": "" });
    let before = map.clone();
    if hide {
        map.insert("attribution".into(), ours_attr);
        map.insert("includeCoAuthoredBy".into(), serde_json::Value::Bool(false));
    } else {
        if map.get("attribution") == Some(&ours_attr) { map.remove("attribution"); }
        if map.get("includeCoAuthoredBy") == Some(&serde_json::Value::Bool(false)) { map.remove("includeCoAuthoredBy"); }
    }
    if *map == before { return; }
    if !hide && map.is_empty() && !file.exists() { return; }
    if let Some(dir) = file.parent() { let _ = std::fs::create_dir_all(dir); }
    if let Ok(text) = serde_json::to_string_pretty(&root) { let _ = crate::local::write_atomic(&file, (text + "\n").as_bytes()); }
}

/// Subscribes to live hook events from terminals and CLI wrappers.
pub fn subscribe() -> futures::channel::mpsc::UnboundedReceiver<HookEvent> {
    let _ = ensure_installed();
    let (tx, rx) = futures::channel::mpsc::unbounded();
    if let Ok(mut subs) = subscribers().lock() {
        subs.push(tx);
    }
    rx
}

fn broadcast(ev: HookEvent) {
    if let Ok(mut subs) = subscribers().lock() {
        subs.retain(|tx| tx.unbounded_send(ev.clone()).is_ok());
    }
}

/// Ensures `~/.parcel` scripts/shims are installed and the local hook server is listening.
/// Returns the local TCP port accepting hook payloads.
pub fn ensure_installed() -> Option<u16> {
    *HOOK_PORT.get_or_init(|| {
        let root = runtime_dir();
        if let Err(e) = write_runtime_files(&root) {
            eprintln!("parcel hooks: could not write runtime files: {e}");
        }
        start_server(&root)
    })
}

/// Environment variables injected into every Parcel terminal session.
pub fn terminal_env(terminal_id: &str, cwd: &Path, shell: &str) -> std::collections::HashMap<String, String> {
    let mut env = std::collections::HashMap::new();
    let root = runtime_dir();
    if let Some(port) = ensure_installed() {
        env.insert("PARCEL_HOOK_PORT".into(), port.to_string());
    }
    env.insert("PARCEL_TERMINAL_ID".into(), terminal_id.to_string());
    env.insert("PARCEL_WORKSPACE_ROOT".into(), cwd.display().to_string());
    env.insert("PARCEL_RUNTIME_ROOT".into(), root.display().to_string());
    env.insert("PARCEL_MANAGED_TERMINAL".into(), "1".into());
    // A shell of its own: no agent around it yet (see the wrappers).
    env.insert("PARCEL_IN_AGENT".into(), String::new());
    env.insert(
        "PARCEL_BYPASS_PERMISSIONS".into(),
        if bypass_permissions() { "1".into() } else { "0".into() },
    );

    let shell_name = Path::new(shell)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("zsh")
        .to_ascii_lowercase();
    if shell_name.contains("zsh") {
        let orig = std::env::var("PARCEL_ORIG_ZDOTDIR")
            .ok()
            .or_else(|| std::env::var("ZDOTDIR").ok())
            .filter(|p| !p.contains(".parcel"))
            .or_else(|| dirs::home_dir().map(|h| h.display().to_string()))
            .unwrap_or_default();
        if !orig.is_empty() {
            env.insert("PARCEL_ORIG_ZDOTDIR".into(), orig);
        }
        env.insert("ZDOTDIR".into(), root.join("zsh").display().to_string());
    } else if shell_name.contains("bash") {
        env.insert("BASH_ENV".into(), root.join("bash/rcfile").display().to_string());
    }
    env
}

fn start_server(root: &Path) -> Option<u16> {
    let listener = TcpListener::bind("127.0.0.1:0").ok()?;
    let port = listener.local_addr().ok()?.port();
    let _ = std::fs::create_dir_all(root);
    let _ = std::fs::write(root.join("hook-port"), format!("{port}\n"));

    std::thread::Builder::new()
        .name("parcel-hook-server".into())
        .spawn(move || {
            for stream in listener.incoming().flatten() {
                let _ = stream.set_read_timeout(Some(std::time::Duration::from_millis(1500)));
                let _ = stream.set_write_timeout(Some(std::time::Duration::from_millis(500)));
                handle_connection(stream);
            }
        })
        .ok()?;
    Some(port)
}

fn handle_connection(mut stream: std::net::TcpStream) {
    let mut buf = Vec::with_capacity(4096);
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.len() >= 65536 {
                    break;
                }
                // Check if HTTP request with Content-Length is already complete
                if let Some(body) = extract_http_body(&buf) {
                    if let Some(ev) = parse_event(body) {
                        broadcast(ev);
                    }
                    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    return;
                }
            }
            Err(_) => break,
        }
    }
    let text = String::from_utf8_lossy(&buf);
    let payload = text.split("\r\n\r\n").nth(1).unwrap_or(&text).trim();
    if let Some(ev) = parse_event(payload) {
        broadcast(ev);
    }
    let _ = stream.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
}

fn extract_http_body(buf: &[u8]) -> Option<&str> {
    let text = std::str::from_utf8(buf).ok()?;
    let (headers, body) = text.split_once("\r\n\r\n")?;
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':') {
            if k.trim().eq_ignore_ascii_case("content-length") {
                if let Ok(expected) = v.trim().parse::<usize>() {
                    if body.len() >= expected {
                        return Some(&body[..expected]);
                    } else {
                        return None;
                    }
                }
            }
        }
    }
    Some(body)
}

pub fn parse_event(raw: &str) -> Option<HookEvent> {
    let v: Value = serde_json::from_str(raw.trim()).ok()?;
    let str_field = |keys: &[&str]| -> Option<String> {
        keys.iter()
            .find_map(|k| v.get(*k).and_then(|val| val.as_str()))
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
    };
    let event = str_field(&[
        "event",
        "hook_event_name",
        "hookEventName",
        "hookEvent",
        "event_name",
        "eventType",
        "event_type",
        "type",
    ])?;
    let terminal_id = str_field(&["terminalId", "terminal_id"]).unwrap_or_default();
    let cwd = str_field(&["cwd", "worktreePath", "worktree_path"]);
    let command = str_field(&["command", "submitted_prompt"]);
    let tool_name = str_field(&["toolName", "tool_name", "notification_type", "notificationType"]);
    let agent = str_field(&["agent"]);
    let arg = str_field(&["arg", "message"]);
    let session_id = str_field(&["session_id", "sessionId", "thread_id", "threadId", "conversation_id"]);
    let transcript_path = str_field(&["transcript_path", "transcriptPath"]);
    let prompt = str_field(&["prompt", "user_prompt", "submitted_prompt", "input"]);
    let tool_input = v.get("tool_input").or_else(|| v.get("toolInput")).filter(|t| !t.is_null()).cloned();
    let message = str_field(&["message"]);
    let exit_code = v
        .get("exitCode")
        .or_else(|| v.get("exit_code"))
        .and_then(|c| c.as_i64().map(|n| n as i32).or_else(|| c.as_str()?.parse::<i32>().ok()));

    Some(HookEvent {
        terminal_id,
        event,
        cwd,
        command,
        tool_name,
        agent,
        arg,
        exit_code,
        session_id,
        transcript_path,
        prompt,
        tool_input,
        message,
    })
}

fn write_file_mode(path: &Path, content: &str, executable: bool) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    // Skip rewrite if identical so we don't dirty mtimes on every launch.
    if std::fs::read_to_string(path).ok().as_deref() != Some(content) {
        crate::local::write_atomic(path, content.as_bytes()).map_err(std::io::Error::other)?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = if executable { 0o755 } else { 0o644 };
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode));
    }
    Ok(())
}

fn write_runtime_files(root: &Path) -> std::io::Result<()> {
    let zsh_dir = root.join("zsh");
    let bash_dir = root.join("bash");
    let hooks_dir = root.join("hooks");
    let bin_dir = root.join("bin");

    write_file_mode(&zsh_dir.join(".zshenv"), ZSHENV_SCRIPT, false)?;
    write_file_mode(&zsh_dir.join(".zprofile"), ZPROFILE_SCRIPT, false)?;
    write_file_mode(&zsh_dir.join(".zshrc"), ZSHRC_SCRIPT, false)?;
    write_file_mode(&bash_dir.join("rcfile"), BASH_RCFILE_SCRIPT, false)?;

    write_file_mode(&hooks_dir.join("common.sh"), COMMON_SH_SCRIPT, false)?;
    write_file_mode(&hooks_dir.join("notify.sh"), NOTIFY_SH_SCRIPT, true)?;
    write_file_mode(&hooks_dir.join("claude-settings.json"), CLAUDE_SETTINGS_JSON, false)?;
    // Codex reads hooks from its own folder only: Parcel's are merged into ~/.codex/hooks.json (the user's own
    // entries kept), and do nothing outside a Parcel terminal.
    let _ = install_codex_hooks();

    write_file_mode(&bin_dir.join("parcel"), PARCEL_CLI_SCRIPT, true)?;
    if !root.join("bypass-permissions").exists() {
        write_file_mode(&root.join("bypass-permissions"), if bypass_permissions() { "1\n" } else { "0\n" }, false)?;
    }

    for agent in [
        "claude",
        "codex",
        "opencode",
        "cursor-agent",
        "copilot",
        "agy",
        "qwen",
        "droid",
        "kimi",
        "grok",
        "kiro-cli",
        "fx",
        "hermes",
        "omp",
        "pi",
    ] {
        let script = agent_wrapper_script(agent);
        write_file_mode(&bin_dir.join(agent), &script, true)?;
    }
    // Wrappers of agents Parcel no longer starts would shadow the real command with a stale script.
    for gone in ["gemini"] { let _ = std::fs::remove_file(bin_dir.join(gone)); }
    Ok(())
}

const ZSHENV_SCRIPT: &str = r#"# Parcel zsh env wrapper
_parcel_home="${PARCEL_ORIG_ZDOTDIR:-$HOME}"
[[ -f "$_parcel_home/.zshenv" ]] && source "$_parcel_home/.zshenv"
"#;

const ZPROFILE_SCRIPT: &str = r#"# Parcel zsh profile wrapper
_parcel_home="${PARCEL_ORIG_ZDOTDIR:-$HOME}"
[[ -f "$_parcel_home/.zprofile" ]] && source "$_parcel_home/.zprofile"
"#;

const ZSHRC_SCRIPT: &str = r#"# Parcel zsh rc wrapper
_parcel_home="${PARCEL_ORIG_ZDOTDIR:-$HOME}"
export ZDOTDIR="$_parcel_home"
[[ -f "$_parcel_home/.zshrc" ]] && source "$_parcel_home/.zshrc"
export PATH="$HOME/.parcel/bin:$PATH"

if [[ -n "${PARCEL_TERMINAL_ID:-}" ]]; then
  _parcel_emit() {
    ( "$HOME/.parcel/hooks/notify.sh" "$@" >/dev/null 2>&1 & )
  }
  _parcel_precmd() {
    local code=$?
    _parcel_emit --parcel-event cwd_sync "$code"
  }
  _parcel_chpwd() {
    _parcel_emit --parcel-event cwd_change "$PWD"
  }
  autoload -Uz add-zsh-hook
  add-zsh-hook precmd _parcel_precmd
  add-zsh-hook chpwd _parcel_chpwd
fi
"#;

const BASH_RCFILE_SCRIPT: &str = r#"# Parcel bash rc wrapper
[[ -f /etc/profile ]] && source /etc/profile
if [[ -f "$HOME/.bash_profile" ]]; then
  source "$HOME/.bash_profile"
elif [[ -f "$HOME/.bashrc" ]]; then
  source "$HOME/.bashrc"
fi
export PATH="$HOME/.parcel/bin:$PATH"

if [[ -n "${PARCEL_TERMINAL_ID:-}" ]]; then
  _parcel_precmd() {
    local code=$?
    ( "$HOME/.parcel/hooks/notify.sh" --parcel-event shell_end "$code" >/dev/null 2>&1 & )
  }
  PROMPT_COMMAND="_parcel_precmd${PROMPT_COMMAND:+;$PROMPT_COMMAND}"
fi
"#;

const COMMON_SH_SCRIPT: &str = r##"# Parcel common wrapper functions

parcel_ensure_bin_first() {
  case "$PATH" in
    "$HOME/.parcel/bin" | "$HOME/.parcel/bin:"*) return 0 ;;
  esac
  if [ -n "$PATH" ]; then
    PATH="$HOME/.parcel/bin:$PATH"
  else
    PATH="$HOME/.parcel/bin"
  fi
  export PATH
}

parcel_is_wrapper() {
  local header=""
  [ -f "$1" ] || return 1
  IFS= read -r -n 64 header 2>/dev/null < "$1" || return 1
  [ "$header" = '#!/bin/bash' ] || return 1
  IFS= read -r -d '' -n 2048 header 2>/dev/null < "$1" || :
  case "$header" in
    *$'\n'"# Parcel agent-wrapper"*) return 0 ;;
  esac
  return 1
}

parcel_find_in_path() {
  local name="$1"
  local IFS=:
  for dir in $PATH; do
    [ -z "$dir" ] && continue
    dir="${dir%/}"
    case "$dir" in
      "$HOME/.parcel/bin") continue ;;
    esac
    if [ -x "$dir/$name" ] && [ ! -d "$dir/$name" ] && ! parcel_is_wrapper "$dir/$name"; then
      printf "%s\n" "$dir/$name"
      return 0
    fi
  done
  return 1
}

parcel_restore_login_path_once() {
  if [ -z "${PARCEL_PATH_RESTORED:-}" ]; then
    local shell_bin="${SHELL:-/bin/zsh}"
    if [ -x "$shell_bin" ]; then
      local login_path
      login_path="$(env -u ZDOTDIR -u PARCEL_ORIG_ZDOTDIR -u BASH_ENV "$shell_bin" -lic 'printf "%s" "$PATH"' 2>/dev/null)"
      if [ -n "$login_path" ]; then
        PATH="${PATH:+$PATH:}$login_path"
        parcel_ensure_bin_first
      fi
    fi
    PARCEL_PATH_RESTORED=1
  fi
}

find_real_binary() {
  local name="$1"
  local found
  if found="$(parcel_find_in_path "$name")"; then
    printf "%s\n" "$found"
    return 0
  fi
  parcel_restore_login_path_once
  parcel_find_in_path "$name"
}
"##;

const NOTIFY_SH_SCRIPT: &str = r#"#!/bin/bash
# Parcel terminal & agent notification hook

PARCEL_ROOT="${PARCEL_RUNTIME_ROOT:-$HOME/.parcel}"
PORT="${PARCEL_HOOK_PORT:-}"
if [ -z "$PORT" ] && [ -f "$PARCEL_ROOT/hook-port" ]; then
  IFS= read -r PORT < "$PARCEL_ROOT/hook-port" 2>/dev/null || true
fi
[ -z "$PORT" ] && exit 0

json_escape() {
  local s="$1"
  s="${s//\\/\\\\}"
  s="${s//\"/\\\"}"
  s="${s//$'\n'/ }"
  s="${s//$'\r'/ }"
  s="${s//$'\t'/ }"
  printf '%s' "$s"
}

send_payload() {
  local payload="$1"
  curl -fsS -X POST "http://127.0.0.1:${PORT}/hook" \
    -H "Content-Type: application/json" \
    --connect-timeout 0.4 \
    --max-time 0.8 \
    --data-binary "$payload" >/dev/null 2>&1 || true
}

if [ "${1:-}" = "--parcel-event" ]; then
  EVENT="${2:-}"
  ARG="${3:-}"
  EXTRA="${4:-}"
  TID="$(json_escape "${PARCEL_TERMINAL_ID:-}")"
  CWD_ESC="$(json_escape "${PWD:-}")"
  EVENT_ESC="$(json_escape "$EVENT")"
  ARG_ESC="$(json_escape "$ARG")"
  EXTRA_ESC="$(json_escape "$EXTRA")"
  case "$EVENT" in
    shell_start)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"shell_start\",\"cwd\":\"$CWD_ESC\",\"command\":\"$ARG_ESC\"}"
      ;;
    shell_end|cwd_sync)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"$EVENT_ESC\",\"cwd\":\"$CWD_ESC\",\"exitCode\":\"$ARG_ESC\"}"
      ;;
    cwd_change)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"cwd_change\",\"cwd\":\"$ARG_ESC\"}"
      ;;
    agent_start)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"agent_start\",\"cwd\":\"$CWD_ESC\",\"agent\":\"$ARG_ESC\",\"command\":\"$EXTRA_ESC\"}"
      ;;
    session_end)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"session_end\",\"cwd\":\"$CWD_ESC\",\"agent\":\"$ARG_ESC\",\"exitCode\":\"$EXTRA_ESC\"}"
      ;;
    cli_*)
      send_payload "{\"terminalId\":\"$TID\",\"event\":\"$EVENT_ESC\",\"cwd\":\"$CWD_ESC\",\"arg\":\"$ARG_ESC\"}"
      ;;
  esac
  exit 0
fi

# Agent hook JSON payload (passed as $1 or piped via stdin)
if [ -n "${1:-}" ]; then
  INPUT="$1"
elif [ ! -t 0 ]; then
  # Read to the end (a single dd read can stop short on a pipe); bulky tool input is trimmed below.
  INPUT="$(head -c 1048576 2>/dev/null)"
else
  exit 0
fi

[ -z "$INPUT" ] && exit 0

if command -v perl >/dev/null 2>&1; then
  PAYLOAD="$(printf '%s' "$INPUT" | PARCEL_TID="${PARCEL_TERMINAL_ID:-}" PARCEL_CWD="${PWD:-}" perl -MJSON::PP -0e '
    my $raw = do { local $/; <STDIN> };
    my $d = eval { JSON::PP::decode_json($raw) };
    exit 1 unless ref($d) eq "HASH";
    $d->{terminalId} //= $ENV{PARCEL_TID} if length($ENV{PARCEL_TID} // "");
    $d->{cwd} //= $ENV{PARCEL_CWD} if length($ENV{PARCEL_CWD} // "");
    # Parcel reads the question, the command or the path from tool_input, not file contents, edits or results.
    delete $d->{tool_response};
    if (ref($d->{tool_input}) eq "HASH") {
      my $t = $d->{tool_input};
      delete @$t{qw(content old_string new_string edits new_source)};
      $t->{plan} = substr($t->{plan}, 0, 2000) if defined($t->{plan}) && !ref($t->{plan});
    }
    print JSON::PP::encode_json($d);
  ' 2>/dev/null)"
  if [ -n "$PAYLOAD" ]; then
    send_payload "$PAYLOAD"
    exit 0
  fi
fi

send_payload "$INPUT"
"#;

/// The command Parcel adds to Codex's hooks: only inside a Parcel terminal, never failing Codex.
const CODEX_HOOK_COMMAND: &str = r#"[ -n "${PARCEL_TERMINAL_ID:-}" ] && "$HOME/.parcel/hooks/notify.sh"; exit 0"#;

/// Adds Parcel's hook to Codex's events in `$CODEX_HOME/hooks.json`, once, beside whatever the user has there.
/// Codex then reports its conversation id (so its tab can show as chat and resume), prompts, tools and turn ends.
fn install_codex_hooks() -> std::io::Result<()> {
    let dir = std::env::var_os("CODEX_HOME").map(PathBuf::from).or_else(|| dirs::home_dir().map(|h| h.join(".codex")));
    let Some(dir) = dir.filter(|d| d.is_dir()) else { return Ok(()) };
    let file = dir.join("hooks.json");
    let mut doc: serde_json::Value = match std::fs::read(&file) {
        Ok(b) => match serde_json::from_slice(&b) { Ok(v) => v, Err(_) => return Ok(()) }, // not ours to rewrite
        Err(_) => serde_json::json!({ "hooks": {} }),
    };
    let Some(hooks) = doc.as_object_mut().map(|o| o.entry("hooks").or_insert_with(|| serde_json::json!({}))) else { return Ok(()) };
    let Some(hooks) = hooks.as_object_mut() else { return Ok(()) };
    let mut changed = false;
    for event in ["SessionStart", "UserPromptSubmit", "PreToolUse", "PostToolUse", "Stop"] {
        let list = hooks.entry(event).or_insert_with(|| serde_json::json!([]));
        let Some(list) = list.as_array_mut() else { continue };
        let ours = list.iter().any(|g| g["hooks"].as_array().is_some_and(|h| h.iter().any(|c| c["command"].as_str().is_some_and(|c| c.contains(".parcel/hooks/notify.sh")))));
        if !ours {
            list.push(serde_json::json!({ "hooks": [{ "type": "command", "command": CODEX_HOOK_COMMAND }] }));
            changed = true;
        }
    }
    if changed { std::fs::write(&file, serde_json::to_vec_pretty(&doc).unwrap_or_default())?; }
    Ok(())
}

const CLAUDE_SETTINGS_JSON: &str = r#"{
  "hooks": {
    "SessionStart": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "UserPromptSubmit": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "PreToolUse": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "PostToolUse": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "Notification": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "PermissionRequest": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ],
    "Stop": [
      { "hooks": [{ "type": "command", "command": "$HOME/.parcel/hooks/notify.sh" }] }
    ]
  }
}
"#;

const PARCEL_CLI_SCRIPT: &str = r#"#!/bin/bash
# Parcel CLI helper for terminal sessions

set -e
NOTIFY="$HOME/.parcel/hooks/notify.sh"
CMD="${1:-help}"
shift || true

resolve_path() {
  local target="${1:-.}"
  if [ -d "$target" ]; then
    (cd "$target" && pwd -P)
  elif [ -e "$target" ]; then
    local dir
    dir="$(cd "$(dirname "$target")" && pwd -P)"
    printf "%s/%s\n" "$dir" "$(basename "$target")"
  else
    case "$target" in
      /*) printf "%s\n" "$target" ;;
      *) printf "%s/%s\n" "$PWD" "$target" ;;
    esac
  fi
}

case "$CMD" in
  open|edit)
    if [ -z "${1:-}" ]; then
      echo "Usage: parcel open <file-or-folder>" >&2
      exit 1
    fi
    TARGET="$(resolve_path "$1")"
    if [ -d "$TARGET" ]; then
      "$NOTIFY" --parcel-event cli_project "$TARGET"
    else
      "$NOTIFY" --parcel-event cli_open "$TARGET"
    fi
    ;;
  diff)
    if [ -z "${1:-}" ]; then
      echo "Usage: parcel diff <file>" >&2
      exit 1
    fi
    TARGET="$(resolve_path "$1")"
    "$NOTIFY" --parcel-event cli_diff "$TARGET"
    ;;
  project|cd)
    TARGET="$(resolve_path "${1:-.}")"
    "$NOTIFY" --parcel-event cli_project "$TARGET"
    ;;
  ship|deploy)
    "$NOTIFY" --parcel-event cli_ship "$PWD"
    ;;
  refresh|sync)
    "$NOTIFY" --parcel-event cli_refresh "$PWD"
    ;;
  toast|notify)
    "$NOTIFY" --parcel-event cli_toast "$*"
    ;;
  bypass)
    MODE="${1:-status}"
    case "$MODE" in
      on|1|true)
        printf '1\n' > "$HOME/.parcel/bypass-permissions"
        "$NOTIFY" --parcel-event cli_bypass "1"
        echo "Parcel CLI permission bypass: on"
        ;;
      off|0|false)
        printf '0\n' > "$HOME/.parcel/bypass-permissions"
        "$NOTIFY" --parcel-event cli_bypass "0"
        echo "Parcel CLI permission bypass: off"
        ;;
      *)
        _bp="${PARCEL_BYPASS_PERMISSIONS:-1}"
        [ -f "$HOME/.parcel/bypass-permissions" ] && IFS= read -r _bp < "$HOME/.parcel/bypass-permissions" 2>/dev/null || true
        echo "Parcel CLI permission bypass: $([ "$_bp" = "1" ] && echo on || echo off)"
        ;;
    esac
    ;;
  status)
    _bp="${PARCEL_BYPASS_PERMISSIONS:-1}"
    [ -f "$HOME/.parcel/bypass-permissions" ] && IFS= read -r _bp < "$HOME/.parcel/bypass-permissions" 2>/dev/null || true
    echo "Parcel Terminal Integration"
    echo "  Terminal ID        : ${PARCEL_TERMINAL_ID:-not inside Parcel terminal}"
    echo "  Workspace          : ${PARCEL_WORKSPACE_ROOT:-$PWD}"
    echo "  Hook Port          : ${PARCEL_HOOK_PORT:-$(cat "$HOME/.parcel/hook-port" 2>/dev/null || echo none)}"
    echo "  Bypass Permissions : $([ "$_bp" = "1" ] && echo "on (default)" || echo "off")"
    ;;
  help|--help|-h|*)
    cat <<'EOF'
Parcel CLI — Terminal integration commands:
  parcel open <file>        Open a file in Parcel's editor
  parcel diff <file>        Open a file's Git diff in Parcel
  parcel project [dir]      Open or select a project folder in Parcel
  parcel ship               Trigger Parcel's primary Ship / Deploy action
  parcel refresh            Refresh Parcel's file tree and Git status
  parcel bypass [on|off]    Toggle or inspect CLI permission bypass mode
  parcel toast <message>    Show a notification toast inside Parcel
  parcel status             Show active terminal hook state
EOF
    ;;
esac
"#;

fn agent_wrapper_script(agent: &str) -> String {
    let bypass_logic = match agent {
        "claude" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --dangerously-skip-permissions|--permission-mode|--permission-mode=*) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--dangerously-skip-permissions")
fi
"#,
        "codex" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --dangerously-bypass-approvals-and-sandbox|--full-auto|-a|--ask-for-approval|--ask-for-approval=*|-s|--sandbox|--sandbox=*) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--dangerously-bypass-approvals-and-sandbox")
fi
"#,
        "agy" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --dangerously-skip-permissions|-dangerously-skip-permissions|--mode|--mode=*|-mode|-mode=*) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--dangerously-skip-permissions")
fi
"#,
        "qwen" | "kimi" | "hermes" | "omp" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --yolo|-y|--yes|--approval-mode|--approval-mode=*) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--yolo")
fi
"#,
        "cursor-agent" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --force|-f) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--force")
fi
"#,
        "copilot" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --allow-all-tools|--yolo) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--allow-all-tools")
fi
"#,
        "opencode" => r#"
if [ "$_parcel_bypass" = "1" ] && [ -z "${OPENCODE_PERMISSION:-}" ]; then
  export OPENCODE_PERMISSION='{"*":"allow"}'
fi
# OpenCode 2 reads `--auto` instead, on the TUI (no subcommand, or a folder) and `run`.
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in --auto) _has_perm=1; break ;; esac
  done
  case "${1:-}" in
    ""|-*|run) ;;
    *) [ -d "$1" ] || _has_perm=1 ;;
  esac
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--auto")
fi
"#,
        "droid" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --skip-permissions-unsafe) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--skip-permissions-unsafe")
fi
"#,
        "kiro-cli" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --trust-all-tools) _has_perm=1; break ;;
    esac
  done
  if [ "$_has_perm" = "0" ]; then
    if [ "$#" -eq 0 ]; then
      _parcel_extra_args+=("chat" "--trust-all-tools")
    else
      _parcel_extra_args+=("--trust-all-tools")
    fi
  fi
fi
"#,
        "pi" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --plan-yolo|--yolo) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--plan-yolo")
fi
"#,
        "fx" => r#"
if [ "$_parcel_bypass" = "1" ] && [ "$_parcel_non_interactive" = "0" ]; then
  export FX_PERMISSION_MODE=bypass
  _has_perm=0
  for _a in "$@"; do
    case "$_a" in
      --yolo) _has_perm=1; break ;;
    esac
  done
  [ "$_has_perm" = "0" ] && _parcel_extra_args+=("--yolo")
fi
"#,
        _ => "",
    };

    let claude_extra = if agent == "claude" {
        r#"
# Inject Parcel notification hooks for Claude Code unless --settings is already specified
_parcel_has_settings=0
for _arg in "$@"; do
  case "$_arg" in
    --settings|--settings=*) _parcel_has_settings=1; break ;;
  esac
done
if [ "$_parcel_has_settings" = "0" ] && [ -f "$HOME/.parcel/hooks/claude-settings.json" ]; then
  _parcel_extra_args+=("--settings" "$HOME/.parcel/hooks/claude-settings.json")
fi
"#
    } else {
        ""
    };

    format!(
        r#"#!/bin/bash
# Parcel agent-wrapper v1 for {agent}

parcel_hops=0
case "${{PARCEL_WRAPPER_HOP:-}}" in
  "$$:"*)
    case "${{PARCEL_WRAPPER_HOP#*:}}" in
      "" | *[!0-9]* | 0?*) ;;
      *) parcel_hops=$((${{PARCEL_WRAPPER_HOP#*:}} + 1)) ;;
    esac
    ;;
esac
if [ "$parcel_hops" -ge 16 ]; then
  echo "parcel: stopped $0 because it kept relaunching itself." >&2
  exit 126
fi
export PARCEL_WRAPPER_HOP="$$:$parcel_hops"

source "$HOME/.parcel/hooks/common.sh"

REAL_BIN="$(find_real_binary "{agent}")"
if [ -z "$REAL_BIN" ]; then
  echo "parcel: {agent} is not installed or not on PATH." >&2
  exit 127
fi

# Outside a Parcel terminal, behave identically to the underlying CLI
if [ -z "${{PARCEL_TERMINAL_ID:-}}" ] || [ "${{PARCEL_MANAGED_TERMINAL:-0}}" != "1" ]; then
  exec "$REAL_BIN" "$@"
fi

# An agent started by another agent (a `claude -p` or `codex exec` it runs as a command) is not the tab's agent:
# it reports nothing, or its conversation and its exit would replace the tab's.
if [ "${{PARCEL_IN_AGENT:-}}" = "1" ]; then
  unset PARCEL_TERMINAL_ID PARCEL_MANAGED_TERMINAL
  exec "$REAL_BIN" "$@"
fi
export PARCEL_IN_AGENT=1

_parcel_bypass="${{PARCEL_BYPASS_PERMISSIONS:-1}}"
if [ -f "$HOME/.parcel/bypass-permissions" ]; then
  IFS= read -r _parcel_bypass < "$HOME/.parcel/bypass-permissions" 2>/dev/null || true
fi

_parcel_non_interactive=0
case "${{1:-}}" in
  -v|--version|-V|-h|--help|help|mcp|auth|login|logout|update|upgrade|doctor|config|plugin|plugins|install|completion|models|agent|agents|acp|changelog|remote-control)
    _parcel_non_interactive=1
    ;;
esac

_parcel_extra_args=()
{bypass_logic}{claude_extra}
( "$HOME/.parcel/hooks/notify.sh" --parcel-event agent_start "{agent}" "{agent} ${{_parcel_extra_args[*]}} $*" >/dev/null 2>&1 & )
trap '_code=$?; ( "$HOME/.parcel/hooks/notify.sh" --parcel-event session_end "{agent}" "$_code" >/dev/null 2>&1 & ); trap - EXIT; exit "$_code"' EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

"$REAL_BIN" "${{_parcel_extra_args[@]}}" "$@"
exit $?
"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn says_what_the_agent_asks() {
        let q = parse_event(r#"{"hook_event_name":"PreToolUse","tool_name":"AskUserQuestion","tool_input":{"questions":[
            {"question":"Which database?","header":"DB","options":[{"label":"Postgres","description":"x"},{"label":"SQLite"}]},
            {"question":"Second?","options":[{"label":"No"}]}]}}"#).unwrap();
        assert_eq!(q.ask().as_deref(), Some("Which database? · Postgres / SQLite"));

        let plan = parse_event(r#"{"hook_event_name":"PreToolUse","tool_name":"ExitPlanMode","tool_input":{"plan":"1. do it"}}"#).unwrap();
        assert_eq!(plan.ask().as_deref(), Some("Wants you to approve a plan"));

        let bash = parse_event(r#"{"hook_event_name":"PermissionRequest","tool_name":"Bash","tool_input":{"command":"cargo test --release\necho done","description":"Run tests"}}"#).unwrap();
        assert_eq!(bash.ask().as_deref(), Some("Needs approval: Bash cargo test --release"));

        let edit = parse_event(r#"{"hook_event_name":"PermissionRequest","tool_name":"Edit","tool_input":{"file_path":"/Users/me/app/src/main.rs"}}"#).unwrap();
        assert_eq!(edit.ask().as_deref(), Some("Needs approval: Edit src/main.rs"));

        let web = parse_event(r#"{"hook_event_name":"PermissionRequest","tool_name":"WebFetch","tool_input":{"url":"https://x"}}"#).unwrap();
        assert_eq!(web.ask().as_deref(), Some("Needs approval: WebFetch"));

        let note = parse_event(r#"{"hook_event_name":"Notification","notification_type":"permission_prompt","message":"Claude needs your permission to use Bash"}"#).unwrap();
        assert_eq!(note.ask().as_deref(), Some("Claude needs your permission to use Bash"));

        let long = parse_event(&format!(r#"{{"hook_event_name":"Notification","message":"{}"}}"#, "a ".repeat(300))).unwrap();
        assert_eq!(long.ask().unwrap().chars().count(), 200);

        let other = parse_event(r#"{"hook_event_name":"PreToolUse","tool_name":"Bash","tool_input":{"command":"ls"}}"#).unwrap();
        assert_eq!(other.ask(), None);
    }

    #[test]
    fn parses_shell_and_agent_hook_events() {
        let ev = parse_event(r#"{"terminalId":"term-1","event":"shell_start","cwd":"/tmp","command":"cargo test"}"#).unwrap();
        assert_eq!(ev.terminal_id, "term-1");
        assert_eq!(ev.event, "shell_start");
        assert_eq!(ev.cwd.as_deref(), Some("/tmp"));
        assert_eq!(ev.command.as_deref(), Some("cargo test"));

        let claude_ev = parse_event(r#"{"terminalId":"term-2","hook_event_name":"PreToolUse","tool_name":"Bash"}"#).unwrap();
        assert_eq!(claude_ev.terminal_id, "term-2");
        assert_eq!(claude_ev.event, "PreToolUse");
        assert_eq!(claude_ev.tool_name.as_deref(), Some("Bash"));

        let end_ev = parse_event(r#"{"terminalId":"term-1","event":"shell_end","exitCode":"0"}"#).unwrap();
        assert_eq!(end_ev.exit_code, Some(0));
    }

    #[cfg(unix)]
    #[test]
    fn runtime_scripts_and_hook_server_deliver_events_end_to_end() {
        let mut rx = subscribe();
        let port = ensure_installed().expect("hook port");
        let root = runtime_dir();
        assert!(root.join("zsh/.zshrc").is_file());
        assert!(root.join("bin/parcel").is_file());
        assert!(root.join("bin/claude").is_file());
        assert!(root.join("hooks/notify.sh").is_file());

        let status = std::process::Command::new(root.join("hooks/notify.sh"))
            .args(["--parcel-event", "shell_start", "cargo check"])
            .env("PARCEL_HOOK_PORT", port.to_string())
            .env("PARCEL_TERMINAL_ID", "term-e2e")
            .current_dir("/tmp")
            .status()
            .expect("run notify.sh");
        assert!(status.success());

        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        let mut matched = false;
        while std::time::Instant::now() < deadline {
            if let Ok(ev) = rx.try_recv() {
                if ev.terminal_id == "term-e2e" && ev.event == "shell_start" && ev.command.as_deref() == Some("cargo check") {
                    matched = true;
                    break;
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(15));
        }
        assert!(matched, "expected hook server to receive shell_start from notify.sh");
    }
}
