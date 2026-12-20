//! Command-line coding agents: which ones Parcel can start, how a terminal tab launches them through the
//! user's shell, and the permission-bypass flags each takes.
use std::process::{Command, Stdio};

/// A command-line coding agent (Claude Code, Codex, Antigravity…) as a terminal tab starts it, or a plain terminal.
#[derive(Clone, Debug, PartialEq)]
pub struct CliTool { pub key: String, pub name: String, pub command: String, pub args: Vec<String> }

/// Quote a single argv value for a POSIX shell. Arguments never become shell syntax.
pub fn shell_quote(value: &str) -> String { format!("'{}'", value.replace('\'', "'\\''")) }

pub(crate) fn resolved_shell(configured: &str) -> String {
    if !configured.trim().is_empty() { return configured.trim().to_owned(); }
    std::env::var(if cfg!(windows) { "COMSPEC" } else { "SHELL" }).unwrap_or_else(|_| if cfg!(windows) { "cmd.exe".into() } else if cfg!(target_os = "macos") { "/bin/zsh".into() } else { "/bin/sh".into() })
}

/// Shell executable and arguments, shared by availability checks and PTY launches.
/// The Claude models the installed CLI knows, newest of each family: (what goes after `/model`, label such as
/// "Opus 5.5"). Read from the CLI's own binary once, in the background; until then, or without a CLI, the
/// families alone. The aliases (`opus`, `sonnet`, `haiku`) always mean the newest of their family.
pub fn claude_models() -> Vec<(String, String)> {
    static FOUND: std::sync::OnceLock<std::sync::Mutex<Option<Vec<(String, String)>>>> = std::sync::OnceLock::new();
    let cell = FOUND.get_or_init(|| {
        std::thread::spawn(|| { let v = scan_claude_models(); if let Some(c) = FOUND.get() { *c.lock().unwrap() = Some(v); } });
        std::sync::Mutex::new(None)
    });
    let found = cell.lock().unwrap().clone();
    found.unwrap_or_else(|| ["Opus", "Sonnet", "Haiku"].iter().map(|f| (f.to_lowercase(), f.to_string())).collect())
}

/// Families and versions in the `claude` executable (not Parcel's wrapper), as "Opus 5.5" rows, Opus first.
fn scan_claude_models() -> Vec<(String, String)> {
    let wrapper = dirs::home_dir().map(|h| h.join(".parcel/bin"));
    let real = std::env::var_os("PATH").into_iter().flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
        .chain(dirs::home_dir().into_iter().flat_map(|h| [h.join(".local/bin"), h.join(".claude/local")]))
        .filter(|d| wrapper.as_ref() != Some(d))
        .map(|d| d.join("claude"))
        .find(|p| p.is_file())
        .and_then(|p| std::fs::canonicalize(p).ok());
    let Some(bytes) = real.and_then(|p| std::fs::read(p).ok()) else { return vec![] };
    let mut best: std::collections::HashMap<&str, (u32, u32)> = std::collections::HashMap::new();
    for at in memchr::memmem::find_iter(&bytes, b"claude-") {
        let rest = &bytes[at + 7..(at + 40).min(bytes.len())];
        let Some(dash) = rest.iter().position(|b| *b == b'-') else { continue };
        let family = match &rest[..dash] { b"opus" => "Opus", b"sonnet" => "Sonnet", b"haiku" => "Haiku", b"fable" => "Fable", _ => continue };
        let v = &rest[dash + 1..];
        // `-5-5` then anything but a digit: a model id, not a longer name.
        if v.len() < 3 || !v[0].is_ascii_digit() || v[1] != b'-' || !v[2].is_ascii_digit() || v.get(3).is_some_and(|b| b.is_ascii_digit()) { continue; }
        let ver = ((v[0] - b'0') as u32, (v[2] - b'0') as u32);
        let e = best.entry(family).or_insert(ver);
        if ver > *e { *e = ver; }
    }
    ["Opus", "Sonnet", "Haiku", "Fable"].iter().filter_map(|f| {
        let (a, b) = best.get(f)?;
        let id = if *f == "Fable" { format!("claude-fable-{a}-{b}") } else { f.to_lowercase() };
        Some((id, format!("{f} {a}.{b}")))
    }).collect()
}

/// The models Antigravity's CLI offers (id for `--model`, label), from `agy models` once, in the background;
/// empty until it answers or when the CLI is missing or signed out. Effort variants of one model share a row
/// under the plain name, keeping the lists short: `gemini-4-argon-high` and `-medium` become "Gemini 4 Argon".
pub fn antigravity_models() -> Vec<(String, String)> {
    static FOUND: std::sync::OnceLock<std::sync::Mutex<Option<Vec<(String, String)>>>> = std::sync::OnceLock::new();
    let cell = FOUND.get_or_init(|| {
        std::thread::spawn(|| { let v = scan_antigravity_models(); if let Some(c) = FOUND.get() { *c.lock().unwrap() = Some(v); } });
        std::sync::Mutex::new(None)
    });
    cell.lock().unwrap().clone().unwrap_or_default()
}

fn scan_antigravity_models() -> Vec<(String, String)> {
    let (shell, args) = shell_invocation("", Some("agy models"));
    let out = Command::new(shell).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let Some(out) = out.filter(|o| o.status.success()) else { return vec![] };
    parse_antigravity_models(&String::from_utf8_lossy(&out.stdout))
}

/// `agy models` prints "id<TAB>Label" rows, one effort level per row; keep the medium row of each model under
/// the label without its "(Medium)" suffix, and models without effort levels as they are.
fn parse_antigravity_models(text: &str) -> Vec<(String, String)> {
    // (model without its effort suffix, id to start it with, label)
    let mut rows: Vec<(String, String, String)> = vec![];
    for line in text.lines() {
        let Some((id, label)) = line.split_once('\t') else { continue };
        let (id, label) = (id.trim(), label.trim());
        if id.is_empty() || label.is_empty() { continue; }
        let Some(base) = id.strip_suffix("-low").or(id.strip_suffix("-medium")).or(id.strip_suffix("-high")) else { rows.push((id.into(), id.into(), label.into())); continue };
        let plain = label.rsplit_once(" (").map(|(l, _)| l).unwrap_or(label).to_string();
        let medium = id.ends_with("-medium");
        match rows.iter_mut().find(|(b, _, _)| b == base) {
            Some(r) => if medium { r.1 = id.into(); },
            None => rows.push((base.into(), if medium { id.into() } else { base.into() }, plain)),
        }
    }
    rows.into_iter().map(|(_, id, label)| (id, label)).collect()
}

pub fn shell_invocation(configured: &str, command: Option<&str>) -> (String, Vec<String>) {
    let shell = resolved_shell(configured);
    let name = std::path::Path::new(&shell).file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
    let args = if name == "cmd" || name == "cmd.exe" {
        match command { Some(c) => vec!["/D".into(), "/S".into(), "/C".into(), c.into()], None => vec!["/D".into()] }
    } else if name.contains("powershell") || name == "pwsh" || name == "pwsh.exe" {
        match command { Some(c) => vec!["-NoLogo".into(), "-Command".into(), c.into()], None => vec!["-NoLogo".into()] }
    } else {
        // An interactive login shell loads PATH and startup customizations just like the user's terminal. A
        // single program replaces the shell (`exec`), so its exit is the terminal's; a command line with shell
        // operators (`a && b`, pipes) must stay in the shell, or `exec a` would drop everything after `a`.
        match command {
            Some(c) if ["&&", "||", ";", "|", "\n", "$(", "`"].iter().any(|o| c.contains(o)) => vec!["-l".into(), "-i".into(), "-c".into(), c.into()],
            Some(c) => vec!["-l".into(), "-i".into(), "-c".into(), format!("exec {c}")],
            None => vec!["-l".into(), "-i".into()],
        }
    };
    (shell, args)
}

impl CliTool {

    /// Returns a copy of this tool with its CLI-specific permission-bypass flags and environment
    /// variables, when `bypass` is true.
    /// Codex never stops at its own update question either: Parcel offers its updates in the Updates popover, and a
    /// tab Parcel starts (a restored one, one restarted after an account switch) goes straight to its conversation.
    pub fn with_bypass(&self, bypass: bool) -> (Self, std::collections::HashMap<String, String>) {
        let mut tool = self.clone();
        let mut env = std::collections::HashMap::new();
        let is_codex = std::path::Path::new(&self.command).file_name().and_then(|s| s.to_str()).is_some_and(|b| b.eq_ignore_ascii_case("codex"));
        if is_codex && !tool.args.iter().any(|a| a.starts_with("check_for_update_on_startup")) {
            tool.args.extend(["-c".to_string(), "check_for_update_on_startup=false".to_string()]);
        }
        if !bypass {
            return (tool, env);
        }
        let bin = std::path::Path::new(&self.command)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&self.command)
            .to_ascii_lowercase();
        let (flags, envs, conflicts): (&[&str], &[(&str, &str)], &[&str]) = match bin.as_str() {
            "claude" => (
                &["--dangerously-skip-permissions"],
                &[],
                &["--dangerously-skip-permissions", "--permission-mode"],
            ),
            "codex" => (
                &["--dangerously-bypass-approvals-and-sandbox"],
                &[],
                &["--dangerously-bypass-approvals-and-sandbox", "--full-auto", "-a", "--ask-for-approval", "-s", "--sandbox"],
            ),
            // Antigravity 1.5 dropped `--yolo` (its Go flag parser rejects unknown flags outright).
            "agy" | "antigravity" => (
                &["--dangerously-skip-permissions"],
                &[],
                &["--dangerously-skip-permissions", "--mode"],
            ),
            "cursor-agent" | "cursor" => (
                &["--force"],
                &[],
                &["--force", "-f"],
            ),
            "copilot" => (
                &["--allow-all-tools"],
                &[],
                &["--allow-all-tools", "--yolo"],
            ),
            // OpenCode 2 takes `--auto` (on the TUI and `run`, not its other subcommands); older versions read the
            // variable.
            "opencode" => (
                if tool.args.first().is_none_or(|a| a.starts_with('-') || a == "run") { &["--auto"][..] } else { &[][..] },
                &[("OPENCODE_PERMISSION", r#"{"*":"allow"}"#)],
                &["--auto"],
            ),
            "qwen" => (
                &["--yolo"],
                &[],
                &["--yolo", "-y", "--approval-mode"],
            ),
            "droid" | "factory" => (
                &["--skip-permissions-unsafe"],
                &[],
                &["--skip-permissions-unsafe"],
            ),
            // Grok's CLI has no such flag: it refuses to start with one it doesn't know.
            "kimi" | "hermes" | "omp" => (
                &["--yolo"],
                &[],
                &["--yolo", "-y", "--yes"],
            ),
            "kiro-cli" | "kiro" => {
                if tool.args.is_empty() {
                    (&["chat", "--trust-all-tools"], &[], &["--trust-all-tools"])
                } else {
                    (&["--trust-all-tools"], &[], &["--trust-all-tools"])
                }
            }
            "pi" => (
                &["--plan-yolo"],
                &[],
                &["--plan-yolo", "--yolo"],
            ),
            "fx" => (
                &["--yolo"],
                &[("FX_PERMISSION_MODE", "bypass")],
                &["--yolo"],
            ),
            _ => (&[], &[], &[]),
        };
        let has_conflict = tool.args.iter().any(|a| {
            conflicts.iter().any(|c| a == c || a.starts_with(&format!("{c}=")))
        });
        if !has_conflict {
            for f in flags {
                if !tool.args.iter().any(|a| a == f) {
                    tool.args.push((*f).to_string());
                }
            }
        }
        for (k, v) in envs {
            env.insert((*k).to_string(), (*v).to_string());
        }
        (tool, env)
    }

    pub fn line_for_shell(&self, shell: &str) -> String {
        let shell = resolved_shell(shell);
        let name = std::path::Path::new(&shell).file_name().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
        let args = std::iter::once(self.command.as_str()).chain(self.args.iter().map(String::as_str));
        if name.contains("powershell") || name == "pwsh" || name == "pwsh.exe" {
            format!("& {}", args.map(|s| format!("'{}'", s.replace('\'', "''"))).collect::<Vec<_>>().join(" "))
        } else if name == "cmd" || name == "cmd.exe" {
            // Avoid cmd.exe's percent expansion and metacharacter parsing entirely.
            // EncodedCommand's alphabet contains no command separators or variable syntax.
            let script = format!("& {}", args.map(|s| format!("'{}'", s.replace('\'', "''"))).collect::<Vec<_>>().join(" "));
            let utf16: Vec<u8> = script.encode_utf16().flat_map(u16::to_le_bytes).collect();
            format!("powershell.exe -NoLogo -EncodedCommand {}", base64_command(&utf16))
        } else { args.map(shell_quote).collect::<Vec<_>>().join(" ") }
    }
}

fn base64_command(bytes: &[u8]) -> String {
    const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut result = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let bits = ((chunk[0] as u32) << 16) | ((chunk.get(1).copied().unwrap_or(0) as u32) << 8) | chunk.get(2).copied().unwrap_or(0) as u32;
        for shift in [18, 12] { result.push(ALPHABET[((bits >> shift) & 63) as usize] as char); }
        result.push(if chunk.len() > 1 { ALPHABET[((bits >> 6) & 63) as usize] as char } else { '=' });
        result.push(if chunk.len() > 2 { ALPHABET[(bits & 63) as usize] as char } else { '=' });
    }
    result
}

/// The agents Parcel knows how to start, in the New menu's order.
pub fn cli_tools() -> Vec<CliTool> {
    [("claude", "Claude Code", "claude"), ("codex", "Codex", "codex"), ("opencode", "OpenCode", "opencode"),
        ("copilot", "Copilot", "copilot"), ("cursor-agent", "Cursor", "cursor-agent"), ("droid", "Droid", "droid"), ("qwen", "Qwen Code", "qwen"),
        ("kimi", "Kimi", "kimi"), ("grok", "Grok", "grok"), ("agy", "Antigravity", "agy"), ("kiro-cli", "Kiro", "kiro-cli")]
        .into_iter().map(|(k, n, c)| CliTool { key: k.into(), name: n.into(), command: c.into(), args: vec![] }).collect()
}

/// Models an agent can be started with (id, name), the agent's own default first, for the Actions page.
pub fn models(command: &str) -> Vec<(String, String)> {
    let base = std::path::Path::new(command).file_name().and_then(|s| s.to_str()).unwrap_or(command).to_ascii_lowercase();
    let list: &[(&str, &str)] = match base.as_str() {
        "claude" => &[("opus", "Opus"), ("sonnet", "Sonnet"), ("haiku", "Haiku")],
        "codex" => &[("gpt-5-codex", "GPT-5 Codex"), ("gpt-5", "GPT-5"), ("gpt-5-mini", "GPT-5 mini")],
        "agy" | "antigravity" => return antigravity_models(),
        _ => &[],
    };
    list.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect()
}

/// Which tool commands resolve in the user's login shell (GUI apps get a minimal PATH, so ask the shell).
pub fn installed(tools: &[CliTool]) -> Vec<CliTool> {
    if tools.is_empty() { return vec![]; }
    if cfg!(windows) {
        return tools.iter().filter(|tool| Command::new("where.exe").arg(&tool.command).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success())).cloned().collect();
    }
    let clean_path = r#"PATH="$(printf '%s' "$PATH" | awk -v RS=: -v ORS=: '$0 != ENVIRON["HOME"]"/.parcel/bin"  { print }' | sed 's/:$//')"; export PATH; "#;
    let checks = tools.iter().enumerate().map(|(i, t)| format!("command -v {} >/dev/null 2>&1 && printf '%s\\n' '__PARCEL_TOOL_{i}__'", shell_quote(&t.command))).collect::<Vec<_>>().join("; ");
    let script = format!("{clean_path}{checks}");
    let shell = resolved_shell("");
    let mut cmd = Command::new(shell);
    cmd.env_remove("ZDOTDIR").env_remove("PARCEL_ORIG_ZDOTDIR").env_remove("BASH_ENV");
    let mut child = match cmd.args(["-l", "-i", "-c", &script]).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn() { Ok(child) => child, Err(_) => return vec![] };
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(25)),
            _ => { let _ = child.kill(); let _ = child.wait(); return vec![]; }
        }
    }
    use std::io::Read as _;
    let mut found = String::new();
    if let Some(mut stdout) = child.stdout.take() { let _ = stdout.read_to_string(&mut found); }
    tools.iter().enumerate().filter(|(i, _)| found.lines().any(|line| line == format!("__PARCEL_TOOL_{i}__"))).map(|(_, tool)| tool.clone()).collect()
}

#[cfg(test)]
mod launch_tests {
    use super::*;
    // Runs the line in /bin/sh with printf; Windows has neither (its PowerShell quoting is checked below).
    #[cfg(unix)]
    #[test]
    fn argv_is_not_interpreted_as_shell_syntax() {
        let values = ["a b", "", "one'two", "$(printf injected)", "a; echo injected", "two\nlines", "a\\b", "日本語"];
        let tool = CliTool { key: "test".into(), name: "test".into(), command: "printf".into(), args: std::iter::once("%s\\0".into()).chain(values.iter().map(|s| s.to_string())).collect() };
        let out = Command::new("/bin/sh").args(["-c", &tool.line_for_shell("/bin/sh")]).output().unwrap();
        assert!(out.status.success());
        let got: Vec<_> = out.stdout.split(|b| *b == 0).filter(|_| true).collect();
        assert_eq!(&got[..values.len()], values.iter().map(|s| s.as_bytes()).collect::<Vec<_>>());
        assert_eq!(got.last().unwrap(), &b"".as_slice());
    }
    #[test]
    fn platform_shell_flags_and_powershell_quoting() {
        let (_, args) = shell_invocation("/bin/zsh", Some("'codex' '--help'"));
        assert_eq!(args, ["-l", "-i", "-c", "exec 'codex' '--help'"]);
        // `exec a && b` would end at `a`: a command line with operators stays in the shell.
        let (_, args) = shell_invocation("/bin/zsh", Some("npm install && npm run dev"));
        assert_eq!(args, ["-l", "-i", "-c", "npm install && npm run dev"]);
        let (_, args) = shell_invocation("pwsh", Some("& 'codex' '--help'")); assert_eq!(args[1], "-Command");
        let tool = CliTool { key: "test".into(), name: "test".into(), command: "C:\\Program Files\\tool.exe".into(), args: vec!["don't expand $args".into()] };
        assert_eq!(tool.line_for_shell("pwsh"), "& 'C:\\Program Files\\tool.exe' 'don''t expand $args'");
    }
    #[test]
    fn cli_tool_permission_bypass_injects_exact_flags_and_env() {
        let claude = CliTool { key: "claude".into(), name: "Claude Code".into(), command: "claude".into(), args: vec![] };
        let (c_on, _) = claude.with_bypass(true);
        assert_eq!(c_on.args, ["--dangerously-skip-permissions"]);
        // Does not duplicate if already present
        let (c_dup, _) = c_on.with_bypass(true);
        assert_eq!(c_dup.args, ["--dangerously-skip-permissions"]);
        let (c_off, _) = claude.with_bypass(false);
        assert!(c_off.args.is_empty());

        let codex = CliTool { key: "codex".into(), name: "Codex".into(), command: "codex".into(), args: vec![] };
        let (cx_on, _) = codex.with_bypass(true);
        assert_eq!(cx_on.args, ["-c", "check_for_update_on_startup=false", "--dangerously-bypass-approvals-and-sandbox"]);
        // Its own update question is off even without the bypass, and only added once.
        assert_eq!(codex.with_bypass(false).0.args, ["-c", "check_for_update_on_startup=false"]);
        assert_eq!(cx_on.with_bypass(true).0.args, cx_on.args);

        let agy = CliTool { key: "agy".into(), name: "Antigravity".into(), command: "agy".into(), args: vec![] };
        let (agy_on, _) = agy.with_bypass(true);
        assert_eq!(agy_on.args, ["--dangerously-skip-permissions"]);
        let agy_mode = CliTool { args: vec!["--mode".into(), "plan".into()], ..agy.clone() };
        assert_eq!(agy_mode.with_bypass(true).0.args, ["--mode", "plan"]);

        let agy_rows = parse_antigravity_models("Fetching available models...\ngemini-4-argon-medium\tGemini 4 Argon (Medium)\ngemini-4-argon-high\tGemini 4 Argon (High)\nclaude-opus-5-5-low\tClaude Opus 5.5 (Low)\ngpt-oss-120b\tGPT-OSS 120B\n");
        assert_eq!(agy_rows, [("gemini-4-argon-medium".to_string(), "Gemini 4 Argon".to_string()), ("claude-opus-5-5".into(), "Claude Opus 5.5".into()), ("gpt-oss-120b".into(), "GPT-OSS 120B".into())]);

        let opencode = CliTool { key: "opencode".into(), name: "OpenCode".into(), command: "opencode".into(), args: vec![] };
        let (oc_on, oc_env) = opencode.with_bypass(true);
        assert_eq!(oc_on.args, ["--auto"]);
        let oc_sub = CliTool { args: vec!["stats".into()], ..opencode.clone() };
        assert_eq!(oc_sub.with_bypass(true).0.args, ["stats"]);
        let grok = CliTool { key: "grok".into(), name: "Grok".into(), command: "grok".into(), args: vec![] };
        assert!(grok.with_bypass(true).0.args.is_empty());
        assert_eq!(oc_env.get("OPENCODE_PERMISSION").map(String::as_str), Some(r#"{"*":"allow"}"#));
    }
}
