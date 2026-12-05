//! Keeping the Mac awake with the lid closed, for long agent runs (Settings › General, off by default, macOS only).
//!
//! `pmset -a disablesleep 1` is the one setting that keeps a MacBook running with its lid shut on battery. It
//! needs root, so Parcel asks for the password once, in the system's own dialog, to put a rule in
//! `/etc/sudoers.d` that lets this user run exactly those two commands without one. After that Parcel, and the
//! phone, switch it with no dialog (nobody may be at the Mac to type a password).
//!
//! The switch is held only while something is going on (an agent at work, a command running) and let go a minute
//! and a half after, when Parcel quits, and when the battery runs low. A note on disk says when Parcel is the one
//! holding it, so a crash is cleaned up at the next launch; a Mac the person set to stay awake themselves is left alone.
use anyhow::{Context as _, Result, bail};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::{Mutex, atomic::{AtomicBool, Ordering}};
use std::time::{Duration, Instant};

const PMSET: &str = "/usr/bin/pmset";
const SUDO: &str = "/usr/bin/sudo";
const RULE: &str = "/etc/sudoers.d/parcel-keep-awake";
/// How long the Mac stays awake after the last work stopped: a turn that ends and the next one a minute later are one run.
const GRACE: Duration = Duration::from_secs(90);
/// How long an agent waiting for an answer from the phone keeps the Mac awake, counted from the last work.
const WAIT_LIMIT: Duration = Duration::from_secs(30 * 60);
/// On battery below this charge, the Mac is let sleep again.
const LOW_BATTERY: u32 = 20;
/// What `admin` fails with when the person closes the password dialog.
const CANCELLED: &str = "cancelled";

/// Parcel may switch sleep without a password (the rule is in place).
static READY: AtomicBool = AtomicBool::new(false);
/// Parcel has sleep switched off right now.
static HOLDING: AtomicBool = AtomicBool::new(false);
static LAST_WORK: Mutex<Option<Instant>> = Mutex::new(None);

/// This system can do it at all (the Settings row and the phone's switch are hidden elsewhere).
pub fn supported() -> bool { cfg!(target_os = "macos") }
pub fn ready() -> bool { READY.load(Ordering::Relaxed) }
pub fn holding() -> bool { HOLDING.load(Ordering::Relaxed) }
/// The person closed the password dialog: nothing to report.
pub fn cancelled(e: &anyhow::Error) -> bool { e.to_string() == CANCELLED }

/// Present while Parcel holds the switch, so a launch after a crash knows to let it go.
fn marker() -> PathBuf { crate::store::dir().join("keep-awake.on") }

fn sudo_pmset(args: &[&str]) -> std::io::Result<std::process::Output> {
    Command::new(SUDO).arg("-n").arg(PMSET).args(args).stdin(Stdio::null()).output()
}

/// Whether the rule is in place, asked of sudo (which never prompts here). Blocks: not on the main thread.
pub fn check_ready() -> bool {
    let ok = supported() && Command::new(SUDO).args(["-n", "-l", PMSET, "-a", "disablesleep", "1"])
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success());
    READY.store(ok, Ordering::Relaxed);
    ok
}

/// Turns the switch on or off. A refusal (the rule was removed by hand) means Parcel has to ask again.
fn switch(on: bool) -> Result<()> {
    if !supported() { bail!("Only on macOS"); }
    let out = sudo_pmset(&["-a", "disablesleep", if on { "1" } else { "0" }]).context("Could not run sudo")?;
    if !out.status.success() {
        READY.store(false, Ordering::Relaxed);
        bail!("{}", String::from_utf8_lossy(&out.stderr).trim());
    }
    HOLDING.store(on, Ordering::Relaxed);
    if on { let _ = std::fs::write(marker(), b""); } else { let _ = std::fs::remove_file(marker()); }
    Ok(())
}

/// Runs a shell script as root through the system's password dialog. Blocks until it is answered.
fn admin(script: &str) -> Result<()> {
    if !supported() { bail!("Only on macOS"); }
    let quoted = format!("\"{}\"", script.replace('\\', "\\\\").replace('"', "\\\""));
    let out = Command::new("/usr/bin/osascript").arg("-e").arg(format!("do shell script {quoted} with administrator privileges"))
        .stdin(Stdio::null()).output().context("Could not ask for permission")?;
    if out.status.success() { return Ok(()); }
    let err = String::from_utf8_lossy(&out.stderr);
    if err.contains("-128") { bail!(CANCELLED); }
    bail!("{}", err.trim())
}

/// The script that writes the rule: checked with visudo before it goes in, owned by root and read-only.
fn rule_script(user: &str) -> String {
    let rule = format!("{user} ALL = (root) NOPASSWD: {PMSET} -a disablesleep 1, {PMSET} -a disablesleep 0");
    format!("t=$(/usr/bin/mktemp) && /usr/bin/printf '%s\\n' '# Added by Parcel: lets this user keep the Mac awake with the lid closed.' '{rule}' > \"$t\" \
        && /usr/sbin/visudo -cf \"$t\" > /dev/null && /bin/mkdir -p /etc/sudoers.d && /usr/bin/install -m 440 -o root -g wheel \"$t\" {RULE}; r=$?; /bin/rm -f \"$t\"; exit $r")
}

/// Asks for the Mac password once and puts the rule in place. Blocks until the dialog is answered.
pub fn allow() -> Result<()> {
    let user = std::env::var("USER").unwrap_or_default();
    // The name goes into a rule: only the plain characters accounts are made of.
    if user.is_empty() || !user.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) { bail!("This account's name can't be used"); }
    admin(&rule_script(&user))?;
    if !check_ready() { bail!("The permission was not saved"); }
    Ok(())
}

/// Takes the rule away again (a password once more), letting go of the switch first.
pub fn forget() -> Result<()> {
    if holding() { let _ = switch(false); }
    admin(&format!("/bin/rm -f {RULE}"))?;
    check_ready();
    Ok(())
}

/// At launch: a switch left on by a crash is let go, and the rule is looked up.
pub fn on_launch() {
    check_ready();
    if marker().exists() { let _ = switch(false); }
}

/// At quit: the Mac may sleep again.
pub fn release_on_quit() {
    if holding() || marker().exists() { let _ = switch(false); }
}

/// Called every few seconds: holds the switch while there is work, lets it go after. `working`: an agent is at work or
/// a command is running; `waiting`: an agent waits for an answer the phone can give (held for a while after the last work).
/// Blocks (runs processes): not on the main thread. Returns a note to show, when there is one.
pub fn tick(enabled: bool, working: bool, waiting: bool) -> Option<String> {
    if !ready() { return None; }
    let now = Instant::now();
    let held = holding();
    let since = {
        let mut last = LAST_WORK.lock().unwrap_or_else(|e| e.into_inner());
        if enabled && working { *last = Some(now); }
        last.map(|t| now.duration_since(t))
    };
    let mut want = enabled && (working || since.is_some_and(|s| s < GRACE) || (waiting && since.is_some_and(|s| s < WAIT_LIMIT)));
    let mut note = None;
    if want && low_battery() {
        want = false;
        if held { note = Some("Low battery: the Mac can sleep again now".to_string()); }
    }
    if want && !held {
        // Already off by the person's own doing: left as it is, and not let go of later.
        if sleep_disabled() { return None; }
        // A refusal clears `ready`: the caller notices and switches the setting off.
        let _ = switch(true);
    } else if !want && held {
        let _ = switch(false);
    }
    note
}

fn sleep_disabled() -> bool {
    Command::new(PMSET).arg("-g").output().is_ok_and(|o| parse_sleep_disabled(&String::from_utf8_lossy(&o.stdout)))
}

fn low_battery() -> bool {
    Command::new(PMSET).args(["-g", "batt"]).output().ok().and_then(|o| discharging_percent(&String::from_utf8_lossy(&o.stdout))).is_some_and(|p| p <= LOW_BATTERY)
}

/// `pmset -g` lists "SleepDisabled  1" when sleep is switched off.
fn parse_sleep_disabled(text: &str) -> bool {
    text.lines().any(|l| { let mut w = l.split_whitespace(); w.next() == Some("SleepDisabled") && w.next() == Some("1") })
}

/// The charge from `pmset -g batt`, when running on the battery (None on power, or on a Mac without one).
fn discharging_percent(text: &str) -> Option<u32> {
    if !text.lines().next()?.contains("Battery Power") { return None; }
    let end = text.find('%')?;
    let digits: String = text[..end].chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_sleep_disabled() {
        assert!(parse_sleep_disabled("System-wide power settings:\n SleepDisabled\t\t1\nCurrently in use:\n sleep 1\n"));
        assert!(!parse_sleep_disabled("System-wide power settings:\n SleepDisabled\t\t0\n"));
        assert!(!parse_sleep_disabled("Currently in use:\n sleep 1 (sleep prevented by powerd)\n"));
    }

    #[test]
    fn reads_the_charge_on_battery_only() {
        let on_battery = "Now drawing from 'Battery Power'\n -InternalBattery-0 (id=1234)\t17%; discharging; 1:02 remaining present: true\n";
        assert_eq!(discharging_percent(on_battery), Some(17));
        let on_power = "Now drawing from 'AC Power'\n -InternalBattery-0 (id=1234)\t17%; charging; 1:02 remaining present: true\n";
        assert_eq!(discharging_percent(on_power), None);
        assert_eq!(discharging_percent("Now drawing from 'AC Power'\n"), None);
    }

    #[test]
    fn the_rule_allows_only_the_two_commands() {
        let script = rule_script("ada");
        assert!(script.contains("ada ALL = (root) NOPASSWD: /usr/bin/pmset -a disablesleep 1, /usr/bin/pmset -a disablesleep 0"));
        assert!(script.contains("visudo -cf"));
        assert!(script.contains(RULE));
    }
}
