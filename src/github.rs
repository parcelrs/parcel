//! GitHub, read through the `gh` CLI the user already signed in to: the project's open pull requests with
//! their reviews and checks, the CI runs of the branch's latest pushed commit, and open issues. Nothing here
//! asks for a password or writes to GitHub; every call has a time limit and runs off the UI thread.
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckState {
    Pending,
    Passing,
    Failing,
    /// Cancelled before a verdict (a newer push replaced it, the runner never came, someone stopped it): not a
    /// failure of the code, so it is neither red nor offered to an agent to "fix".
    Stopped,
}

/// Checks of one commit, summed up.
#[derive(Clone, Debug, PartialEq)]
pub struct Checks {
    pub state: CheckState,
    pub total: usize,
    pub failed: usize,
    pub pending: usize,
    pub stopped: usize,
    /// The first failing (else running, else any) check's name and page.
    pub name: String,
    pub url: Option<String>,
}

impl Checks {
    /// "Checks passing", "2 of 5 checks failing", "Checks running".
    pub fn label(&self) -> String {
        match self.state {
            CheckState::Passing => "Checks passing".into(),
            CheckState::Pending => format!("{} of {} checks running", self.pending, self.total),
            CheckState::Failing => format!("{} of {} checks failing", self.failed, self.total),
            CheckState::Stopped if self.stopped >= self.total => "Checks cancelled".into(),
            CheckState::Stopped => format!("{} of {} checks cancelled", self.stopped, self.total),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Review { None, Required, Approved, ChangesRequested }

#[derive(Clone, Debug, PartialEq)]
pub struct Pr {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub branch: String,
    pub draft: bool,
    pub review: Review,
    pub checks: Option<Checks>,
    pub author: String,
    /// Opened by the signed-in user.
    pub mine: bool,
    /// The signed-in user is asked to review it.
    pub asks_me: bool,
    /// Opened from a fork: its branch name says nothing about the local branch of that name.
    pub fork: bool,
    /// GitHub's `mergeStateStatus`: CLEAN, BEHIND (the base moved on), DIRTY (conflicts with it), BLOCKED (rules
    /// or reviews hold it), UNSTABLE (non-required checks fail), DRAFT, HAS_HOOKS or UNKNOWN.
    pub merge_state: String,
}

impl Pr {
    /// "approved · checks passing", "draft", "changes requested · 1 of 4 checks failing".
    pub fn status(&self) -> String {
        let mut parts: Vec<String> = vec![];
        if self.draft { parts.push("draft".into()); }
        match self.review {
            Review::Approved => parts.push("approved".into()),
            Review::ChangesRequested => parts.push("changes requested".into()),
            Review::Required if !self.draft => parts.push("review required".into()),
            _ => {}
        }
        if let Some(c) = &self.checks { parts.push(c.label().to_lowercase()); }
        parts.join(" · ")
    }
}

/// A pull request that was merged: its number, branch and the branch it went into.
#[derive(Clone, Debug, PartialEq)]
pub struct MergedPr { pub number: u64, pub branch: String, pub base: String }

/// How the repository lets pull requests be merged, and the signed-in user's last way ("squash", "merge",
/// "rebase"), as GitHub's own merge button offers them.
#[derive(Clone, Debug, PartialEq)]
pub struct MergeMethods { pub squash: bool, pub merge: bool, pub rebase: bool, pub default: String }

impl Default for MergeMethods {
    fn default() -> Self { Self { squash: true, merge: true, rebase: true, default: "squash".into() } }
}

impl MergeMethods {
    /// The allowed ways in GitHub's order, each with its button label.
    pub fn allowed(&self) -> Vec<(&'static str, &'static str)> {
        let mut out = vec![];
        if self.squash { out.push(("squash", "Squash and merge")); }
        if self.merge { out.push(("merge", "Create a merge commit")); }
        if self.rebase { out.push(("rebase", "Rebase and merge")); }
        out
    }
    /// The way to use: `preferred` when the repository allows it, else its default, else the first allowed.
    pub fn pick(&self, preferred: Option<&str>) -> (&'static str, &'static str) {
        let allowed = self.allowed();
        preferred.and_then(|p| allowed.iter().find(|(m, _)| *m == p))
            .or_else(|| allowed.iter().find(|(m, _)| *m == self.default))
            .or(allowed.first()).copied().unwrap_or(("squash", "Squash and merge"))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Issue {
    pub number: u64,
    pub title: String,
    pub url: String,
    pub labels: Vec<String>,
    /// Assigned to the signed-in user.
    pub mine: bool,
}

/// What GitHub says about a project right now.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    /// The branch this was read on (`branch_checks` belongs to it).
    pub branch: Option<String>,
    pub prs: Vec<Pr>,
    /// CI of the current branch's latest pushed commit (from its workflow runs).
    pub branch_checks: Option<Checks>,
    pub issues: Vec<Issue>,
    /// Recently merged pull requests, so a finished branch (or worktree) can be offered for deletion.
    pub merged: Vec<MergedPr>,
    pub merge_methods: MergeMethods,
    /// Why nothing could be read (gh missing or signed out, no access); shown once, quietly.
    pub error: Option<String>,
}

impl Snapshot {
    /// The open pull request of `branch`, if any.
    pub fn pr_for(&self, branch: &str) -> Option<&Pr> { self.prs.iter().find(|p| p.branch == branch && !p.fork) }
    /// The merged pull request of `branch`, when it has no open one (a branch reused after a merge has).
    pub fn merged_for(&self, branch: &str) -> Option<&MergedPr> {
        if self.pr_for(branch).is_some() { return None; }
        self.merged.iter().find(|m| m.branch == branch)
    }
    /// The branch's CI: its pull request's checks, else its own latest runs (only when read on that branch).
    pub fn checks_for(&self, branch: &str) -> Option<&Checks> {
        self.pr_for(branch).and_then(|p| p.checks.as_ref())
            .or(self.branch_checks.as_ref().filter(|_| self.branch.as_deref() == Some(branch)))
    }
}

/// Where `gh` is: on PATH or where a Dock-started app can't see it (Homebrew, ~/.local/bin).
pub fn gh() -> Option<PathBuf> { crate::deploy::find_bin("gh") }

/// Whether the project's remote is on GitHub (github.com or a GitHub Enterprise host named github.*).
pub fn is_github(root: &Path) -> bool {
    let Some(remote) = crate::git::default_remote(root) else { return false };
    quiet("git").args(["remote", "get-url", &remote]).current_dir(root).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()
        .map(|o| String::from_utf8_lossy(&o.stdout).to_lowercase())
        .is_some_and(|u| u.contains("github.com") || u.contains("github."))
}

/// A command that, on Windows, doesn't open a console window each time it runs.
fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
    #[allow(unused_mut)]
    let mut cmd = Command::new(program);
    #[cfg(windows)] { use std::os::windows::process::CommandExt as _; cmd.creation_flags(0x0800_0000); }
    cmd
}

/// Runs `gh` in `root` with a time limit, never prompting. stdout on success, else the first line of stderr.
fn run(gh: &Path, root: &Path, args: &[&str]) -> Result<String, String> { run_for(gh, root, args, 20) }

/// `run` with its own patience (seconds): a CI log is big.
fn run_for(gh: &Path, root: &Path, args: &[&str], seconds: u64) -> Result<String, String> {
    let mut child = quiet(gh).args(args).current_dir(root)
        .env("GH_PROMPT_DISABLED", "1").env("GH_NO_UPDATE_NOTIFIER", "1").env("NO_COLOR", "1").env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|e| e.to_string())?;
    // Read while waiting, so a large answer can't fill the pipe and stall gh.
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let reader = std::thread::spawn(move || { use std::io::Read as _; let mut s = String::new(); if let Some(p) = out_pipe.as_mut() { let _ = p.read_to_string(&mut s); } s });
    let err_reader = std::thread::spawn(move || { use std::io::Read as _; let mut s = String::new(); if let Some(p) = err_pipe.as_mut() { let _ = p.read_to_string(&mut s); } s });
    let deadline = Instant::now() + Duration::from_secs(seconds);
    let status = loop {
        match child.try_wait() {
            Ok(Some(s)) => break s,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(40)),
            _ => { let _ = child.kill(); let _ = child.wait(); return Err("GitHub didn't answer in time".into()); }
        }
    };
    let out = reader.join().unwrap_or_default();
    let err = err_reader.join().unwrap_or_default();
    if status.success() { Ok(out) } else { Err(err.lines().find(|l| !l.trim().is_empty()).unwrap_or("gh failed").trim().to_string()) }
}

/// The signed-in user's login, asked once per launch.
fn viewer(gh: &Path, root: &Path) -> Option<String> {
    static LOGIN: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);
    if let Some(l) = LOGIN.lock().ok().and_then(|l| l.clone()) { return Some(l); }
    let login = run(gh, root, &["api", "user", "--jq", ".login"]).ok()?.trim().to_string();
    if login.is_empty() { return None; }
    if let Ok(mut l) = LOGIN.lock() { *l = Some(login.clone()); }
    Some(login)
}

/// Sums up checks from `statusCheckRollup` (CheckRun: status + conclusion; StatusContext: state) or from
/// workflow runs (status + conclusion, lowercase).
fn summarize<'a>(items: impl Iterator<Item = &'a Value>) -> Option<Checks> {
    let (mut total, mut failed, mut pending, mut stopped) = (0, 0, 0, 0);
    let (mut fail_at, mut pending_at, mut stop_at, mut any_at): (Option<(String, Option<String>)>, Option<(String, Option<String>)>, Option<(String, Option<String>)>, Option<(String, Option<String>)>) = (None, None, None, None);
    for v in items {
        let up = |k: &str| v[k].as_str().unwrap_or_default().to_ascii_uppercase();
        let (status, conclusion, state) = (up("status"), up("conclusion"), up("state"));
        let name = v["name"].as_str().or(v["context"].as_str()).or(v["workflowName"].as_str()).unwrap_or("Check").to_string();
        let url = v["detailsUrl"].as_str().or(v["targetUrl"].as_str()).or(v["url"].as_str()).map(String::from);
        // Skipped and neutral checks don't count either way.
        if matches!(conclusion.as_str(), "SKIPPED" | "NEUTRAL") { continue; }
        total += 1;
        let is_fail = matches!(conclusion.as_str(), "FAILURE" | "TIMED_OUT" | "ACTION_REQUIRED" | "STARTUP_FAILURE" | "STALE") || matches!(state.as_str(), "FAILURE" | "ERROR");
        let is_stopped = !is_fail && conclusion == "CANCELLED";
        let is_pending = !is_fail && !is_stopped && ((!status.is_empty() && status != "COMPLETED") || matches!(state.as_str(), "PENDING" | "EXPECTED"));
        if is_fail { failed += 1; fail_at.get_or_insert((name.clone(), url.clone())); }
        else if is_stopped { stopped += 1; stop_at.get_or_insert((name.clone(), url.clone())); }
        else if is_pending { pending += 1; pending_at.get_or_insert((name.clone(), url.clone())); }
        any_at.get_or_insert((name, url));
    }
    if total == 0 { return None; }
    let state = if failed > 0 { CheckState::Failing } else if pending > 0 { CheckState::Pending } else if stopped > 0 { CheckState::Stopped } else { CheckState::Passing };
    let (name, url) = fail_at.or(pending_at).or(stop_at).or(any_at).unwrap_or_default();
    Some(Checks { state, total, failed, pending, stopped, name, url })
}

fn review(v: &Value) -> Review {
    match v.as_str().unwrap_or_default() {
        "APPROVED" => Review::Approved,
        "CHANGES_REQUESTED" => Review::ChangesRequested,
        "REVIEW_REQUIRED" => Review::Required,
        _ => Review::None,
    }
}

fn parse_prs(json: &str, me: Option<&str>) -> Vec<Pr> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return vec![] };
    items.iter().filter_map(|v| {
        let author = v["author"]["login"].as_str().unwrap_or_default().to_string();
        let asks_me = me.is_some_and(|me| v["reviewRequests"].as_array().is_some_and(|r| r.iter().any(|x| x["login"].as_str() == Some(me))));
        Some(Pr {
            number: v["number"].as_u64()?,
            title: v["title"].as_str().unwrap_or_default().to_string(),
            url: v["url"].as_str().unwrap_or_default().to_string(),
            branch: v["headRefName"].as_str().unwrap_or_default().to_string(),
            draft: v["isDraft"].as_bool().unwrap_or(false),
            review: review(&v["reviewDecision"]),
            checks: v["statusCheckRollup"].as_array().and_then(|a| summarize(a.iter())),
            mine: me.is_some_and(|me| author == me),
            asks_me,
            fork: v["isCrossRepository"].as_bool().unwrap_or(false),
            merge_state: v["mergeStateStatus"].as_str().unwrap_or("UNKNOWN").to_string(),
            author,
        })
    }).collect()
}

/// Checks of the branch's newest pushed commit, from its workflow runs (newest first).
/// How long a pushed commit may go without a run of its own before the older runs' result is shown as it is: GitHub
/// takes a few seconds to start one.
const RUN_STARTS_SECS: i64 = 180;

/// The runs of the newest commit that has any. `tip` is the branch's pushed commit and when it was made: just after
/// a push, GitHub has no run for it yet, and the previous commit's (red, perhaps) result must not stand for it, so
/// the checks read as starting until its run shows up.
fn parse_runs(json: &str, tip: Option<(&str, i64)>, now: i64) -> Option<Checks> {
    let Ok(Value::Array(runs)) = serde_json::from_str::<Value>(json) else { return None };
    let sha = runs.first()?["headSha"].as_str()?.to_string();
    if let Some((tip_sha, made)) = tip {
        if tip_sha != sha && now - made < RUN_STARTS_SECS {
            return Some(Checks { state: CheckState::Pending, total: 1, failed: 0, pending: 1, stopped: 0, name: "starting".into(), url: None });
        }
    }
    // A workflow re-run keeps its name: only the newest run of each workflow counts.
    let mut seen = std::collections::HashSet::new();
    summarize(runs.iter().filter(|r| r["headSha"].as_str() == Some(sha.as_str())).filter(|r| seen.insert(r["workflowName"].as_str().unwrap_or_default().to_string())))
}

/// One job of a CI run.
#[derive(Clone, Debug, PartialEq)]
pub struct CiJob { pub name: String, pub state: CheckState, pub url: String, pub seconds: Option<u64> }

/// One workflow run of a commit, with its jobs.
#[derive(Clone, Debug, PartialEq)]
pub struct CiRun { pub id: u64, pub workflow: String, pub sha: String, pub url: String, pub state: CheckState, pub jobs: Vec<CiJob> }

/// Seconds since the epoch of "2026-12-03T13:22:01Z".
fn iso_secs(s: &str) -> Option<i64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, h, mi, sec) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // Days since 1970-01-01 of a civil date (Howard Hinnant's algorithm).
    let (y, m2) = if m <= 2 { (y - 1, m + 9) } else { (y, m - 3) };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * m2 + 2) / 5 + d - 1;
    let days = era * 146_097 + yoe * 365 + yoe / 4 - yoe / 100 + doy - 719_468;
    Some(days * 86_400 + h * 3600 + mi * 60 + sec)
}

fn job_state(status: &str, conclusion: &str) -> Option<CheckState> {
    Some(match (status, conclusion) {
        (s, _) if s != "completed" => CheckState::Pending,
        (_, "success") => CheckState::Passing,
        (_, "skipped" | "neutral") => return None,
        (_, "cancelled") => CheckState::Stopped,
        _ => CheckState::Failing,
    })
}

/// The jobs of `gh run view --json jobs`; skipped ones are left out.
fn parse_jobs(json: &str) -> Vec<CiJob> {
    let Ok(v) = serde_json::from_str::<Value>(json) else { return vec![] };
    v["jobs"].as_array().into_iter().flatten().filter_map(|j| {
        let state = job_state(j["status"].as_str().unwrap_or_default(), j["conclusion"].as_str().unwrap_or_default())?;
        let seconds = iso_secs(j["startedAt"].as_str().unwrap_or_default()).zip(iso_secs(j["completedAt"].as_str().unwrap_or_default())).and_then(|(a, b)| u64::try_from(b - a).ok()).filter(|s| *s > 0);
        Some(CiJob { name: j["name"].as_str()?.to_string(), state, url: j["url"].as_str().unwrap_or_default().to_string(), seconds })
    }).collect()
}

/// The newest commit's workflow runs on the branch (the newest run of each workflow, as `parse_runs` counts them),
/// each with its jobs. Blocking: call in the background.
pub fn ci_runs(root: &Path, branch: &str) -> Result<Vec<CiRun>, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    let json = run(&gh, root, &["run", "list", "--branch", branch, "--limit", "20", "--json", "databaseId,headSha,status,conclusion,workflowName,url"])?;
    let Ok(Value::Array(runs)) = serde_json::from_str::<Value>(&json) else { return Ok(vec![]) };
    let Some(sha) = runs.first().and_then(|r| r["headSha"].as_str()).map(String::from) else { return Ok(vec![]) };
    let mut seen = std::collections::HashSet::new();
    let mut out = vec![];
    for r in runs.iter().filter(|r| r["headSha"].as_str() == Some(sha.as_str())).filter(|r| seen.insert(r["workflowName"].as_str().unwrap_or_default().to_string())).take(3) {
        let Some(id) = r["databaseId"].as_u64() else { continue };
        let jobs = run(&gh, root, &["run", "view", &id.to_string(), "--json", "jobs"]).map(|j| parse_jobs(&j)).unwrap_or_default();
        let state = job_state(r["status"].as_str().unwrap_or_default(), r["conclusion"].as_str().unwrap_or_default()).unwrap_or(CheckState::Passing);
        out.push(CiRun { id, workflow: r["workflowName"].as_str().unwrap_or("CI").to_string(), sha: sha.clone(), url: r["url"].as_str().unwrap_or_default().to_string(), state, jobs });
    }
    Ok(out)
}

/// The log of a run's failed jobs (`job<TAB>step<TAB>line`, see `testrun::parse_log`). GitHub gives it only once the
/// whole run has finished. Blocking.
pub fn failed_log(root: &Path, run_id: u64) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    run_for(&gh, root, &["run", "view", &run_id.to_string(), "--log-failed"], 90)
}

/// Runs a run's failed jobs again. Blocking.
pub fn rerun_failed(root: &Path, run_id: u64) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    run(&gh, root, &["run", "rerun", &run_id.to_string(), "--failed"]).map(|_| "Running the failed jobs again".to_string())
}

fn parse_merged(json: &str) -> Vec<MergedPr> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return vec![] };
    items.iter().filter(|v| v["isCrossRepository"].as_bool() != Some(true)).filter_map(|v| Some(MergedPr {
        number: v["number"].as_u64()?,
        branch: v["headRefName"].as_str()?.to_string(),
        base: v["baseRefName"].as_str().unwrap_or_default().to_string(),
    })).collect()
}

fn parse_merge_methods(json: &str) -> Option<MergeMethods> {
    let v: Value = serde_json::from_str(json).ok()?;
    let m = MergeMethods {
        squash: v["squashMergeAllowed"].as_bool().unwrap_or(true),
        merge: v["mergeCommitAllowed"].as_bool().unwrap_or(true),
        rebase: v["rebaseMergeAllowed"].as_bool().unwrap_or(true),
        default: v["viewerDefaultMergeMethod"].as_str().unwrap_or("SQUASH").to_lowercase(),
    };
    // A repository that reports none allowed is read wrongly: keep GitHub's defaults.
    (m.squash || m.merge || m.rebase).then_some(m)
}

fn parse_issues(json: &str, me: Option<&str>) -> Vec<Issue> {
    let Ok(Value::Array(items)) = serde_json::from_str::<Value>(json) else { return vec![] };
    let mut out: Vec<Issue> = items.iter().filter_map(|v| Some(Issue {
        number: v["number"].as_u64()?,
        title: v["title"].as_str().unwrap_or_default().to_string(),
        url: v["url"].as_str().unwrap_or_default().to_string(),
        labels: v["labels"].as_array().map(|l| l.iter().filter_map(|x| x["name"].as_str().map(String::from)).collect()).unwrap_or_default(),
        mine: me.is_some_and(|me| v["assignees"].as_array().is_some_and(|a| a.iter().any(|x| x["login"].as_str() == Some(me)))),
    })).collect();
    // Assigned to me first, keeping GitHub's order (most recently updated) within each.
    out.sort_by_key(|i| !i.mine);
    out
}

/// Reads what GitHub has for the project in `root` on `branch`. Blocking (several `gh` calls): run it in
/// the background. None when the project isn't on GitHub or `gh` isn't installed.
pub fn snapshot(root: &Path, branch: Option<&str>) -> Option<Snapshot> {
    let gh = gh()?;
    if !is_github(root) { return None; }
    let me = viewer(&gh, root);
    let prs = match run(&gh, root, &["pr", "list", "--state", "open", "--limit", "40", "--json", "number,title,url,headRefName,isDraft,reviewDecision,author,statusCheckRollup,reviewRequests,isCrossRepository,mergeStateStatus"]) {
        Ok(json) => parse_prs(&json, me.as_deref()),
        Err(e) => return Some(Snapshot { error: Some(e), ..Default::default() }),
    };
    let branch_checks = branch.filter(|b| !b.is_empty() && *b != "HEAD")
        .and_then(|b| run(&gh, root, &["run", "list", "--branch", b, "--limit", "20", "--json", "status,conclusion,headSha,workflowName,url,name"]).ok())
        .and_then(|json| {
            // The pushed commit and its time, for `parse_runs`.
            let tip = quiet("git").args(["log", "-1", "--format=%H %ct", "@{u}"]).current_dir(root).stdin(Stdio::null()).stderr(Stdio::null()).output().ok()
                .filter(|o| o.status.success()).and_then(|o| { let t = String::from_utf8_lossy(&o.stdout).to_string(); let (h, c) = t.trim().split_once(' ')?; Some((h.to_string(), c.parse::<i64>().ok()?)) });
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
            parse_runs(&json, tip.as_ref().map(|(h, c)| (h.as_str(), *c)), now)
        });
    let issues = run(&gh, root, &["issue", "list", "--state", "open", "--limit", "30", "--json", "number,title,url,assignees,labels"]).map(|j| parse_issues(&j, me.as_deref())).unwrap_or_default();
    let merged = run(&gh, root, &["pr", "list", "--state", "merged", "--limit", "40", "--json", "number,headRefName,baseRefName,isCrossRepository"]).map(|j| parse_merged(&j)).unwrap_or_default();
    let merge_methods = run(&gh, root, &["repo", "view", "--json", "squashMergeAllowed,mergeCommitAllowed,rebaseMergeAllowed,viewerDefaultMergeMethod"]).ok()
        .and_then(|j| parse_merge_methods(&j)).unwrap_or_default();
    Some(Snapshot { branch: branch.map(String::from), prs, branch_checks, issues, merged, merge_methods, error: None })
}

/// Pushes the branch (setting its upstream the first time) and opens a pull request into `base` with `gh`;
/// its address. Blocking: call in the background.
pub fn create_pr(root: &Path, base: &str, title: &str, body: &str, draft: bool) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    let git = |args: &[&str]| quiet("git").args(args).current_dir(root).env("GIT_TERMINAL_PROMPT", "0").stdin(Stdio::null()).output().map_err(|e| e.to_string());
    let upstream = git(&["rev-parse", "--abbrev-ref", "--symbolic-full-name", "@{u}"])?.status.success();
    let pushed = if upstream { git(&["push", "--quiet"])? } else { git(&["push", "--quiet", "--set-upstream", "origin", "HEAD"])? };
    if !pushed.status.success() { return Err(String::from_utf8_lossy(&pushed.stderr).lines().find(|l| !l.trim().is_empty()).unwrap_or("Push failed").trim().to_string()); }
    let file = std::env::temp_dir().join(format!("parcel-pr-{}.md", uuid::Uuid::new_v4().simple()));
    std::fs::write(&file, body).map_err(|e| e.to_string())?;
    let path = file.to_string_lossy().to_string();
    let mut args = vec!["pr", "create", "--base", base, "--title", title, "--body-file", path.as_str()];
    if draft { args.push("--draft"); }
    let out = run(&gh, root, &args);
    let _ = std::fs::remove_file(&file);
    out.map(|o| o.lines().rev().find(|l| l.starts_with("http")).unwrap_or(o.trim()).trim().to_string())
}

/// Merges pull request `number` with `method` ("squash", "merge" or "rebase"). Blocking.
/// The branch a pull request comes from (its head), refusing one opened from a fork.
pub fn pr_branch(root: &Path, number: u64) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    let json = run(&gh, root, &["pr", "view", &number.to_string(), "--json", "headRefName,isCrossRepository"])?;
    let v: Value = serde_json::from_str(&json).map_err(|e| e.to_string())?;
    if v["isCrossRepository"].as_bool() == Some(true) { return Err(format!("#{number} comes from a fork, which isn't supported")); }
    v["headRefName"].as_str().map(String::from).ok_or_else(|| format!("#{number} wasn't found"))
}

/// Marks a draft pull request ready for review.
pub fn ready_pr(root: &Path, number: u64) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    run(&gh, root, &["pr", "ready", &number.to_string()]).map(|_| format!("#{number} is ready for review"))
}

pub fn merge_pr(root: &Path, number: u64, method: &str) -> Result<String, String> {
    let gh = gh().ok_or("The gh CLI isn't installed (brew install gh).")?;
    let n = number.to_string();
    run(&gh, root, &["pr", "merge", &n, &format!("--{method}")]).map(|_| format!("Merged #{number}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rollup_failing_wins_and_skipped_are_ignored() {
        let json = r#"[{"number":4,"title":"T","url":"u","headRefName":"feat","isDraft":false,"reviewDecision":"APPROVED","author":{"login":"me"},"reviewRequests":[],
            "statusCheckRollup":[{"__typename":"CheckRun","name":"build","status":"COMPLETED","conclusion":"SUCCESS"},
                {"__typename":"CheckRun","name":"lint","status":"COMPLETED","conclusion":"FAILURE","detailsUrl":"https://x/lint"},
                {"__typename":"CheckRun","name":"docs","status":"COMPLETED","conclusion":"SKIPPED"},
                {"__typename":"StatusContext","context":"ci/legacy","state":"PENDING"}]}]"#;
        let prs = parse_prs(json, Some("me"));
        assert!(!prs[0].fork);
        let fork = parse_prs(&json.replace(r#""headRefName":"feat""#, r#""headRefName":"feat","isCrossRepository":true"#), Some("me"));
        assert!(fork[0].fork && Snapshot { prs: fork, ..Default::default() }.pr_for("feat").is_none());
        let c = prs[0].checks.clone().unwrap();
        assert_eq!((c.state, c.total, c.failed, c.pending), (CheckState::Failing, 3, 1, 1));
        assert_eq!(c.url.as_deref(), Some("https://x/lint"));
        assert!(prs[0].mine && !prs[0].asks_me);
        assert_eq!(prs[0].status(), "approved · 1 of 3 checks failing");
    }

    #[test]
    fn runs_count_only_the_newest_commit_and_newest_rerun() {
        let json = r#"[{"headSha":"b","workflowName":"CI","status":"in_progress","conclusion":""},
            {"headSha":"b","workflowName":"CI","status":"completed","conclusion":"failure"},
            {"headSha":"b","workflowName":"Lint","status":"completed","conclusion":"success"},
            {"headSha":"a","workflowName":"CI","status":"completed","conclusion":"failure"}]"#;
        let c = parse_runs(json, None, 0).unwrap();
        assert_eq!((c.state, c.total, c.pending), (CheckState::Pending, 2, 1));
    }

    #[test]
    fn a_cancelled_run_is_not_a_failure() {
        let json = r#"[{"headSha":"b","workflowName":"CI","status":"completed","conclusion":"cancelled"}]"#;
        let c = parse_runs(json, None, 0).unwrap();
        assert_eq!((c.state, c.total, c.failed, c.stopped), (CheckState::Stopped, 1, 0, 1));
        assert_eq!(c.label(), "Checks cancelled");
        // A real failure next to it still decides.
        let both = r#"[{"headSha":"b","workflowName":"CI","status":"completed","conclusion":"cancelled"},
            {"headSha":"b","workflowName":"Lint","status":"completed","conclusion":"failure"}]"#;
        assert_eq!(parse_runs(both, None, 0).unwrap().state, CheckState::Failing);
    }

    #[test]
    fn just_after_a_push_the_old_result_does_not_stand_for_the_new_commit() {
        let json = r#"[{"headSha":"old","workflowName":"CI","status":"completed","conclusion":"failure"}]"#;
        // The pushed commit is seconds old and has no run yet: starting.
        let c = parse_runs(json, Some(("new", 1000)), 1010).unwrap();
        assert_eq!((c.state, c.name.as_str()), (CheckState::Pending, "starting"));
        // Long after, a commit with no run of its own (CI skipped it) shows the last result as before.
        assert_eq!(parse_runs(json, Some(("new", 1000)), 1000 + RUN_STARTS_SECS + 1).unwrap().state, CheckState::Failing);
        // Its own run is there: that one counts.
        let own = r#"[{"headSha":"new","workflowName":"CI","status":"in_progress","conclusion":""},{"headSha":"old","workflowName":"CI","status":"completed","conclusion":"failure"}]"#;
        assert_eq!(parse_runs(own, Some(("new", 1000)), 1010).unwrap().state, CheckState::Pending);
    }

    #[test]
    fn jobs_have_a_state_and_a_duration_and_skipped_ones_are_left_out() {
        let json = r#"{"jobs":[
            {"name":"ubuntu-latest","status":"completed","conclusion":"success","url":"u1","startedAt":"2026-12-03T13:22:01Z","completedAt":"2026-12-03T13:24:11Z"},
            {"name":"windows-latest","status":"completed","conclusion":"failure","url":"u2","startedAt":"2026-12-03T13:22:01Z","completedAt":"2026-12-03T13:31:55Z"},
            {"name":"macos-latest","status":"completed","conclusion":"cancelled","url":"u3","startedAt":"0001-01-01T00:00:00Z","completedAt":"0001-01-01T00:00:00Z"},
            {"name":"docs","status":"completed","conclusion":"skipped","url":"u4"},
            {"name":"lint","status":"in_progress","conclusion":"","url":"u5","startedAt":"2026-12-03T13:22:01Z","completedAt":"0001-01-01T00:00:00Z"}]}"#;
        let jobs = parse_jobs(json);
        assert_eq!(jobs.iter().map(|j| (j.name.as_str(), j.state)).collect::<Vec<_>>(),
            [("ubuntu-latest", CheckState::Passing), ("windows-latest", CheckState::Failing), ("macos-latest", CheckState::Stopped), ("lint", CheckState::Pending)]);
        assert_eq!((jobs[0].seconds, jobs[1].seconds), (Some(130), Some(594)));
        // A job that never started has no duration.
        assert_eq!(jobs[2].seconds, None);
        assert_eq!(iso_secs("1970-01-02T00:00:01Z"), Some(86_401));
        assert_eq!(iso_secs("2026-12-03T00:00:00Z"), Some(1_796_256_000));
    }

    #[test]
    fn my_issues_first() {
        let json = r#"[{"number":1,"title":"a","url":"","assignees":[],"labels":[{"name":"bug"}]},{"number":2,"title":"b","url":"","assignees":[{"login":"me"}],"labels":[]}]"#;
        let i = parse_issues(json, Some("me"));
        assert_eq!(i.iter().map(|i| i.number).collect::<Vec<_>>(), [2, 1]);
        assert_eq!(i[1].labels, ["bug"]);
    }
}
