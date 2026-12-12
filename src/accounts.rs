//! Accounts of the coding agents, through `aisw` (ai-account-switcher) when it is installed: which account
//! each tool uses now, the ones saved, how much of the active one's limits is used, and switching. A switch
//! takes effect in running sessions without a restart, so an agent that hit its limit goes on at once.
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::process::{Command, Stdio};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Saved {
    pub profile: String, pub account: String, #[serde(default)] pub active: bool,
    /// The account's limits when it was last in use (aisw only reports the active one's), and when that was
    /// (seconds since the epoch). Filled in by Parcel; the phone shows them too.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub usage: Option<Usage>,
    #[serde(default, skip_serializing_if = "Option::is_none")] pub as_of: Option<u64>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage { #[serde(default)] pub five_hour_percent: Option<f64>, #[serde(default)] pub five_hour_resets_at: Option<String>, #[serde(default)] pub week_percent: Option<f64>,
    /// When the weekly window resets (seconds since 1970): aisw doesn't say, Parcel adds it from the provider's
    /// own limits while the account is in use, so an account not used since shows its week as unused once it has reset.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub week_resets: Option<i64> }

impl Usage {
    /// As it stands at `now`: a window whose reset has passed counts as unused.
    pub fn at(&self, now: i64) -> Usage {
        let mut u = self.clone();
        if u.five_hour_resets_at.as_deref().and_then(crate::usage::parse_time).is_some_and(|t| t <= now) { u.five_hour_percent = u.five_hour_percent.map(|_| 0.); }
        if u.week_resets.is_some_and(|t| t <= now) { u.week_percent = u.week_percent.map(|_| 0.); }
        u
    }
}

/// The limits to show for a saved account and whether they are live. The account in use shows what aisw reports
/// now; when aisw reports none (the login's token has run out, the provider didn't answer) it shows what was last
/// known, which is not live and so is shown with its age. The others only have what was last known.
pub fn shown_usage(active: bool, live: Option<&Usage>, remembered: Option<&Usage>) -> (Option<Usage>, bool) {
    match (active, live) {
        (true, Some(u)) => (Some(u.clone()), true),
        _ => (remembered.cloned(), false),
    }
}

/// One tool's accounts as aisw reports them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct ToolAccounts {
    pub tool: String,
    #[serde(default)] pub title: String,
    #[serde(default)] pub logged_in: bool,
    #[serde(default)] pub account: String,
    #[serde(default)] pub profile: String,
    #[serde(default)] pub usage: Option<Usage>,
    #[serde(default)] pub saved: Vec<Saved>,
}

fn binary() -> Option<PathBuf> {
    // A stand-in for aisw (scripts/demo.sh uses one, so the demo shows accounts without touching the real ones).
    if let Some(p) = std::env::var_os("PARCEL_AISW").map(PathBuf::from) { return p.is_file().then_some(p); }
    let home = dirs::home_dir().unwrap_or_default();
    [home.join(".local/bin/aisw"), PathBuf::from("/opt/homebrew/bin/aisw"), PathBuf::from("/usr/local/bin/aisw")].into_iter().find(|p| p.is_file())
        .or_else(|| std::env::var_os("PATH").and_then(|paths| std::env::split_paths(&paths).map(|d| d.join(if cfg!(windows) { "aisw.exe" } else { "aisw" })).find(|p| p.is_file())))
}

pub fn available() -> bool { binary().is_some() }

/// Every tool with a saved account. Blocking (aisw asks the providers for limits): call it off the main thread.
pub fn status() -> Vec<ToolAccounts> {
    let Some(bin) = binary() else { return vec![] };
    let Ok(out) = Command::new(bin).args(["status", "--json"]).stdin(Stdio::null()).stderr(Stdio::null()).output() else { return vec![] };
    serde_json::from_slice::<Vec<ToolAccounts>>(&out.stdout).unwrap_or_default().into_iter().filter(|t| !t.saved.is_empty()).collect()
}

/// `aisw <tool> <profile>`. Blocking.
pub fn switch(tool: &str, profile: &str) -> anyhow::Result<()> {
    let bin = binary().ok_or_else(|| anyhow::anyhow!("aisw isn't installed"))?;
    let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'));
    if !ok(tool) || !ok(profile) { anyhow::bail!("not a valid account name"); }
    let out = Command::new(bin).args([tool, profile]).stdin(Stdio::null()).output()?;
    if out.status.success() { return Ok(()); }
    let err = String::from_utf8_lossy(&out.stderr).lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string()).unwrap_or_else(|| "aisw couldn't switch".into());
    anyhow::bail!("{err}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usage(five: f64) -> Usage { Usage { five_hour_percent: Some(five), ..Default::default() } }

    #[test]
    fn the_account_in_use_shows_live_limits_and_falls_back_to_old_ones_marked_as_not_live() {
        let (now, old) = (usage(3.), usage(91.));
        // aisw reports limits for the account in use: those, live.
        assert_eq!(shown_usage(true, Some(&now), Some(&old)), (Some(now.clone()), true));
        // aisw reports none: what was known, not live (the row then says how old it is).
        assert_eq!(shown_usage(true, None, Some(&old)), (Some(old.clone()), false));
        assert_eq!(shown_usage(true, None, None), (None, false));
        // Another account never takes the live limits, which are the account in use's.
        assert_eq!(shown_usage(false, Some(&now), Some(&old)), (Some(old), false));
    }
}
