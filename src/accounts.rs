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
    /// aisw (`--saved`): the provider refused this saved login when it was refreshed; it has to be signed in again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub needs_login: bool,
    /// aisw (`--saved`): why the provider gave no limits for it, in the provider's words.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub problem: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Usage { #[serde(default)] pub five_hour_percent: Option<f64>, #[serde(default)] pub five_hour_resets_at: Option<String>, #[serde(default)] pub week_percent: Option<f64>,
    /// When the weekly window resets (seconds since 1970): aisw doesn't say, Parcel adds it from the provider's
    /// own limits while the account is in use, so an account not used since shows its week as unused once it has reset.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub week_resets: Option<i64>,
    /// The same as aisw reports it (an ISO time), from the versions that do; read once into `week_resets`.
    #[serde(default, skip_serializing)] pub week_resets_at: Option<String>,
    /// Free resets of the limits the account has (aisw reports them for Codex).
    #[serde(default, skip_serializing_if = "Option::is_none")] pub reset_credits: Option<u32> }

impl Usage {
    /// With the weekly reset filled in: what aisw reports, else the provider's own limits (`provider`), else the
    /// one known before while it is still ahead.
    pub fn with_week_reset(mut self, provider: Option<i64>, remembered: Option<i64>, now: i64) -> Usage {
        self.week_resets = self.week_resets_at.as_deref().and_then(crate::usage::parse_time)
            .or(provider)
            .or(remembered.filter(|t| *t > now));
        self
    }

    /// "5h 13% used · week 70%", for a line with no room for more.
    pub fn summary(&self) -> String {
        let mut parts = vec![];
        if let Some(f) = self.five_hour_percent { parts.push(format!("5h {}% used", f.round() as i64)); }
        if let Some(w) = self.week_percent { parts.push(format!("week {}%", w.round() as i64)); }
        parts.join(" · ")
    }

    /// As it stands at `now` for limits read at `as_of`: as `at`, and a window that has certainly started over
    /// since, though its reset time isn't known (the 5-hour one after five hours, the week after seven days),
    /// counts as unused too.
    pub fn aged(&self, as_of: Option<u64>, now: i64) -> Usage {
        let mut u = self.at(now);
        let Some(age) = as_of.map(|at| now - at as i64) else { return u };
        if age >= 5 * 3600 && u.five_hour_resets_at.as_deref().and_then(crate::usage::parse_time).is_none() { u.five_hour_percent = u.five_hour_percent.map(|_| 0.); }
        if age >= 7 * 86_400 && u.week_resets.is_none() { u.week_percent = u.week_percent.map(|_| 0.); }
        u
    }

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
/// `saved`: also the limits of the accounts not in use (`--saved`, in the versions of aisw that have it: it asks
/// the provider once for each of them, so not as often as the plain status).
pub fn status(saved: bool) -> Vec<ToolAccounts> {
    let Some(bin) = binary() else { return vec![] };
    let mut args = vec!["status", "--json"];
    if saved { args.push("--saved"); }
    let Ok(out) = Command::new(bin).args(args).stdin(Stdio::null()).stderr(Stdio::null()).output() else { return vec![] };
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

    #[test]
    fn a_window_that_has_certainly_started_over_counts_as_unused() {
        let now = 1_796_000_000;
        let u = Usage { five_hour_percent: Some(40.), week_percent: Some(64.), ..Default::default() };
        // Read an hour ago, no reset times known: as it was.
        let h = u.aged(Some((now - 3600) as u64), now);
        assert!(h.five_hour_percent == Some(40.) && h.week_percent == Some(64.));
        // Six hours ago: the 5-hour window is over; sixteen days ago: the week too.
        let six = u.aged(Some((now - 6 * 3600) as u64), now);
        assert!(six.five_hour_percent == Some(0.) && six.week_percent == Some(64.));
        assert_eq!(u.aged(Some((now - 16 * 86_400) as u64), now).week_percent, Some(0.));
        // A known reset still ahead wins over the age.
        let ahead = Usage { week_resets: Some(now + 3600), ..u.clone() };
        assert_eq!(ahead.aged(Some((now - 8 * 86_400) as u64), now).week_percent, Some(64.));
        // Live limits (no age): as they are.
        assert_eq!(u.aged(None, now), u);
    }

    #[test]
    fn aisw_says_which_saved_login_needs_signing_in_again() {
        let list: Vec<ToolAccounts> = serde_json::from_str(r#"[{"tool":"claude","account":"a","saved":[
            {"profile":"p","account":"a","active":true},
            {"profile":"q","account":"b","needs_login":true},
            {"profile":"r","account":"c","problem":"OAuth authentication is currently not allowed for this organization."}]}]"#).unwrap();
        let s = &list[0].saved;
        assert!(!s[0].needs_login && s[0].problem.is_none());
        assert!(s[1].needs_login && s[2].problem.as_deref().is_some_and(|p| p.contains("not allowed")));
        assert!(!serde_json::to_string(&s[0]).unwrap().contains("needs_login"));
    }

    #[test]
    fn limits_read_as_one_short_line() {
        assert_eq!(Usage { five_hour_percent: Some(12.6), week_percent: Some(70.), ..Default::default() }.summary(), "5h 13% used · week 70%");
        assert_eq!(Usage { week_percent: Some(4.), ..Default::default() }.summary(), "week 4%");
        assert_eq!(Usage::default().summary(), "");
    }

    #[test]
    fn what_aisw_says_of_the_week_reset_comes_first_and_older_versions_still_read() {
        let now = 1_796_000_000;
        // A version of aisw that reports the weekly reset and the limits of the accounts not in use.
        let new: Vec<ToolAccounts> = serde_json::from_str(r#"[{"tool":"claude","account":"a","saved":[
            {"profile":"p","account":"a","active":true},
            {"profile":"q","account":"b","usage":{"five_hour_percent":6,"week_percent":69,"week_resets_at":"2026-12-17T11:00:00Z","reset_credits":2}}]}]"#).unwrap();
        let u = new[0].saved[1].usage.clone().unwrap();
        assert_eq!(u.reset_credits, Some(2));
        assert!(u.week_percent == Some(69.) && new[0].saved[0].usage.is_none());
        let reset = crate::usage::parse_time("2026-12-17T11:00:00Z");
        assert!(reset.is_some());
        // aisw's time wins over the provider's and over the one remembered; with none, the provider's, then the remembered one if still ahead.
        assert_eq!(u.clone().with_week_reset(Some(5), Some(7), now).week_resets, reset);
        let plain = usage(1.);
        assert_eq!(plain.clone().with_week_reset(Some(5), Some(7), now).week_resets, Some(5));
        assert_eq!(plain.clone().with_week_reset(None, Some(now + 10), now).week_resets, Some(now + 10));
        assert_eq!(plain.with_week_reset(None, Some(now - 10), now).week_resets, None);
        // The time aisw gave is read once: it isn't written to the state or sent to the phone.
        assert!(!serde_json::to_string(&u).unwrap().contains("week_resets_at"));
        // Older aisw: neither field.
        let old: Vec<ToolAccounts> = serde_json::from_str(r#"[{"tool":"claude","account":"a","usage":{"five_hour_percent":3,"week_percent":69},"saved":[{"profile":"p","account":"a","active":true}]}]"#).unwrap();
        assert!(old[0].usage.as_ref().unwrap().week_resets_at.is_none() && old[0].saved[0].usage.is_none());
    }
}
