//! A project's tests: which command runs them, running it in the background with its output read line by line,
//! and turning that output (or a CI job's log) into results. Cargo's output is read test by test (name, outcome,
//! what a failure printed, where it panicked); the other tools give their summary and the lines that name what
//! failed, which is as far as their text goes. Nothing here touches the UI.
use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Runner { Cargo, Node, Go, Pytest }

impl Runner {
    /// Whether a run can be narrowed to some tests by name (see `command_line`).
    pub fn can_filter(self) -> bool { self == Runner::Cargo }
}

/// What runs a project's tests: the folder and the command line (run by the user's shell).
#[derive(Clone, Debug, PartialEq)]
pub struct Plan { pub runner: Runner, pub dir: PathBuf, pub line: String }

/// The project's test command, from what is in its folder: Cargo, then a `test` script in package.json (with the
/// package manager its lock file names), Go, pytest. None when there is nothing to run.
pub fn detect(dir: &Path) -> Option<Plan> {
    let has = |f: &str| dir.join(f).is_file();
    let read = |f: &str| std::fs::read_to_string(dir.join(f)).unwrap_or_default();
    let plan = |runner, line: &str| Some(Plan { runner, dir: dir.to_path_buf(), line: line.to_string() });
    if has("Cargo.toml") { return plan(Runner::Cargo, "cargo test"); }
    if has("package.json") {
        let script = serde_json::from_str::<serde_json::Value>(&read("package.json")).ok()
            .and_then(|v| v["scripts"]["test"].as_str().map(str::to_string)).unwrap_or_default();
        // `npm init` leaves a script that only says there are no tests.
        if !script.trim().is_empty() && !script.contains("no test specified") {
            let pm = if has("pnpm-lock.yaml") { "pnpm test" } else if has("yarn.lock") { "yarn test" }
                else if has("bun.lockb") || has("bun.lock") { "bun run test" } else { "npm test" };
            return plan(Runner::Node, pm);
        }
    }
    if has("go.mod") { return plan(Runner::Go, "go test ./..."); }
    let pytest = has("pytest.ini") || has("conftest.py")
        || read("pyproject.toml").contains("[tool.pytest") || read("tox.ini").contains("[pytest]") || read("setup.cfg").contains("[tool:pytest]");
    if pytest { return plan(Runner::Pytest, if cfg!(windows) { "python -m pytest -q -rfE" } else { "python3 -m pytest -q -rfE" }); }
    None
}

/// An argument for the shell, quoted.
fn quote(arg: &str) -> String {
    if cfg!(windows) { format!("\"{}\"", arg.replace('"', "\\\"")) } else { format!("'{}'", arg.replace('\'', "'\\''")) }
}

/// The plan's line; with `only`, narrowed to those tests where the tool can (Cargo: `-- --exact name…`).
pub fn command_line(plan: &Plan, only: &[String]) -> String {
    if only.is_empty() || !plan.runner.can_filter() { return plan.line.clone(); }
    format!("{} -- --exact {}", plan.line, only.iter().map(|n| quote(n)).collect::<Vec<_>>().join(" "))
}

// ───────────────────────────── reading the output ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome { Passed, Failed, Ignored }

#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    pub name: String,
    /// The test program it ran in ("unittests src/lib.rs", "doc-tests parcel"), or the file for other tools.
    pub suite: String,
    pub outcome: Outcome,
    /// What a failed test printed (the panic, the assertion), without its header.
    pub output: String,
    /// File and line of the panic as the tool printed them (relative to the workspace).
    pub at: Option<(String, u32)>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Report {
    pub cases: Vec<Case>,
    /// Totals when the tool gives only a summary (jest, vitest, pytest); the counts of `cases` otherwise.
    pub summary: Option<(usize, usize, usize)>,
    /// How many tests Cargo said it would run ("running 250 tests"), summed over its test programs.
    pub expected: usize,
    /// Nothing ran, or a program died: the lines that say why.
    pub problem: Option<String>,
}

impl Report {
    /// Passed, failed and ignored.
    pub fn counts(&self) -> (usize, usize, usize) {
        if let Some(s) = self.summary { return s; }
        let n = |o: Outcome| self.cases.iter().filter(|c| c.outcome == o).count();
        (n(Outcome::Passed), n(Outcome::Failed), n(Outcome::Ignored))
    }
    pub fn failed(&self) -> impl Iterator<Item = &Case> { self.cases.iter().filter(|c| c.outcome == Outcome::Failed) }
}

/// Removes terminal colour codes.
pub fn strip_ansi(s: &str) -> String {
    if !s.contains('\u{1b}') { return s.to_string(); }
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' { out.push(c); continue; }
        if chars.peek() == Some(&'[') {
            chars.next();
            for n in chars.by_ref() { if ('@'..='~').contains(&n) { break; } }
        }
    }
    out
}

/// The number written just before `word` in `line` ("2 failed" → 2), 0 when there is none.
fn count_before(line: &str, word: &str) -> usize {
    for (i, _) in line.match_indices(word) {
        let digits: String = line[..i].trim_end().chars().rev().take_while(|c| c.is_ascii_digit()).collect::<Vec<_>>().into_iter().rev().collect();
        if let Ok(n) = digits.parse() { return n; }
    }
    0
}

/// The file and line in what follows "panicked at": `src/x.rs:12:5:` (current Rust) or `'message', src/x.rs:12:5`.
fn panic_location(rest: &str) -> Option<(String, u32)> {
    let rest = rest.trim();
    let place = if rest.starts_with(['\'', '"']) { rest.rsplit_once(", ")?.1 } else { rest };
    let mut parts = place.trim_end_matches(':').rsplitn(3, ':');
    let (_col, line, file) = (parts.next()?, parts.next()?, parts.next()?);
    Some((file.trim().to_string(), line.parse().ok().filter(|l| *l > 0)?))
}

/// Reads a test run's lines one at a time, so results show as they come.
pub struct Parser {
    runner: Option<Runner>,
    pub report: Report,
    suite: String,
    /// A failure's text being read: the test it belongs to and its lines.
    block: Option<(String, Vec<String>)>,
    /// Lines from the first error on, before any test ran (a program that didn't compile).
    errors: Vec<String>,
    tail: VecDeque<String>,
}

impl Parser {
    /// For a run of `runner`; None reads any of the formats (a CI log of unknown tools).
    pub fn new(runner: Option<Runner>) -> Self {
        Parser { runner, report: Report::default(), suite: String::new(), block: None, errors: vec![], tail: VecDeque::new() }
    }

    pub fn feed(&mut self, raw: &str) {
        let line = strip_ansi(raw);
        let line = line.trim_end();
        self.tail.push_back(line.to_string());
        if self.tail.len() > 40 { self.tail.pop_front(); }
        // A failure's text runs to the next header.
        if self.block.is_some() {
            if line == "failures:" || line.starts_with("---- ") || line.starts_with("test result:") { self.close_block(); }
            else { if let Some((_, lines)) = &mut self.block { lines.push(line.to_string()); } return; }
        }
        if self.runner != Some(Runner::Cargo) && self.runner.is_some() { self.feed_other(line); } else { self.feed_cargo(line); if self.runner.is_none() { self.feed_other(line); } }
    }

    fn feed_cargo(&mut self, line: &str) {
        let t = line.trim_start();
        if let Some(name) = t.strip_prefix("---- ").and_then(|r| r.strip_suffix(" stdout ----").or_else(|| r.strip_suffix(" stderr ----"))) {
            self.block = Some((name.to_string(), vec![]));
            return;
        }
        if let Some(rest) = t.strip_prefix("Running ") { self.suite = rest.split(" (").next().unwrap_or(rest).trim().to_string(); return; }
        if let Some(rest) = t.strip_prefix("Doc-tests ") { self.suite = format!("doc-tests {}", rest.trim()); return; }
        if let Some(n) = t.strip_prefix("running ").and_then(|r| r.split(' ').next()).and_then(|n| n.parse::<usize>().ok()).filter(|_| t.ends_with(" tests") || t.ends_with(" test")) {
            self.report.expected += n;
            return;
        }
        if t.starts_with("test result:") { return; }
        if let Some(body) = line.strip_prefix("test ") {
            if let Some((name, status)) = body.rsplit_once(" ... ") {
                let outcome = if status.starts_with("ok") { Outcome::Passed } else if status.starts_with("FAILED") { Outcome::Failed } else if status.starts_with("ignored") { Outcome::Ignored } else { return };
                self.report.cases.push(Case { name: name.trim().to_string(), suite: self.suite.clone(), outcome, output: String::new(), at: None });
                return;
            }
        }
        // Before any test ran: what the compiler said.
        if self.report.cases.is_empty() && self.report.expected == 0 && (self.errors.is_empty() && line.starts_with("error") || !self.errors.is_empty()) && self.errors.len() < 60 {
            self.errors.push(line.to_string());
        }
    }

    /// pytest, jest, vitest and go: the lines that name a failure and the summary line.
    fn feed_other(&mut self, line: &str) {
        let t = line.trim_start();
        let mut fail = |name: &str, suite: &str, output: &str| {
            let name = name.trim().to_string();
            if name.is_empty() || self.report.cases.iter().any(|c| c.name == name) { return; }
            self.report.cases.push(Case { name, suite: suite.to_string(), outcome: Outcome::Failed, output: output.to_string(), at: None });
        };
        if let Some(rest) = line.strip_prefix("FAILED ").or_else(|| line.strip_prefix("ERROR ")).filter(|r| r.contains("::")) {
            let (name, msg) = rest.split_once(" - ").unwrap_or((rest, ""));
            fail(name, name.split("::").next().unwrap_or(""), msg);
        } else if let Some(name) = t.strip_prefix("● ").filter(|n| n.contains(" › ")) {
            fail(name, "", "");
        } else if let Some(name) = t.strip_prefix("FAIL ").map(str::trim).filter(|n| n.contains(" > ")) {
            fail(name, name.split(" > ").next().unwrap_or(""), "");
        } else if let Some(name) = t.strip_prefix("--- FAIL: ") {
            fail(name.split(" (").next().unwrap_or(name), "", "");
        } else if t.starts_with("Tests:") || t.starts_with("Tests ") && t.contains(" total") || t.starts_with("Tests ") && t.contains('(') || t.starts_with('=') && t.contains(" in ") && (t.contains(" passed") || t.contains(" failed") || t.contains(" error")) {
            let (p, f) = (count_before(t, "passed"), count_before(t, "failed") + count_before(t, "error"));
            if p + f > 0 { self.report.summary = Some((p, f, count_before(t, "skipped") + count_before(t, "todo"))); }
        }
    }

    fn close_block(&mut self) {
        let Some((name, lines)) = self.block.take() else { return };
        let at = lines.iter().find_map(|l| l.split_once("panicked at ").and_then(|(_, rest)| panic_location(rest)));
        let output = lines.join("\n").trim().to_string();
        if let Some(case) = self.report.cases.iter_mut().rev().find(|c| c.name == name) { case.output = output; case.at = at; }
        else { self.report.cases.push(Case { name, suite: self.suite.clone(), outcome: Outcome::Failed, output, at }); }
    }

    /// The run ended with `code` (None: unknown, as for a CI log). A program that didn't build or died leaves a
    /// problem with the lines that say why; a run the user stopped leaves none.
    pub fn finish(&mut self, code: Option<i32>, stopped: bool) {
        self.close_block();
        let (_, failed, _) = self.report.counts();
        if stopped || failed > 0 || matches!(code, None | Some(0)) { return; }
        let last = |n: usize| self.tail.iter().rev().take(n).rev().cloned().collect::<Vec<_>>().join("\n");
        self.report.problem = Some(if code == Some(127) { format!("The command wasn't found. Parcel runs it in a login shell, so what ~/.zprofile sets up is there; tools started from ~/.zshrc (nvm and the like) are not.\n{}", last(3)) }
            else if !self.errors.is_empty() { self.errors.join("\n") } else { last(25) }.trim().to_string());
    }
}

/// A CI log (`gh run view --log-failed`: `job<TAB>step<TAB>timestamp line`) as one report per job, in the order the
/// jobs first appear. Lines without the prefix belong to a job named "".
pub fn parse_log(text: &str) -> Vec<(String, Report)> {
    let mut jobs: Vec<(String, Parser)> = vec![];
    for raw in text.lines() {
        let mut fields = raw.splitn(3, '\t');
        let (job, rest) = match (fields.next(), fields.next(), fields.next()) { (Some(j), Some(_), Some(r)) => (j, r), _ => ("", raw) };
        // "2026-12-03T13:31:19.8117736Z line"
        let rest = match rest.split_once(' ') { Some((stamp, line)) if stamp.len() > 19 && stamp.ends_with('Z') && stamp.as_bytes()[4] == b'-' => line, _ => rest };
        let i = match jobs.iter().position(|(n, _)| n == job) { Some(i) => i, None => { jobs.push((job.to_string(), Parser::new(None))); jobs.len() - 1 } };
        jobs[i].1.feed(rest);
    }
    jobs.into_iter().map(|(name, mut p)| { p.finish(None, false); (name, p.report) }).collect()
}

// ───────────────────────────── running ─────────────────────────────

pub enum Event {
    Line(String),
    /// The process ended: its exit code, and whether it was stopped (by `Run::stop` or the time limit).
    Done { code: Option<i32>, stopped: bool },
}

/// A run in progress.
#[derive(Clone)]
pub struct Run {
    /// The process (and its group); the tests look for it.
    #[allow(dead_code)]
    pub pid: u32,
    stop: Arc<AtomicBool>,
}

impl Run {
    /// Asks it to end: the process group gets a TERM, and a KILL two seconds later if it is still there.
    pub fn stop(&self) { self.stop.store(true, Ordering::Relaxed); }
}

/// No run goes on longer than this.
const LIMIT: Duration = Duration::from_secs(30 * 60);

/// Processes of runs in progress, for `kill_all` when the app quits.
static RUNNING: Mutex<Vec<u32>> = Mutex::new(Vec::new());

/// Ends every run in progress (the app is quitting).
pub fn kill_all() {
    let pids: Vec<u32> = RUNNING.lock().map(|p| p.clone()).unwrap_or_default();
    for pid in pids { kill_group(pid, true); }
}

fn kill_group(pid: u32, hard: bool) {
    #[cfg(unix)] { let _ = Command::new("/bin/kill").args([if hard { "-KILL" } else { "-TERM" }, "--", &format!("-{pid}")]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
    #[cfg(windows)] { let _ = hard; let _ = Command::new("taskkill").args(["/T", "/F", "/PID", &pid.to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status(); }
}

/// The folders tools usually live in, which an app started from the Dock doesn't have on its PATH.
fn path_with_tool_dirs() -> std::ffi::OsString {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from) {
        dirs.extend([home.join(".cargo/bin"), home.join(".local/bin"), home.join(".bun/bin"), home.join("go/bin")]);
    }
    dirs.extend([PathBuf::from("/opt/homebrew/bin"), PathBuf::from("/usr/local/bin")]);
    std::env::join_paths(dirs).unwrap_or_default()
}

fn shell_command(line: &str) -> Command {
    #[cfg(windows)] {
        use std::os::windows::process::CommandExt as _;
        let mut c = Command::new("cmd");
        c.args(["/C", line]).creation_flags(0x0800_0000);
        c
    }
    #[cfg(not(windows))] {
        use std::os::unix::process::CommandExt as _;
        let shell = std::env::var("SHELL").ok().filter(|s| Path::new(s).is_file())
            .unwrap_or_else(|| if Path::new("/bin/zsh").is_file() { "/bin/zsh".into() } else { "/bin/sh".into() });
        // Gentle on the machine: tests are not what the user is waiting at.
        let mut c = Command::new(shell);
        c.args(["-l", "-c", &format!("exec nice -n 10 {line}")]).env_remove("ZDOTDIR").process_group(0);
        c
    }
}

/// Starts the plan's tests (only `only` where the tool can). The process runs in its own group; its output comes
/// as `Event::Line`s, then one `Event::Done`.
pub fn start(plan: &Plan, only: &[String]) -> Result<(Run, mpsc::Receiver<Event>), String> {
    let line = command_line(plan, only);
    let mut cmd = shell_command(&line);
    cmd.current_dir(&plan.dir).env("PATH", path_with_tool_dirs()).env("NO_COLOR", "1").env("CARGO_TERM_COLOR", "never").env("CI", "true")
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|e| format!("Could not start the tests: {e}"))?;
    let pid = child.id();
    if let Ok(mut r) = RUNNING.lock() { r.push(pid); }
    let (tx, rx) = mpsc::channel();
    let (closed_tx, closed_rx) = mpsc::channel::<()>();
    for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn Read + Send>)].into_iter().flatten() {
        let (tx, closed) = (tx.clone(), closed_tx.clone());
        std::thread::spawn(move || {
            let mut reader = BufReader::new(pipe);
            let mut buf = Vec::new();
            loop {
                buf.clear();
                if !matches!(reader.read_until(b'\n', &mut buf), Ok(n) if n > 0) { break; }
                let text = String::from_utf8_lossy(&buf);
                // A progress bar redraws its line with \r: only the last drawing counts.
                let mut text = text.trim_end_matches(['\n', '\r']).rsplit('\r').next().unwrap_or("").to_string();
                if text.len() > 4000 { let mut cut = 4000; while !text.is_char_boundary(cut) { cut -= 1; } text.truncate(cut); }
                if tx.send(Event::Line(text)).is_err() { break; }
            }
            let _ = closed.send(());
        });
    }
    drop(closed_tx);
    let stop = Arc::new(AtomicBool::new(false));
    let run = Run { pid, stop: stop.clone() };
    std::thread::spawn(move || {
        let started = Instant::now();
        let mut asked: Option<Instant> = None;
        let mut stopped = false;
        let status = loop {
            match child.try_wait() { Ok(Some(s)) => break Some(s), Ok(None) => {}, Err(_) => break None }
            if asked.is_none() && (stop.load(Ordering::Relaxed) || started.elapsed() > LIMIT) { stopped = true; asked = Some(Instant::now()); kill_group(pid, false); }
            if asked.is_some_and(|a| a.elapsed() > Duration::from_secs(2)) { kill_group(pid, true); let _ = child.kill(); break child.wait().ok(); }
            std::thread::sleep(Duration::from_millis(40));
        };
        // The last lines may still be in the pipes (and a stray grandchild may hold them open).
        for _ in 0..2 { let _ = closed_rx.recv_timeout(Duration::from_secs(3)); }
        if let Ok(mut r) = RUNNING.lock() { r.retain(|p| *p != pid); }
        let _ = tx.send(Event::Done { code: status.and_then(|s| s.code()), stopped });
    });
    Ok((run, rx))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(files: &[(&str, &str)]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("parcel-testrun-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&d).unwrap();
        for (f, body) in files { std::fs::write(d.join(f), body).unwrap(); }
        d
    }

    fn feed(runner: Option<Runner>, text: &str, code: Option<i32>) -> Report {
        let mut p = Parser::new(runner);
        for l in text.lines() { p.feed(l); }
        p.finish(code, false);
        p.report
    }

    #[test]
    fn the_command_comes_from_what_the_folder_has() {
        let cargo = dir(&[("Cargo.toml", "[package]")]);
        assert_eq!(detect(&cargo).map(|p| (p.runner, p.line)), Some((Runner::Cargo, "cargo test".into())));
        let npm = dir(&[("package.json", r#"{"scripts":{"test":"vitest run"}}"#)]);
        assert_eq!(detect(&npm).unwrap().line, "npm test");
        let pnpm = dir(&[("package.json", r#"{"scripts":{"test":"jest"}}"#), ("pnpm-lock.yaml", "")]);
        assert_eq!(detect(&pnpm).unwrap().line, "pnpm test");
        // The script `npm init` writes says there are no tests.
        let placeholder = dir(&[("package.json", r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#)]);
        assert_eq!(detect(&placeholder), None);
        assert_eq!(detect(&dir(&[("go.mod", "module x")])).unwrap().runner, Runner::Go);
        assert_eq!(detect(&dir(&[("pytest.ini", "[pytest]")])).unwrap().runner, Runner::Pytest);
        assert_eq!(detect(&dir(&[("README.md", "x")])), None);
        // A Tauri-style folder with both: Cargo first.
        assert_eq!(detect(&dir(&[("Cargo.toml", ""), ("package.json", r#"{"scripts":{"test":"x"}}"#)])).unwrap().runner, Runner::Cargo);
        for d in [cargo, npm, pnpm, placeholder] { let _ = std::fs::remove_dir_all(d); }
    }

    #[test]
    fn a_run_can_be_narrowed_to_the_tests_that_failed() {
        let plan = Plan { runner: Runner::Cargo, dir: PathBuf::new(), line: "cargo test".into() };
        assert_eq!(command_line(&plan, &[]), "cargo test");
        if !cfg!(windows) {
            assert_eq!(command_line(&plan, &["git::tests::a".into(), "src/lib.rs - it's (line 3)".into()]), "cargo test -- --exact 'git::tests::a' 'src/lib.rs - it'\\''s (line 3)'");
        }
        // Tools that can't filter run everything.
        let npm = Plan { runner: Runner::Node, ..plan };
        assert_eq!(command_line(&npm, &["x".into()]), "cargo test");
    }

    const CARGO: &str = "   Compiling parcel v1.0.0\n    Finished `test` profile [unoptimized + debuginfo] target(s) in 3.1s\n     Running unittests src/main.rs (target/debug/deps/parcel-abc)\n\nrunning 4 tests\ntest git::tests::one ... ok\ntest git::tests::two ... FAILED\ntest ws::three ... ignored\ntest agents::four - should panic ... ok\n\nfailures:\n\n---- git::tests::two stdout ----\n\nthread 'git::tests::two' (604) panicked at src\\git.rs:1734:9:\nassertion `left == right` failed\n  left: \"v1\\r\\n\"\n right: \"v1\\n\"\nnote: run with `RUST_BACKTRACE=1` environment variable to display a backtrace\n\n\nfailures:\n    git::tests::two\n\ntest result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out; finished in 0.10s\n\n   Doc-tests parcel\n\nrunning 1 test\ntest src/lib.rs - doc (line 3) ... ok\n\ntest result: ok. 1 passed; 0 failed; 0 ignored\n";

    #[test]
    fn cargo_output_is_read_test_by_test_with_the_failure_and_where_it_panicked() {
        let r = feed(Some(Runner::Cargo), CARGO, Some(101));
        assert_eq!(r.counts(), (3, 1, 1));
        assert_eq!(r.expected, 5);
        let two = r.cases.iter().find(|c| c.name == "git::tests::two").unwrap();
        assert_eq!((two.outcome, two.suite.as_str()), (Outcome::Failed, "unittests src/main.rs"));
        assert_eq!(two.at, Some(("src\\git.rs".into(), 1734)));
        assert!(two.output.starts_with("thread 'git::tests::two'") && two.output.contains("left:") && two.output.ends_with("backtrace"));
        assert!(r.cases.iter().any(|c| c.name == "agents::four - should panic" && c.outcome == Outcome::Passed));
        assert_eq!(r.cases.last().unwrap().suite, "doc-tests parcel");
        // The tests ran and one failed: nothing else is wrong.
        assert_eq!(r.problem, None);
    }

    #[test]
    fn the_older_panic_format_and_colours_are_read_too() {
        let text = "\u{1b}[32mtest a::b ... \u{1b}[31mFAILED\u{1b}[0m\n---- a::b stdout ----\nthread 'a::b' panicked at 'it broke, badly', src/a.rs:7:5\n\nfailures:\n";
        let r = feed(Some(Runner::Cargo), text, Some(101));
        // The colour codes sit inside the line: stripped before it is read.
        let case = r.cases.iter().find(|c| c.name == "a::b").unwrap();
        assert_eq!((case.outcome, case.at.clone()), (Outcome::Failed, Some(("src/a.rs".into(), 7))));
    }

    #[test]
    fn a_program_that_does_not_build_leaves_the_compiler_errors() {
        let text = "   Compiling x v0.1.0\nerror[E0425]: cannot find value `y` in this scope\n --> src/lib.rs:3:5\n  |\n3 |     y\n  |     ^ not found\n\nerror: could not compile `x` (lib test) due to 1 previous error\n";
        let r = feed(Some(Runner::Cargo), text, Some(101));
        assert!(r.cases.is_empty());
        let problem = r.problem.unwrap();
        assert!(problem.starts_with("error[E0425]") && problem.contains("could not compile"), "{problem}");
    }

    #[test]
    fn a_missing_command_says_so() {
        let r = feed(Some(Runner::Node), "zsh:1: command not found: npm\n", Some(127));
        assert!(r.problem.unwrap().contains("wasn't found"));
        // Stopped by the user: not a problem.
        let mut p = Parser::new(Some(Runner::Cargo));
        p.feed("running 3 tests");
        p.finish(None, true);
        assert_eq!(p.report.problem, None);
    }

    #[test]
    fn other_tools_give_their_summary_and_the_names_that_failed() {
        let py = feed(Some(Runner::Pytest), "tests/test_a.py .F\n=========== short test summary info ===========\nFAILED tests/test_a.py::test_two - AssertionError: 1 != 2\n======== 1 failed, 4 passed, 2 skipped in 0.31s ========\n", Some(1));
        assert_eq!(py.counts(), (4, 1, 2));
        let c = py.failed().next().unwrap();
        assert_eq!((c.name.as_str(), c.suite.as_str(), c.output.as_str()), ("tests/test_a.py::test_two", "tests/test_a.py", "AssertionError: 1 != 2"));
        let jest = feed(Some(Runner::Node), "FAIL src/a.test.js\n  ● math › adds\n\n    expect(received)\n\nTests:       1 failed, 2 passed, 3 total\n", Some(1));
        assert_eq!((jest.counts(), jest.failed().next().map(|c| c.name.clone())), ((2, 1, 0), Some("math › adds".into())));
        let vitest = feed(Some(Runner::Node), " FAIL  src/a.test.ts > adds > carries\n      Tests  1 failed | 2 passed (3)\n", Some(1));
        assert_eq!((vitest.counts(), vitest.failed().next().map(|c| c.name.clone())), ((2, 1, 0), Some("src/a.test.ts > adds > carries".into())));
        let go = feed(Some(Runner::Go), "--- FAIL: TestAdd (0.00s)\n    add_test.go:9: got 3\nFAIL\nFAIL\tx/y\t0.004s\n", Some(1));
        assert_eq!(go.failed().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["TestAdd"]);
    }

    #[test]
    fn a_ci_log_is_split_by_job_and_loses_its_prefixes() {
        let log = "windows-latest\tTest\t2026-12-03T13:31:19.8117736Z test git::a ... FAILED\nwindows-latest\tTest\t2026-12-03T13:31:19.9Z test git::b ... ok\nwindows-latest\tTest\t2026-12-03T13:31:53.9Z ---- git::a stdout ----\nwindows-latest\tTest\t2026-12-03T13:31:53.9Z thread 'git::a' (1) panicked at src\\git.rs:10:9:\nwindows-latest\tTest\t2026-12-03T13:31:53.9Z boom\nwindows-latest\tTest\t2026-12-03T13:31:53.9Z \nwindows-latest\tTest\t2026-12-03T13:31:53.9Z failures:\nmacos-latest\tTest\t2026-12-03T13:40:00.0Z test git::a ... ok\n";
        let jobs = parse_log(log);
        assert_eq!(jobs.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(), ["windows-latest", "macos-latest"]);
        assert_eq!(jobs[0].1.counts(), (1, 1, 0));
        assert_eq!(jobs[0].1.cases[0].at, Some(("src\\git.rs".into(), 10)));
        assert_eq!(jobs[1].1.counts(), (1, 0, 0));
    }

    #[cfg(unix)]
    fn drain(rx: mpsc::Receiver<Event>, p: &mut Parser) -> (Option<i32>, bool) {
        loop {
            match rx.recv_timeout(Duration::from_secs(120)).expect("the run ended") {
                Event::Line(l) => p.feed(&l),
                Event::Done { code, stopped } => { p.finish(code, stopped); return (code, stopped); }
            }
        }
    }

    /// A real crate, built and run by the real cargo: one passing and one failing test, then only the failing one.
    #[cfg(unix)]
    #[test]
    fn a_real_cargo_run_streams_its_results_and_can_be_narrowed() {
        if !crate::deploy::find_bin("cargo").is_some() { return; }
        let d = dir(&[("Cargo.toml", "[package]\nname = \"probe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[workspace]\n")]);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/lib.rs"), "#[cfg(test)] mod t { #[test] fn adds() { assert_eq!(1 + 1, 2); } #[test] fn breaks() { assert_eq!(1 + 1, 3, \"two is not three\"); } }\n").unwrap();
        let plan = detect(&d).unwrap();
        let (_run, rx) = start(&plan, &[]).unwrap();
        let mut parser = Parser::new(Some(plan.runner));
        let (code, stopped) = drain(rx, &mut parser);
        assert_eq!((code, stopped), (Some(101), false));
        assert_eq!(parser.report.counts(), (1, 1, 0), "{:?}", parser.report);
        let broke = parser.report.failed().next().unwrap();
        assert_eq!(broke.name, "t::breaks");
        assert_eq!(broke.at.as_ref().map(|(f, l)| (f.as_str(), *l)), Some(("src/lib.rs", 1)));
        assert!(broke.output.contains("two is not three"));
        // Only the one that failed.
        let (_run, rx) = start(&plan, &["t::breaks".to_string()]).unwrap();
        let mut again = Parser::new(Some(plan.runner));
        drain(rx, &mut again);
        assert_eq!((again.report.counts(), again.report.expected), ((0, 1, 0), 1));
        let _ = std::fs::remove_dir_all(d);
    }

    #[cfg(unix)]
    #[test]
    fn a_run_can_be_stopped() {
        let plan = Plan { runner: Runner::Go, dir: std::env::temp_dir(), line: "sleep 60".into() };
        let (run, rx) = start(&plan, &[]).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        let at = Instant::now();
        run.stop();
        let mut parser = Parser::new(Some(Runner::Go));
        let (_, stopped) = drain(rx, &mut parser);
        assert!(stopped && at.elapsed() < Duration::from_secs(8));
        assert_eq!(parser.report.problem, None);
        assert!(RUNNING.lock().unwrap().iter().all(|p| *p != run.pid));
    }
}
