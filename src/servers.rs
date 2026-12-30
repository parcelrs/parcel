//! What is running for development on this computer: servers (processes listening on TCP ports), watchers (rebuild
//! on every change, listen on nothing) and checks (lint, types, tests, builds: run once and end), each with its
//! project, memory, CPU and uptime, and the programs that use the most memory or CPU. Checks that ended are
//! remembered for a few minutes. Uses `lsof` and `ps` on macOS and Linux, `netstat` and `tasklist` on Windows
//! (where only servers are found: the process list there has no command lines or folders).
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct Proc { pub pid: u32, pub ppid: u32, pub rss: u64, pub cpu: f32, pub uptime: u64, pub name: String, /// Full command line ("pnpm dev", "node scripts/build.js").
    pub args: String, /// Depth in the server's process tree (0 = the command that started it).
    pub depth: usize }

#[derive(Clone, Debug, Default)]
pub struct Server {
    pub port: u16,
    pub pid: u32,
    /// Executable name ("node", "vite", "workerd"…).
    pub name: String,
    /// Root command line ("pnpm dev", "python3 -m http.server 3000").
    pub command: String,
    pub cwd: Option<PathBuf>,
    /// Project folder (nearest package.json / Cargo.toml / .git above the working directory).
    pub root: Option<PathBuf>,
    pub project: Option<String>,
    pub branch: Option<String>,
    pub uptime: u64,
    /// Memory and CPU of the listening process and everything it started.
    pub rss: u64,
    pub cpu: f32,
    pub procs: Vec<Proc>,
    /// Parent chain (closest first), used to find the terminal that started it.
    pub ancestors: Vec<u32>,
}

/// A dev process that listens on no port.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Kind {
    /// Rebuilds or reruns on every change and stays (`pnpm dev`, `tsc --watch`, `nodemon`).
    #[default]
    Watcher,
    /// Runs once and ends: lint, types, tests, a build.
    Check,
}

/// A watcher or a check: the command a person (or an agent) started, with everything it started in turn.
#[derive(Clone, Debug, Default)]
pub struct Job {
    pub kind: Kind,
    /// The process the command started as ("pnpm verify"): stopping it stops the rest.
    pub pid: u32,
    /// The command line as it was run.
    pub command: String,
    pub project: String,
    pub uptime: u64,
    /// Memory and CPU of the command and everything it started.
    pub rss: u64,
    pub cpu: f32,
    pub procs: Vec<Proc>,
    /// Parent chain (closest first), used to find the terminal that started it.
    pub ancestors: Vec<u32>,
}

/// The processes of one program (or app) together: what a browser or a language server costs as a whole.
#[derive(Clone, Debug, Default)]
pub struct Heavy { pub name: String, pub rss: u64, pub cpu: f32, pub count: usize }

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub servers: Vec<Server>,
    /// Watchers and checks.
    pub jobs: Vec<Job>,
    /// The programs using the most memory or CPU, memory first.
    pub heavy: Vec<Heavy>,
    pub total_mem: u64,
    pub used_mem: u64,
    /// Of all cores together, 0–100.
    pub total_cpu: f32,
}

impl Snapshot {
    /// Everything listed (servers, watchers, checks): two commands may share a process tree, each process is counted once.
    pub fn dev_mem(&self) -> u64 { self.unique_procs().map(|p| p.rss).sum() }
    pub fn dev_cpu(&self) -> f32 { self.unique_procs().map(|p| p.cpu).sum() }
    fn unique_procs(&self) -> impl Iterator<Item = &Proc> {
        let mut seen = HashSet::new();
        self.servers.iter().flat_map(|s| s.procs.iter()).chain(self.jobs.iter().flat_map(|j| j.procs.iter())).filter(move |p| seen.insert(p.pid))
    }
    /// How many servers, watchers and checks are running.
    pub fn counts(&self) -> (usize, usize, usize) {
        let kind = |k: Kind| self.jobs.iter().filter(|j| j.kind == k).count();
        (self.servers.len(), kind(Kind::Watcher), kind(Kind::Check))
    }
    pub fn running(&self) -> usize { let (s, w, c) = self.counts(); s + w + c }
}

/// Idle for good: up for half a day and using next to no CPU. Likely forgotten.
pub fn forgotten(uptime: u64, cpu: f32) -> bool { uptime >= 12 * 3600 && cpu < 1. }

fn run(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd).args(args).stderr(std::process::Stdio::null()).output().map(|o| String::from_utf8_lossy(&o.stdout).into_owned()).unwrap_or_default()
}

/// `[[dd-]hh:]mm:ss` → seconds.
fn parse_etime(s: &str) -> u64 {
    let (days, rest) = s.split_once('-').map(|(d, r)| (d.parse().unwrap_or(0), r)).unwrap_or((0u64, s));
    let parts: Vec<u64> = rest.split(':').map(|p| p.parse().unwrap_or(0)).collect();
    let secs = match parts.as_slice() { [h, m, s] => h * 3600 + m * 60 + s, [m, s] => m * 60 + s, [s] => *s, _ => 0 };
    days * 86400 + secs
}

/// How the Python of Xcode, Homebrew and python.org shows on macOS: it runs from inside a small app of its own.
const PYTHON_APP: &str = "/Python.app/Contents/MacOS/Python";

/// The program's path; that Python is a program like any other, not an app ("python3").
fn program(path: String) -> String { if path.ends_with(PYTHON_APP) { "python3".into() } else { path } }

/// Apps and system services that listen on ports but are not dev servers.
fn is_system(path: &str) -> bool {
    path.contains(".app/Contents") || path.starts_with("/System/") || path.starts_with("/usr/libexec/") || path.starts_with("/usr/sbin/")
        || path.starts_with("/sbin/") || path.contains("\\Windows\\") || path.starts_with("/Library/Apple/")
}

/// Programs that run dev servers. A listener counts only when it or a process between it and the
/// shell is one of these, so desktop apps and agent CLIs with local ports stay out of the list.
fn is_dev_tool(path: &str) -> bool {
    let name = Path::new(path).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default();
    let name = name.trim_end_matches(".exe");
    matches!(name, "node" | "bun" | "deno" | "npm" | "npx" | "pnpm" | "yarn" | "workerd" | "wrangler" | "vite" | "next" | "nuxt" | "astro"
        | "python" | "python3" | "uvicorn" | "gunicorn" | "flask" | "hypercorn" | "ruby" | "rails" | "puma" | "bundle" | "php" | "php-fpm" | "frankenphp"
        | "cargo" | "trunk" | "go" | "air" | "java" | "gradle" | "mvn" | "dotnet" | "hugo" | "jekyll" | "elixir" | "beam.smp" | "mix" | "caddy" | "docker-proxy")
        || name.starts_with("python3.") || name.starts_with("php8") || name.starts_with("node")
}

fn is_shell(path: &str) -> bool {
    let name = Path::new(path.trim_start_matches('-')).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    matches!(name.as_str(), "zsh" | "bash" | "sh" | "fish" | "dash" | "nu" | "pwsh" | "powershell.exe" | "cmd.exe" | "login" | "tmux" | "screen" | "parcel")
}

fn is_parcel(path: &str) -> bool {
    Path::new(path).file_stem().is_some_and(|n| n.to_string_lossy().eq_ignore_ascii_case("parcel"))
}

/// An agent CLI (Claude Code, Codex…), run as its own binary or through node/bun ("node /…/bin/codex").
fn is_agent(p: &Proc) -> bool {
    // The New menu's agents, and others started by typing their name (each runs commands its own way: in a shell,
    // directly, or through a service of its own).
    let mut agents: Vec<String> = crate::agents::cli_tools().into_iter().map(|t| t.command).collect();
    agents.extend(["antigravity", "cursor", "gemini", "aider", "amp", "goose", "crush", "hermes", "kiro", "factory", "opencode-pty"].map(String::from));
    let named = |s: &str| Path::new(s).file_stem().is_some_and(|n| agents.iter().any(|a| n.to_string_lossy() == *a));
    named(&p.name) || p.args.split_whitespace().take(2).any(named)
}

fn project_of(cwd: &Path) -> Option<(PathBuf, String)> {
    let home = dirs::home_dir();
    let mut dir = Some(cwd);
    while let Some(d) = dir {
        if home.as_deref() == Some(d) || d.parent().is_none() { break; }
        let pkg = d.join("package.json");
        if pkg.exists() {
            let name = std::fs::read_to_string(&pkg).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()).and_then(|v| v["name"].as_str().map(String::from));
            return Some((d.to_path_buf(), name.unwrap_or_else(|| folder(d))));
        }
        if d.join("Cargo.toml").exists() || d.join(".git").exists() || d.join("pyproject.toml").exists() || d.join("go.mod").exists() || d.join("composer.json").exists() {
            return Some((d.to_path_buf(), folder(d)));
        }
        dir = d.parent();
    }
    None
}

fn folder(d: &Path) -> String { d.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() }

fn branch(root: &Path) -> Option<String> {
    let out = Command::new("git").arg("-C").arg(root).args(["rev-parse", "--abbrev-ref", "HEAD"]).stderr(std::process::Stdio::null()).output().ok()?;
    let b = String::from_utf8_lossy(&out.stdout).trim().to_string();
    (out.status.success() && !b.is_empty()).then_some(b)
}

/// The servers among the listening sockets `(port, pid, executable)`, given the process table and the listeners'
/// working folders. Pure over its inputs (apart from reading project folders), so it is tested on made-up tables.
fn find_servers(listeners: Vec<(u16, u32, String)>, procs: &[Proc], cwds: &HashMap<u32, PathBuf>) -> Vec<Server> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs { children.entry(p.ppid).or_default().push(p.pid); }
    let mut servers: Vec<Server> = vec![];
    let listener_pids: std::collections::HashSet<u32> = listeners.iter().map(|(_, pid, _)| *pid).collect();
    for (port, pid, path) in listeners {
        if is_system(&path) || servers.iter().any(|s| s.port == port) { continue; }
        let cwd = cwds.get(&pid).cloned().filter(|c| c != Path::new("/"));
        if cwd.is_none() && !cfg!(windows) { continue; }
        let mut ancestors = vec![]; let mut cur = by_pid.get(&pid).map(|p| p.ppid);
        while let Some(pp) = cur { if pp <= 1 || ancestors.len() > 32 { break; } ancestors.push(pp); cur = by_pid.get(&pp).map(|p| p.ppid); }
        // The whole command, not just the listener: climb to the process the user's shell started
        // ("pnpm dev"), then take everything under it (workers, esbuild, vite…). A shell that a dev tool started
        // itself (the `sh -c` pnpm and npm run scripts through) is part of the command, not the user's shell.
        let mut top = pid;
        for (i, a) in ancestors.iter().enumerate() {
            let Some(pr) = by_pid.get(a) else { break };
            // An agent ends the climb as a shell does: Claude Code runs commands in a shell, but Codex (and others)
            // start them directly, and the agent's own port must not stand for the server it started.
            if is_system(&pr.name) || pr.name.contains(".app/") || is_agent(pr) { break; }
            if is_shell(&pr.name) {
                let script_shell = ancestors.get(i + 1).and_then(|n| by_pid.get(n)).is_some_and(|n| is_dev_tool(&n.name) && !is_agent(n));
                if !script_shell { break; }
            }
            top = *a;
        }
        // Ports opened by a child of another listening process (a framework's inner workers, inspector
        // ports) belong to that server's row. Only the command's own tree counts: above the shell sit the
        // terminal host (Parcel, an editor) and agent CLIs, whose own ports must not swallow servers started under them.
        let own = ancestors.iter().position(|a| *a == top).map_or(0, |i| i + 1);
        if ancestors[..own].iter().any(|a| listener_pids.contains(a)) { continue; }
        let chain = std::iter::once(pid).chain(ancestors.iter().copied().take_while(|a| *a != top)).chain(std::iter::once(top));
        let in_project = cwd.as_deref().and_then(project_of).is_some_and(|(r, _)| path.starts_with(r.to_string_lossy().as_ref()));
        // Agent CLIs' own ports (their MCP servers, IDE bridges) are not the user's servers.
        if by_pid.get(&top).is_some_and(|p| is_agent(p)) { continue; }
        // Anything started from a terminal counts, whatever it is written in (a compiled binary, redis, a script);
        // otherwise (launchd, apps) only known dev tools or programs inside a project do.
        let from_terminal = ancestors.get(own).and_then(|a| by_pid.get(a)).is_some_and(|p| is_shell(&p.name) || is_parcel(&p.name) || is_agent(p));
        if !from_terminal && !in_project && !chain.filter_map(|p| by_pid.get(&p)).any(|p| is_dev_tool(&p.name)) && !is_dev_tool(&path) { continue; }
        let mut tree = vec![]; let mut stack = vec![(top, 0usize)];
        while let Some((p, depth)) = stack.pop() {
            if let Some(proc_) = by_pid.get(&p) { let mut c = (*proc_).clone(); c.depth = depth; tree.push(c); }
            if let Some(c) = children.get(&p) { let mut c = c.clone(); c.sort_by(|a, b| b.cmp(a)); stack.extend(c.into_iter().map(|k| (k, depth + 1))); }
        }
        let me = by_pid.get(&pid).copied().cloned().unwrap_or(Proc { pid, name: path.clone(), ..Default::default() });
        let started = by_pid.get(&top).map(|p| p.uptime).unwrap_or(me.uptime);
        let command = by_pid.get(&top).map(|p| if p.args.is_empty() { p.name.clone() } else { p.args.clone() }).unwrap_or_else(|| if me.args.is_empty() { me.name.clone() } else { me.args.clone() });
        let (root, project) = cwd.as_deref().and_then(project_of).map(|(r, n)| (Some(r), Some(n))).unwrap_or((None, None));
        servers.push(Server {
            port, pid, name: Path::new(&me.name).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or(me.name.clone()),
            command, branch: root.as_deref().and_then(branch), root, project, cwd, uptime: started,
            rss: tree.iter().map(|p| p.rss).sum(), cpu: tree.iter().map(|p| p.cpu).sum(), procs: tree, ancestors,
        });
    }
    servers.sort_by_key(|s| s.port);
    servers
}

/// One pass: about 30–60 ms on macOS, so it runs on a background thread.
pub fn scan() -> Snapshot {
    let (listeners, procs) = if cfg!(windows) { scan_windows() } else { scan_unix() };
    let candidates: Vec<(u32, Kind)> = procs.iter().filter_map(|p| classify(&p.args, &p.name).map(|k| (p.pid, k))).collect();
    let listener_pids: Vec<u32> = listeners.iter().map(|(_, pid, _)| *pid).collect();
    let cwds = read_cwds(&listener_pids, &candidates, &procs);
    let servers = find_servers(listeners, &procs, &cwds);
    let server_pids: HashSet<u32> = servers.iter().flat_map(|s| s.procs.iter().map(|p| p.pid)).collect();
    let jobs = find_jobs(&candidates, &procs, &cwds, &server_pids);
    // A failed `ps` (an empty table) must not read as every check having ended.
    if !procs.is_empty() { track(&jobs); }
    let (total_mem, free_mem) = memory();
    let used_mem = total_mem.saturating_sub(free_mem);
    let cores = std::thread::available_parallelism().map(|n| n.get() as f32).unwrap_or(8.).max(1.);
    let total_cpu = (procs.iter().map(|p| p.cpu).sum::<f32>() / cores).clamp(0., 100.);
    Snapshot { servers, jobs, heavy: heaviest(&procs), total_mem, used_mem, total_cpu }
}

/// Working folders already read for processes that may be watchers or checks: pid → (command line, uptime when read,
/// folder). A pid now held by another command (a different line, or a shorter uptime) is read again.
static CWD_CACHE: Mutex<Option<HashMap<u32, (String, u64, PathBuf)>>> = Mutex::new(None);

/// The working folders of the listeners (read every scan) and of the candidates (read once while they live), so a
/// quiet scan runs no `lsof` for them.
fn read_cwds(listeners: &[u32], candidates: &[(u32, Kind)], procs: &[Proc]) -> HashMap<u32, PathBuf> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let mut need: Vec<u32> = listeners.to_vec();
    let mut known: HashMap<u32, PathBuf> = HashMap::new();
    {
        let mut g = CWD_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = g.get_or_insert_with(HashMap::new);
        cache.retain(|pid, _| candidates.iter().any(|c| c.0 == *pid));
        for (pid, _) in candidates {
            let Some(p) = by_pid.get(pid) else { continue };
            match cache.get(pid) {
                Some((args, up, cwd)) if *args == p.args && p.uptime >= *up => { known.insert(*pid, cwd.clone()); }
                _ => need.push(*pid),
            }
        }
    }
    need.sort_unstable();
    need.dedup();
    let mut read = cwds(&need);
    {
        let mut g = CWD_CACHE.lock().unwrap_or_else(|e| e.into_inner());
        let cache = g.get_or_insert_with(HashMap::new);
        // A folder that could not be read is not remembered: it is tried again next time.
        for (pid, _) in candidates {
            if let (Some(p), Some(cwd)) = (by_pid.get(pid), read.get(pid)) { cache.insert(*pid, (p.args.clone(), p.uptime, cwd.clone())); }
        }
    }
    read.extend(known);
    read
}

/// The words of a command line that say what it is: lowercase, folders and extensions taken off the program and
/// scripts, flags kept whole ("node /x/node_modules/.bin/vite --Host" → ["node", "vite", "--host"]).
fn words(args: &str, name: &str) -> Vec<String> {
    let line = if args.trim().is_empty() { name } else { args };
    line.split_whitespace().take(32).map(|w| {
        if w.starts_with('-') { return w.to_lowercase(); }
        let base = Path::new(w).file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_else(|| w.to_lowercase());
        let base = base.trim_end_matches(".exe");
        for ext in [".js", ".mjs", ".cjs", ".ts"] { if let Some(b) = base.strip_suffix(ext) { return b.to_string(); } }
        base.to_string()
    }).collect()
}

/// Programs that run another program or a script ("node vite.js", "python -m pytest").
fn is_launcher(w: &str) -> bool {
    matches!(w, "node" | "nodejs" | "deno" | "tsx" | "ts-node" | "npx" | "bunx" | "pnpx" | "python" | "python3" | "ruby" | "php")
        || w.starts_with("python3.") || (w.starts_with("node") && w[4..].chars().all(|c| c.is_ascii_digit() || c == '.'))
}

/// Build and check tools that can also watch (`--watch`, `watch`), beyond the programs `is_dev_tool` knows.
const TOOLS: [&str; 22] = ["tsc", "eslint", "vitest", "jest", "webpack", "rollup", "esbuild", "sass", "tailwindcss", "parcel", "gulp", "tsx", "nodemon",
    "vite", "next", "nuxt", "astro", "swc", "babel", "less", "stylus", "svelte-check"];

/// What a script of package.json is by its name: `dev` and `watch` stay; `test`, `lint`, `build` and the like end.
fn script_kind(script: &str) -> Option<Kind> {
    let s = script.to_lowercase();
    if s.contains("watch") { return Some(Kind::Watcher); }
    match s.split(':').next().unwrap_or("") {
        "dev" | "serve" | "start" | "develop" => Some(Kind::Watcher),
        "test" | "tests" | "lint" | "typecheck" | "type-check" | "tsc" | "check" | "verify" | "ci" | "build" | "e2e" | "format" | "fmt" | "prettier"
            | "coverage" | "spec" | "validate" | "compile" | "unit" | "integration" | "bench" => Some(Kind::Check),
        _ => None,
    }
}

/// What a command line is, when it is a dev process that listens on no port: a watcher that goes on rebuilding, or a
/// check that runs once (lint, types, tests, builds). Nothing else is: editors' helpers, shells and daemons are not.
fn classify(args: &str, name: &str) -> Option<Kind> { kind_of(&words(args, name)) }

fn kind_of(w: &[String]) -> Option<Kind> {
    let prog = w.first()?.as_str();
    let watch_flag = w.iter().any(|x| x == "--watch" || x == "--watchall" || (x.starts_with("--watch=") && !x.ends_with("=false")));
    // `cargo watch`, `tsx watch`, `gulp watch`, `parcel watch`: the word right after the program.
    let watch_word = w.iter().skip(1).take(3).any(|x| x == "watch");
    if (watch_flag || watch_word) && (is_dev_tool(prog) || is_launcher(prog) || TOOLS.contains(&prog)) { return Some(Kind::Watcher); }
    // The tool: the program itself, or what a launcher runs (flags between them are skipped).
    let mut i = 0;
    while i < w.len() && is_launcher(&w[i]) { i += 1; while i < w.len() && w[i].starts_with('-') { i += 1; } }
    let tool = w.get(i)?.as_str();
    let rest = &w[i + 1..];
    let sub = rest.iter().find(|x| !x.starts_with('-')).map(|s| s.as_str()).unwrap_or("");
    let has = |f: &str| rest.iter().any(|x| x == f);
    if has("-w") && matches!(tool, "tsc" | "rollup" | "webpack" | "tailwindcss" | "sass" | "esbuild") { return Some(Kind::Watcher); }
    match tool {
        "nodemon" | "watchexec" | "cargo-watch" => Some(Kind::Watcher),
        // The helper other tools keep around, not a build.
        "esbuild" if rest.iter().any(|x| x.starts_with("--service")) => None,
        "pnpm" | "npm" | "yarn" | "bun" => {
            // Flags that take a value ("--filter web test") are skipped with it.
            let mut k = 0;
            while k < rest.len() && rest[k].starts_with('-') { k += if matches!(rest[k].as_str(), "--filter" | "-f" | "--cwd" | "-c" | "--prefix" | "--workspace") { 2 } else { 1 }; }
            let first = rest.get(k)?.as_str();
            match first {
                "exec" | "dlx" | "x" => kind_of(rest.get(k + 1..).unwrap_or(&[])),
                "run" | "run-script" => rest.get(k + 1..).unwrap_or(&[]).iter().find(|x| !x.starts_with('-')).and_then(|s| script_kind(s)),
                "test" | "t" | "tst" => Some(Kind::Check),
                other => script_kind(other),
            }
        }
        "tsc" | "vue-tsc" | "eslint" | "vitest" | "jest" | "mocha" | "ava" | "prettier" | "stylelint" | "biome" | "oxlint" | "svelte-check" | "xcodebuild" | "swiftc"
            | "rustc" | "pytest" | "ruff" | "mypy" | "pyright" | "flake8" | "rubocop" | "rspec" | "phpunit" | "phpstan" | "psalm" | "gradle" | "gradlew" | "mvn" | "mvnw" => Some(Kind::Check),
        "cargo" => matches!(sub, "build" | "b" | "check" | "c" | "test" | "t" | "clippy" | "fmt" | "nextest" | "bench" | "doc").then_some(Kind::Check),
        "go" => matches!(sub, "test" | "build" | "vet").then_some(Kind::Check),
        "swift" | "dotnet" => matches!(sub, "build" | "test" | "publish").then_some(Kind::Check),
        "next" | "nuxt" | "astro" => matches!(sub, "build" | "lint" | "check").then_some(Kind::Check),
        "vite" => (sub == "build").then_some(Kind::Check),
        "playwright" => (sub == "test").then_some(Kind::Check),
        "cypress" => (sub == "run").then_some(Kind::Check),
        "turbo" | "nx" => matches!(sub, "run" | "build" | "test" | "lint").then_some(Kind::Check),
        "parcel" => (sub == "build").then_some(Kind::Check),
        // Bundlers and compilers run once unless they were told to watch (checked above); `webpack serve` is a server.
        "webpack" | "rollup" | "esbuild" | "sass" | "tailwindcss" => (sub != "serve").then_some(Kind::Check),
        _ => None,
    }
}

/// The same for a line a person typed in a shell ("cd web && pnpm test"): any command of it that is a check.
fn classify_line(line: &str) -> Option<Kind> {
    line.split(['&', ';', '|']).find_map(|part| {
        // Variables set in front ("CI=1 pnpm test") and `time` are not the command.
        let part: Vec<&str> = part.split_whitespace().skip_while(|t| *t == "time" || (t.contains('=') && !t.starts_with('-'))).collect();
        (!part.is_empty()).then(|| classify(&part.join(" "), "")).flatten()
    })
}

/// Watchers and checks among the process table: each command appears once, as the process the user's shell (or an
/// agent, or Parcel) started, with everything it started under it. Only those working in a project count, and
/// not what already belongs to a server. `candidates` are the processes `classify` found. Pure over its inputs
/// (apart from reading project folders), so it is tested on made-up tables.
fn find_jobs(candidates: &[(u32, Kind)], procs: &[Proc], cwds: &HashMap<u32, PathBuf>, server_pids: &HashSet<u32>) -> Vec<Job> {
    let by_pid: HashMap<u32, &Proc> = procs.iter().map(|p| (p.pid, p)).collect();
    let parents = |pid: u32| -> Vec<u32> {
        let mut out = vec![]; let mut cur = by_pid.get(&pid).map(|p| p.ppid);
        while let Some(pp) = cur { if pp <= 1 || out.len() > 32 { break; } out.push(pp); cur = by_pid.get(&pp).map(|p| p.ppid); }
        out
    };
    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    for p in procs { children.entry(p.ppid).or_default().push(p.pid); }
    // The command each candidate belongs to. The climb stops at the user's shell, an agent and Parcel: what they
    // run is a command of its own, and they are not part of it.
    let mut groups: Vec<(u32, Vec<(u32, Kind)>)> = vec![];
    for &(pid, kind) in candidates {
        let Some(me) = by_pid.get(&pid) else { continue };
        if server_pids.contains(&pid) || is_agent(me) { continue; }
        let ancestors = parents(pid);
        let mut top = pid;
        for (i, a) in ancestors.iter().enumerate() {
            let Some(pr) = by_pid.get(a) else { break };
            if is_system(&pr.name) || pr.name.contains(".app/") || is_agent(pr) || is_parcel(&pr.name) { break; }
            if is_shell(&pr.name) {
                let script_shell = ancestors.get(i + 1).and_then(|n| by_pid.get(n)).is_some_and(|n| is_dev_tool(&n.name) && !is_agent(n));
                if !script_shell { break; }
            }
            top = *a;
        }
        if server_pids.contains(&top) { continue; }
        match groups.iter_mut().find(|(t, _)| *t == top) { Some((_, members)) => members.push((pid, kind)), None => groups.push((top, vec![(pid, kind)])) }
    }
    let mut jobs = vec![];
    for (top, members) in groups {
        let Some(&root_proc) = by_pid.get(&top) else { continue };
        let cwd = members.iter().find_map(|(pid, _)| cwds.get(pid)).cloned().filter(|c| c != Path::new("/"));
        let Some((_, project)) = cwd.as_deref().and_then(project_of) else { continue };
        // As the command reads ("pnpm verify"), else what it started: a watcher wins over a check.
        let kind = classify(&root_proc.args, &root_proc.name)
            .or_else(|| members.iter().map(|m| m.1).find(|k| *k == Kind::Watcher))
            .or_else(|| members.first().map(|m| m.1)).unwrap_or(Kind::Check);
        let mut tree = vec![]; let mut stack = vec![(top, 0usize)];
        while let Some((p, depth)) = stack.pop() {
            if let Some(proc_) = by_pid.get(&p) { let mut c = (*proc_).clone(); c.depth = depth; tree.push(c); }
            if let Some(c) = children.get(&p) { let mut c = c.clone(); c.sort_by(|a, b| b.cmp(a)); stack.extend(c.into_iter().map(|k| (k, depth + 1))); }
        }
        jobs.push(Job {
            kind, pid: top, project, uptime: root_proc.uptime,
            command: if root_proc.args.is_empty() { root_proc.name.clone() } else { root_proc.args.clone() },
            rss: tree.iter().map(|p| p.rss).sum(), cpu: tree.iter().map(|p| p.cpu).sum(), procs: tree, ancestors: parents(top),
        });
    }
    // By project, the one started last first within it: rows stay where they are from one look to the next.
    jobs.sort_by(|a, b| a.project.cmp(&b.project).then(a.uptime.cmp(&b.uptime)).then(a.pid.cmp(&b.pid)));
    jobs
}

/// The package a script path lies in ("…/node_modules/@scope/pkg/bin/x.js" → "@scope/pkg").
fn node_package(arg: &str) -> Option<String> {
    let rest = arg.rsplit_once("node_modules/")?.1;
    let mut parts = rest.split('/');
    let first = parts.next().filter(|f| !f.is_empty())?;
    if first.starts_with('@') { return Some(format!("{first}/{}", parts.next()?)); }
    if first == ".bin" { return parts.next().map(|s| s.trim_end_matches(".js").to_string()); }
    Some(first.to_string())
}

/// What a process counts as for "who uses the memory": its app ("Google Chrome"), the package a node script comes
/// from ("chrome-devtools-mcp"), or the program.
fn label_of(p: &Proc) -> String {
    let args = p.args.split_once(PYTHON_APP).map_or(p.args.as_str(), |(_, rest)| rest);
    for s in [p.name.as_str(), args] {
        if let Some((before, _)) = s.split_once(".app/") {
            if let Some(app) = before.rsplit('/').next().filter(|a| !a.is_empty()) { return app.to_string(); }
        }
    }
    let base = Path::new(&p.name).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.name.clone());
    // Only a launcher hides what it runs: the command line is read for node, python… and for nothing else.
    if !is_launcher(&base.to_lowercase()) { return base; }
    if let Some(pkg) = p.args.split_whitespace().find_map(node_package) { return pkg; }
    let w = words(&p.args, &p.name);
    let mut i = 0;
    while i < w.len() && is_launcher(&w[i]) { i += 1; while i < w.len() && w[i].starts_with('-') { i += 1; } }
    w.get(i).or(w.first()).cloned().unwrap_or(base)
}

/// The programs using the most memory (six) and the busiest ones (four more), their processes together.
fn heaviest(procs: &[Proc]) -> Vec<Heavy> {
    let mut groups: HashMap<String, Heavy> = HashMap::new();
    for p in procs {
        if p.rss == 0 && p.cpu <= 0. { continue; }
        let name = label_of(p);
        let g = groups.entry(name.clone()).or_insert_with(|| Heavy { name, ..Default::default() });
        g.rss += p.rss; g.cpu += p.cpu; g.count += 1;
    }
    let mut all: Vec<Heavy> = groups.into_values().collect();
    all.sort_by(|a, b| b.rss.cmp(&a.rss).then(a.name.cmp(&b.name)));
    let mut keep: Vec<Heavy> = all.iter().take(6).cloned().collect();
    let mut hot: Vec<&Heavy> = all.iter().filter(|h| h.cpu >= 5.).collect();
    hot.sort_by(|a, b| b.cpu.partial_cmp(&a.cpu).unwrap_or(std::cmp::Ordering::Equal));
    for h in hot.into_iter().take(4) { if !keep.iter().any(|k| k.name == h.name) { keep.push(h.clone()); } }
    keep.sort_by(|a, b| b.rss.cmp(&a.rss).then(a.name.cmp(&b.name)));
    keep
}

/// A check that ended, as the list of finished ones shows it.
#[derive(Clone, Debug)]
pub struct Finished {
    pub command: String,
    pub project: Option<String>,
    /// How long it ran.
    pub secs: u64,
    /// Its exit status, when a Parcel terminal's shell reported it. Seen only in the process table (an agent's
    /// command): the table keeps no status, so None.
    pub code: Option<i32>,
    pub ended: Instant,
}

/// How long ended checks are listed.
const KEEP: Duration = Duration::from_secs(10 * 60);

/// What is known about checks coming and going: the scan sees them run and vanish; a Parcel terminal's shell says
/// when a check it started begins and ends (with the exit status).
#[derive(Default)]
struct Tracker {
    /// Checks the last scan saw: pid → (command, project, uptime then).
    running: HashMap<u32, (String, Option<String>, u64)>,
    /// Checks a terminal's shell started: terminal → (when, command, folder).
    started: HashMap<String, (Instant, String, PathBuf)>,
    finished: VecDeque<Finished>,
}

impl Tracker {
    fn push(&mut self, f: Finished) {
        self.finished.retain(|x| x.ended.elapsed() < KEEP);
        self.finished.push_back(f);
        while self.finished.len() > 30 { self.finished.pop_front(); }
    }
    /// The checks running now: any seen before and gone has ended.
    fn seen(&mut self, checks: &[&Job]) {
        let alive: HashSet<u32> = checks.iter().map(|j| j.pid).collect();
        let gone: Vec<u32> = self.running.keys().filter(|p| !alive.contains(*p)).copied().collect();
        for pid in gone {
            if let Some((command, project, secs)) = self.running.remove(&pid) { self.push(Finished { command, project, secs, code: None, ended: Instant::now() }); }
        }
        for j in checks { self.running.insert(j.pid, (j.command.clone(), Some(j.project.clone()), j.uptime)); }
    }
}

static TRACKER: Mutex<Option<Tracker>> = Mutex::new(None);

fn tracker() -> std::sync::MutexGuard<'static, Option<Tracker>> { TRACKER.lock().unwrap_or_else(|e| e.into_inner()) }

fn track(jobs: &[Job]) {
    let checks: Vec<&Job> = jobs.iter().filter(|j| j.kind == Kind::Check).collect();
    tracker().get_or_insert_with(Tracker::default).seen(&checks);
}

/// A terminal's shell began `command` in `cwd` (hook event `shell_start`). Only checks are kept.
pub fn command_started(terminal: &str, command: &str, cwd: &Path) {
    if classify_line(command) != Some(Kind::Check) { return; }
    let mut g = tracker();
    let t = g.get_or_insert_with(Tracker::default);
    t.started.retain(|_, (at, _, _)| at.elapsed() < Duration::from_secs(24 * 3600));
    t.started.insert(terminal.to_string(), (Instant::now(), command.trim().to_string(), cwd.to_path_buf()));
}

/// The command that terminal started ended with `code` (hook event `shell_end`). Nothing if it wasn't a check.
pub fn command_finished(terminal: &str, code: i32) {
    let taken = tracker().as_mut().and_then(|t| t.started.remove(terminal));
    let Some((at, command, cwd)) = taken else { return };
    let project = project_of(&cwd).map(|(_, name)| name);
    tracker().get_or_insert_with(Tracker::default).push(Finished { command, project, secs: at.elapsed().as_secs(), code: Some(code), ended: Instant::now() });
}

/// The checks that ended in the last ten minutes, the latest first.
pub fn recent() -> Vec<Finished> {
    let all: Vec<Finished> = tracker().as_ref().map(|t| t.finished.iter().filter(|f| f.ended.elapsed() < KEEP).cloned().collect()).unwrap_or_default();
    merge_finished(all)
}

/// A check the process table showed and the same one a terminal's shell reported are one: the shell's has the status.
fn merge_finished(mut all: Vec<Finished>) -> Vec<Finished> {
    let same = |a: &str, b: &str| {
        let norm = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let (a, b) = (norm(a), norm(b));
        a.contains(&b) || b.contains(&a)
    };
    let reported: Vec<Finished> = all.iter().filter(|f| f.code.is_some()).cloned().collect();
    all.retain(|f| f.code.is_some() || !reported.iter().any(|r| same(&r.command, &f.command) && r.ended.max(f.ended).duration_since(r.ended.min(f.ended)) < Duration::from_secs(20)));
    all.sort_by(|a, b| b.ended.cmp(&a.ended));
    all.truncate(8);
    all
}

/// (port, pid, executable path) for every listening TCP socket, and the process table.
fn scan_unix() -> (Vec<(u16, u32, String)>, Vec<Proc>) {
    let mut listeners = vec![];
    let mut pid = 0u32;
    for line in run("lsof", &["-nP", "-iTCP", "-sTCP:LISTEN", "-Fpn"]).lines() {
        if let Some(p) = line.strip_prefix('p') { pid = p.parse().unwrap_or(0); }
        else if let Some(addr) = line.strip_prefix('n') {
            if let Some(port) = addr.rsplit(':').next().and_then(|p| p.parse::<u16>().ok()) { if !listeners.iter().any(|(po, pi, _)| *po == port && *pi == pid) { listeners.push((port, pid, String::new())); } }
        }
    }
    let mut procs = vec![];
    for line in run("ps", &["-A", "-o", "pid=,ppid=,rss=,%cpu=,etime=,comm="]).lines() {
        let mut it = line.split_whitespace();
        let (Some(pid), Some(ppid), Some(rss), Some(cpu), Some(et)) = (it.next(), it.next(), it.next(), it.next(), it.next()) else { continue };
        let name = program(it.collect::<Vec<_>>().join(" "));
        procs.push(Proc { pid: pid.parse().unwrap_or(0), ppid: ppid.parse().unwrap_or(0), rss: rss.parse::<u64>().unwrap_or(0) * 1024, cpu: cpu.replace(',', ".").parse().unwrap_or(0.), uptime: parse_etime(et), name, ..Default::default() });
    }
    // Command lines, shown in the process tree ("pnpm dev" rather than "node").
    let mut args: HashMap<u32, String> = HashMap::new();
    for line in run("ps", &["-A", "-o", "pid=,args="]).lines() {
        let line = line.trim_start();
        if let Some((pid, rest)) = line.split_once(char::is_whitespace) { if let Ok(pid) = pid.parse() { args.insert(pid, rest.trim().to_string()); } }
    }
    for p in &mut procs { if let Some(a) = args.remove(&p.pid) { p.args = a; } }
    for l in &mut listeners { if let Some(p) = procs.iter().find(|p| p.pid == l.1) { l.2 = p.name.clone(); } }
    (listeners, procs)
}

fn scan_windows() -> (Vec<(u16, u32, String)>, Vec<Proc>) {
    let mut listeners = vec![];
    for line in run("netstat", &["-ano", "-p", "TCP"]).lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 5 && cols[3] == "LISTENING" {
            if let (Some(port), Ok(pid)) = (cols[1].rsplit(':').next().and_then(|p| p.parse::<u16>().ok()), cols[4].parse::<u32>()) { listeners.push((port, pid, String::new())); }
        }
    }
    let mut procs = vec![];
    for line in run("tasklist", &["/FO", "CSV", "/NH"]).lines() {
        let cols: Vec<String> = line.split("\",\"").map(|c| c.trim_matches('"').to_string()).collect();
        if cols.len() < 5 { continue; }
        let rss = cols[4].chars().filter(|c| c.is_ascii_digit()).collect::<String>().parse::<u64>().unwrap_or(0) * 1024;
        procs.push(Proc { pid: cols[1].parse().unwrap_or(0), rss, args: cols[0].clone(), name: cols[0].clone(), ..Default::default() });
    }
    for l in &mut listeners { if let Some(p) = procs.iter().find(|p| p.pid == l.1) { l.2 = p.name.clone(); } }
    (listeners, procs)
}

fn cwds(pids: &[u32]) -> HashMap<u32, PathBuf> {
    let mut out = HashMap::new();
    if pids.is_empty() || cfg!(windows) { return out; }
    if cfg!(target_os = "linux") {
        for p in pids { if let Ok(c) = std::fs::read_link(format!("/proc/{p}/cwd")) { out.insert(*p, c); } }
        return out;
    }
    let list = pids.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    let mut pid = 0;
    for line in run("lsof", &["-a", "-d", "cwd", "-Fpn", "-p", &list]).lines() {
        if let Some(p) = line.strip_prefix('p') { pid = p.parse().unwrap_or(0); } else if let Some(n) = line.strip_prefix('n') { out.insert(pid, PathBuf::from(n)); }
    }
    out
}

/// (total, available) bytes of RAM.
fn memory() -> (u64, u64) {
    if cfg!(target_os = "macos") {
        let total: u64 = run("sysctl", &["-n", "hw.memsize"]).trim().parse().unwrap_or(0);
        let vm = run("vm_stat", &[]);
        let page: u64 = vm.lines().next().and_then(|l| l.split("page size of ").nth(1)).and_then(|r| r.split_whitespace().next()).and_then(|n| n.parse().ok()).unwrap_or(16384);
        let pages = |key: &str| vm.lines().find(|l| l.starts_with(key)).and_then(|l| l.rsplit(':').next()).map(|n| n.trim().trim_end_matches('.').parse::<u64>().unwrap_or(0)).unwrap_or(0);
        let free = (pages("Pages free") + pages("Pages inactive") + pages("Pages speculative") + pages("Pages purgeable")) * page;
        (total, free.min(total))
    } else if cfg!(target_os = "linux") {
        let info = std::fs::read_to_string("/proc/meminfo").unwrap_or_default();
        let kb = |key: &str| info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)).and_then(|n| n.parse::<u64>().ok()).unwrap_or(0) * 1024;
        (kb("MemTotal:"), kb("MemAvailable:"))
    } else { (0, 0) }
}

/// Stops a server: SIGTERM (its children follow), or taskkill on Windows.
/// Stops a server and what it started (npm, vite, artisan serve run the listener in a child): the children
/// and the process get TERM, and whatever is still alive after two seconds gets KILL. Runs in the
/// background; returns at once.
pub fn stop(pid: u32) {
    if pid <= 1 { return; }
    std::thread::spawn(move || {
        if cfg!(windows) { let _ = Command::new("taskkill").args(["/PID", &pid.to_string(), "/T", "/F"]).status(); return; }
        // Children first (deepest last is fine: TERM reaches them all), then the process itself.
        fn tree(pid: u32, out: &mut Vec<u32>) {
            let Ok(o) = Command::new("pgrep").args(["-P", &pid.to_string()]).output() else { return };
            for c in String::from_utf8_lossy(&o.stdout).lines().filter_map(|l| l.trim().parse::<u32>().ok()) { out.push(c); tree(c, out); }
        }
        let mut all = vec![pid];
        tree(pid, &mut all);
        let signal = |sig: &str, pids: &[u32]| { let _ = Command::new("kill").arg(sig).args(pids.iter().map(|p| p.to_string())).stderr(std::process::Stdio::null()).status(); };
        signal("-TERM", &all);
        std::thread::sleep(std::time::Duration::from_secs(2));
        let alive: Vec<u32> = all.into_iter().filter(|p| Command::new("kill").args(["-0", &p.to_string()]).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success())).collect();
        if !alive.is_empty() { signal("-KILL", &alive); }
    });
}

pub fn human_uptime(secs: u64) -> String {
    match secs { 0..=59 => "<1m".into(), 60..=3599 => format!("{}m", secs / 60), 3600..=86399 => format!("{}h {}m", secs / 3600, secs % 3600 / 60), _ => format!("{}d {}h", secs / 86400, secs % 86400 / 3600) }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_ps_elapsed_times() {
        assert_eq!(parse_etime("00:05"), 5);
        assert_eq!(parse_etime("01:02:03"), 3723);
        assert_eq!(parse_etime("2-00:00:10"), 172810);
    }
    /// Python run from Xcode or Homebrew sits in a "Python.app"; its servers are the user's, not an app's.
    #[test]
    fn a_python_server_on_macos_is_found() {
        let dir = std::env::temp_dir().join(format!("parcel-servers-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("pyproject.toml"), "").unwrap();
        let cwds: HashMap<u32, PathBuf> = [(20, dir.clone())].into();
        for path in ["/Applications/Xcode.app/Contents/Developer/Library/Frameworks/Python3.framework/Versions/3.9/Resources/Python.app/Contents/MacOS/Python",
            "/opt/homebrew/Cellar/python@3.15/3.15.3/Frameworks/Python.framework/Versions/3.15/Resources/Python.app/Contents/MacOS/Python"] {
            let name = program(path.to_string());
            let procs = vec![proc(10, 1, "-zsh", "-zsh"), proc(20, 10, &name, &format!("{path} manage.py runserver"))];
            let found = find_servers(vec![(8000, 20, name.clone())], &procs, &cwds);
            assert_eq!(found.iter().map(|s| (s.port, s.name.as_str())).collect::<Vec<_>>(), [(8000, "python3")]);
            assert_eq!(label_of(&procs[1]), "manage.py");
        }
        let _ = std::fs::remove_dir_all(dir);
    }
    fn proc(pid: u32, ppid: u32, name: &str, args: &str) -> Proc { Proc { pid, ppid, name: name.into(), args: args.into(), rss: 1 << 20, uptime: 60, ..Default::default() } }

    /// The process table of a dev server an agent started inside a Parcel terminal, as it looked on a real
    /// machine: Parcel (which listens on a port of its own) → the agent wrapper → Claude Code (listening too) → the
    /// shell it runs commands in → `pnpm dev` → the `sh -c` pnpm runs scripts through → vite.
    #[test]
    fn a_server_started_under_parcel_and_an_agent_is_found() {
        let dir = std::env::temp_dir().join(format!("parcel-servers-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"shop-site"}"#).unwrap();
        let procs = vec![
            proc(874, 1, "/Applications/Parcel.app/Contents/MacOS/Parcel", "/Applications/Parcel.app/Contents/MacOS/Parcel"),
            proc(1976, 874, "/bin/bash", "/bin/bash /Users/me/.parcel/bin/claude --dangerously-skip-permissions"),
            proc(2069, 1976, "/Users/me/.local/bin/claude", "/Users/me/.local/bin/claude --settings /Users/me/.parcel/hooks/claude-settings.json"),
            proc(5096, 2069, "/bin/zsh", "/bin/zsh -c -l source ~/.zshrc && pnpm dev"),
            proc(5115, 5096, "pnpm", "pnpm dev"),
            proc(5139, 5115, "sh", "sh -c node scripts/check-node.mjs && vite --host 127.0.0.1 --port 5181"),
            proc(5141, 5139, "node", "node /site/node_modules/vite/bin/vite.js --host 127.0.0.1 --port 5181"),
            proc(5147, 5141, "esbuild", "esbuild --service"),
        ];
        let cwds: HashMap<u32, PathBuf> = [(874, dir.clone()), (2069, dir.clone()), (5141, dir.clone())].into();
        // Parcel (hook server) and Claude Code (IDE bridge) listen too; neither is a server of the user's.
        let listeners = vec![(49153, 874, procs[0].name.clone()), (49200, 2069, procs[2].name.clone()), (5181, 5141, "node".to_string())];
        let found = find_servers(listeners, &procs, &cwds);
        assert_eq!(found.iter().map(|s| s.port).collect::<Vec<_>>(), [5181]);
        let s = &found[0];
        // The command is what the user ran ("pnpm dev"), not the script shell's or vite's own line.
        assert_eq!(s.command, "pnpm dev");
        assert_eq!(s.project.as_deref(), Some("shop-site"));
        assert_eq!(s.procs.iter().map(|p| p.pid).collect::<Vec<_>>(), [5115, 5139, 5141, 5147]);
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Codex starts commands without a shell: Parcel → its wrapper → Codex (listening itself) → `pnpm dev` → … →
    /// vite and an API, as on a real machine. Both servers are found, under the command Codex ran.
    #[test]
    fn a_server_an_agent_started_without_a_shell_is_found() {
        let dir = std::env::temp_dir().join(format!("parcel-servers-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("apps/app")).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"insya-fatura"}"#).unwrap();
        let procs = vec![
            proc(54074, 1, "/Applications/Parcel.app/Contents/MacOS/Parcel", "/Applications/Parcel.app/Contents/MacOS/Parcel"),
            proc(89480, 54074, "/bin/bash", "/bin/bash /Users/me/.parcel/bin/codex --dangerously-bypass-approvals-and-sandbox"),
            proc(89528, 89480, "/opt/homebrew/lib/node_modules/@openai/codex/vendor/aarch64-apple-darwin/bin/codex", "codex resume abc"),
            proc(14284, 89528, "pnpm", "pnpm dev"),
            proc(14288, 14284, "/Users/me/Library/pnpm/.tools/pnpm/bin/pnpm", "pnpm -r --parallel dev"),
            proc(14367, 14288, "node", "node /fatura/node_modules/.bin/turbo dev"),
            proc(14448, 14367, "pnpm", "pnpm dev"),
            proc(14579, 14448, "node", "node /fatura/apps/app/node_modules/vite/bin/vite.js"),
            proc(14517, 14448, "node", "node /fatura/apps/api/node_modules/.bin/tsx watch"),
            proc(31641, 14517, "node", "node /fatura/apps/api/dist/dev/server.mjs"),
        ];
        let cwds: HashMap<u32, PathBuf> = [(89528, dir.clone()), (14579, dir.join("apps/app")), (31641, dir.clone())].into();
        let listeners = vec![(54599, 89528, procs[2].name.clone()), (3000, 14579, "node".to_string()), (3002, 31641, "node".to_string())];
        let found = find_servers(listeners, &procs, &cwds);
        assert_eq!(found.iter().map(|s| s.port).collect::<Vec<_>>(), [3000, 3002]);
        assert!(found.iter().all(|s| s.command == "pnpm dev" && s.procs.first().map(|p| p.pid) == Some(14284)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_frameworks_inner_ports_and_an_agents_own_listener_stay_out() {
        let dir = std::env::temp_dir().join(format!("parcel-servers-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"web"}"#).unwrap();
        let procs = vec![
            proc(10, 1, "/Applications/Parcel.app/Contents/MacOS/Parcel", "Parcel"),
            proc(11, 10, "/bin/zsh", "-zsh"),
            proc(12, 11, "node", "node /web/node_modules/.bin/next dev"),
            proc(13, 12, "node", "node /web/node_modules/next/dist/server/lib/start-server.js"),
            // An agent started from the same shell, with a bridge port of its own.
            proc(20, 11, "agy", "agy --conversation abc"),
            // A compiled program started from a shell: it counts whatever it is written in.
            proc(30, 11, "/web/target/debug/api", "/web/target/debug/api --port 8080"),
        ];
        let cwds: HashMap<u32, PathBuf> = [(12, dir.clone()), (13, dir.clone()), (20, dir.clone()), (30, dir.clone())].into();
        let listeners = vec![(3000, 12, "node".to_string()), (51000, 13, "node".to_string()), (49172, 20, "agy".to_string()), (8080, 30, "/web/target/debug/api".to_string())];
        let found = find_servers(listeners, &procs, &cwds);
        assert_eq!(found.iter().map(|s| s.port).collect::<Vec<_>>(), [3000, 8080]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_server_whose_parent_is_gone_still_counts_when_it_is_a_dev_tool() {
        let dir = std::env::temp_dir().join(format!("parcel-servers-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        // Orphaned (its terminal closed): reparented to launchd, so no shell above it.
        let procs = vec![proc(40, 1, "/opt/homebrew/bin/node", "node server.js")];
        let found = find_servers(vec![(4000, 40, procs[0].name.clone())], &procs, &[(40, dir.clone())].into());
        assert_eq!(found.len(), 1);
        // An app that is not a dev tool, with no shell above it, is left out.
        let procs = vec![proc(41, 1, "/usr/local/bin/syncthing", "syncthing")];
        assert!(find_servers(vec![(8384, 41, procs[0].name.clone())], &procs, &[(41, dir.clone())].into()).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    fn kind(line: &str) -> Option<Kind> { classify(line, "") }

    #[test]
    fn tells_watchers_from_checks() {
        assert_eq!(kind("node scripts/build-worker.mjs --dev --watch"), Some(Kind::Watcher));
        assert_eq!(kind("pnpm dev"), Some(Kind::Watcher));
        assert_eq!(kind("cargo watch -x check"), Some(Kind::Watcher));
        assert_eq!(kind("tsc --watch --noEmit"), Some(Kind::Watcher));
        assert_eq!(kind("vitest --watch"), Some(Kind::Watcher));
        assert_eq!(kind("node /x/node_modules/typescript/bin/tsc --noEmit -p tsconfig.json"), Some(Kind::Check));
        assert_eq!(kind("node --max-old-space-size=8192 /x/node_modules/typescript/lib/tsc.js --noEmit"), Some(Kind::Check));
        assert_eq!(kind("pnpm verify"), Some(Kind::Check));
        assert_eq!(kind("pnpm run lint:fix"), Some(Kind::Check));
        assert_eq!(kind("pnpm --filter web test"), Some(Kind::Check));
        assert_eq!(kind("pnpm exec vitest run"), Some(Kind::Check));
        assert_eq!(kind("vitest run --watch=false"), Some(Kind::Check));
        assert_eq!(kind("npx eslint ."), Some(Kind::Check));
        assert_eq!(kind("cargo test --release"), Some(Kind::Check));
        assert_eq!(kind("xcodebuild -scheme App build"), Some(Kind::Check));
    }

    #[test]
    fn leaves_other_commands_alone() {
        for line in ["git status", "zsh -l", "esbuild --service=0.19.12 --ping", "pnpm install", "cargo run", "node server.js", "vite", "tail -f /var/log/x", "watch ls",
            "/Applications/Visual Studio Code.app/Contents/MacOS/Electron --type=renderer"] {
            assert_eq!(kind(line), None, "{line}");
        }
    }

    #[test]
    fn a_typed_line_counts_when_any_command_of_it_is_a_check() {
        assert_eq!(classify_line("cd web && CI=1 pnpm test"), Some(Kind::Check));
        assert_eq!(classify_line("time cargo build --release"), Some(Kind::Check));
        assert_eq!(classify_line("git push && ls"), None);
        assert_eq!(classify_line("claude --resume"), None);
    }

    /// A check is one row, as the process the shell started, with what it started under it; a watcher next to it is
    /// its own; whatever belongs to a server is not a job.
    #[test]
    fn a_check_is_one_row_started_by_the_shell_and_a_servers_tree_is_not_a_job() {
        let dir = std::env::temp_dir().join(format!("parcel-jobs-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("package.json"), r#"{"name":"shop-site"}"#).unwrap();
        let procs = vec![
            proc(874, 1, "/Applications/Parcel.app/Contents/MacOS/Parcel", "Parcel"),
            proc(100, 874, "/bin/zsh", "-zsh"),
            proc(200, 100, "pnpm", "pnpm verify"),
            proc(201, 200, "sh", "sh -c tsc --noEmit && eslint ."),
            proc(202, 201, "node", "node /x/node_modules/typescript/bin/tsc --noEmit"),
            proc(300, 100, "node", "node scripts/build-worker.mjs --dev --watch"),
        ];
        let cwds: HashMap<u32, PathBuf> = [(202, dir.clone()), (300, dir.clone())].into();
        let candidates = vec![(200, Kind::Check), (202, Kind::Check), (300, Kind::Watcher)];
        let jobs = find_jobs(&candidates, &procs, &cwds, &HashSet::new());
        assert_eq!(jobs.iter().map(|j| (j.pid, j.kind)).collect::<Vec<_>>(), [(200, Kind::Check), (300, Kind::Watcher)]);
        assert_eq!(jobs[0].command, "pnpm verify");
        assert_eq!(jobs[0].project, "shop-site");
        assert_eq!(jobs[0].procs.iter().map(|p| p.pid).collect::<Vec<_>>(), [200, 201, 202]);
        let servers: HashSet<u32> = [300].into();
        assert_eq!(find_jobs(&candidates, &procs, &cwds, &servers).len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn programs_are_counted_together() {
        let chrome = "/Applications/Google Chrome.app/Contents/Frameworks/Google Chrome Framework.framework/Helpers/Google Chrome Helper (Renderer).app/Contents/MacOS/Google Chrome Helper (Renderer)";
        let mut a = proc(1, 0, chrome, chrome); a.rss = 300 << 20; a.cpu = 20.;
        let mut b = proc(2, 0, chrome, chrome); b.rss = 200 << 20; b.cpu = 10.;
        let mut c = proc(3, 0, "node", "node /Users/me/.npm/_npx/9a/node_modules/chrome-devtools-mcp/build/src/index.js"); c.rss = 100 << 20;
        let mut d = proc(4, 0, "zsh", "-zsh"); d.rss = 0; d.cpu = 0.;
        let heavy = heaviest(&[a, b, c, d]);
        assert_eq!(heavy.iter().map(|h| (h.name.as_str(), h.count)).collect::<Vec<_>>(), [("Google Chrome", 2), ("chrome-devtools-mcp", 1)]);
        assert_eq!(heavy[0].rss, 500 << 20);
    }

    #[test]
    fn a_check_that_vanished_is_remembered_and_the_shells_report_wins() {
        let job = |pid: u32, command: &str| Job { kind: Kind::Check, pid, command: command.into(), project: "web".into(), uptime: 12, ..Default::default() };
        let mut t = Tracker::default();
        let a = job(5, "pnpm lint");
        t.seen(&[&a]);
        assert!(t.finished.is_empty());
        t.seen(&[]);
        assert_eq!(t.finished.len(), 1);
        assert_eq!((t.finished[0].command.as_str(), t.finished[0].secs, t.finished[0].code), ("pnpm lint", 12, None));
        // The shell reported the same command with its status: one row, the shell's.
        t.push(Finished { command: "cd web && pnpm lint".into(), project: Some("web".into()), secs: 13, code: Some(1), ended: Instant::now() });
        let merged = merge_finished(t.finished.iter().cloned().collect());
        assert_eq!(merged.len(), 1);
        assert_eq!(merged[0].code, Some(1));
    }

    #[test]
    fn idle_means_half_a_day_up_and_no_cpu() {
        assert!(forgotten(13 * 3600, 0.2));
        assert!(!forgotten(13 * 3600, 3.));
        assert!(!forgotten(3600, 0.));
    }

    #[test]
    fn finds_a_listening_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (l, _) = if cfg!(windows) { scan_windows() } else { scan_unix() };
        assert!(l.iter().any(|(p, pid, _)| *p == port && *pid == std::process::id()));
    }
}
