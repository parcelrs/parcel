//! Update checks for command-line agents (Claude Code, Codex, Antigravity…), for the Updates popover.
use crate::agents::CliTool;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct CliUpdate { pub key: String, pub name: String, pub current: String, pub latest: String, pub command: String }

fn version_in(text: &str) -> Option<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).find(|t| t.matches('.').count() >= 1 && t.split('.').all(|p| !p.is_empty())).map(String::from)
}

fn newer(latest: &str, current: &str) -> bool {
    match (semver::Version::parse(latest), semver::Version::parse(current)) { (Ok(a), Ok(b)) => a > b, _ => false }
}

fn shell(cmd: &str) -> Option<String> {
    let sh = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
    let out = Command::new(sh).args(["-lc", cmd]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Globally installed npm packages, by the command names they install: bin -> (package, version).
fn npm_bins() -> std::collections::HashMap<String, (String, String)> {
    let mut map = std::collections::HashMap::new();
    let Some(root) = shell("npm root -g").map(|s| s.trim().to_string()) else { return map };
    let mut dirs = vec![];
    for e in std::fs::read_dir(&root).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().to_string();
        if name.starts_with('@') { for s in std::fs::read_dir(e.path()).into_iter().flatten().flatten() { dirs.push(s.path()); } } else { dirs.push(e.path()); }
    }
    for dir in dirs {
        let Ok(raw) = std::fs::read_to_string(dir.join("package.json")) else { continue };
        let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { continue };
        let (Some(pkg), Some(ver)) = (v["name"].as_str(), v["version"].as_str()) else { continue };
        match &v["bin"] {
            serde_json::Value::String(_) => { map.insert(pkg.rsplit('/').next().unwrap_or(pkg).to_string(), (pkg.to_string(), ver.to_string())); }
            serde_json::Value::Object(bins) => { for b in bins.keys() { map.insert(b.clone(), (pkg.to_string(), ver.to_string())); } }
            _ => {}
        }
    }
    map
}

/// Homebrew formulae and casks with a newer version: name -> (installed, latest).
fn brew_outdated() -> std::collections::HashMap<String, (String, String)> {
    let mut map = std::collections::HashMap::new();
    let Some(raw) = shell("brew outdated --json=v2 2>/dev/null") else { return map };
    let Ok(v) = serde_json::from_str::<serde_json::Value>(&raw) else { return map };
    for kind in ["formulae", "casks"] {
        for f in v[kind].as_array().into_iter().flatten() {
            let name = f["name"].as_str().unwrap_or_default().to_string();
            let installed = f["installed_versions"].as_array().and_then(|a| a.last()).and_then(|x| x.as_str()).or(f["installed_versions"].as_str()).unwrap_or_default().to_string();
            let current = f["current_version"].as_str().unwrap_or_default().to_string();
            if !name.is_empty() { map.insert(name, (installed, current)); }
        }
    }
    map
}

/// Checks installed tools against their latest versions: npm global packages (found by the command
/// they install) and Homebrew. Network and shell work; call off the UI thread.
pub fn check(tools: &[CliTool]) -> Vec<CliUpdate> {
    let npm = npm_bins();
    let brew = brew_outdated();
    tools.iter().filter_map(|t| {
        if let Some((pkg, current)) = npm.get(&t.command) {
            let body = ureq::get(&format!("https://registry.npmjs.org/{pkg}/latest")).call().ok()?.into_body().read_to_string().ok()?;
            let latest = serde_json::from_str::<serde_json::Value>(&body).ok()?["version"].as_str()?.to_string();
            let command = if pkg == "@anthropic-ai/claude-code" { "claude update".to_string() } else { format!("npm install -g {pkg}@latest") };
            return newer(&latest, current).then(|| CliUpdate { key: t.command.clone(), name: t.name.clone(), current: current.clone(), latest, command });
        }
        if let Some((current, latest)) = brew.get(&t.command).or_else(|| brew.get(&t.key)) {
            return Some(CliUpdate { key: t.command.clone(), name: t.name.clone(), current: version_in(current).unwrap_or_else(|| current.clone()), latest: version_in(latest).unwrap_or_else(|| latest.clone()), command: format!("brew upgrade {}", if brew.contains_key(&t.command) { &t.command } else { &t.key }) });
        }
        None
    }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_versions() {
        assert_eq!(version_in("2.0.31 (Claude Code)").as_deref(), Some("2.0.31"));
        assert_eq!(version_in("codex-cli 0.46.0").as_deref(), Some("0.46.0"));
        assert!(newer("1.0.70", "1.0.1"));
        assert!(!newer("1.0.1", "1.0.1"));
    }
}
