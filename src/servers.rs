//! Local dev servers: processes listening on TCP ports, with their project, memory, CPU and uptime.
//! Uses `lsof` and `ps` on macOS and Linux, `netstat` and `tasklist` on Windows.
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, Default)]
pub struct Proc { pub pid: u32, pub ppid: u32, pub rss: u64, pub cpu: f32, pub uptime: u64, pub name: String, /// Full command line ("pnpm dev", "node scripts/build.js").
    pub args: String, /// Depth in the server's process tree (0 = the command that started it).
    pub depth: usize }

#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // read by the memory view, which is not wired up yet
pub struct AppMem { pub name: String, pub rss: u64 }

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

#[derive(Clone, Debug, Default)]
#[allow(dead_code)] // apps and the totals are measured for the memory view, which is not wired up yet
pub struct Snapshot {
    pub servers: Vec<Server>,
    pub apps: Vec<AppMem>,
    pub total_mem: u64,
    pub free_mem: u64,
    pub used_mem: u64,
    pub total_cpu: f32,
}

impl Snapshot {
    /// Two ports of one command share a process tree: each process is counted once.
    pub fn servers_mem(&self) -> u64 { self.unique_procs().map(|p| p.rss).sum() }
    pub fn servers_cpu(&self) -> f32 { self.unique_procs().map(|p| p.cpu).sum() }
    fn unique_procs(&self) -> impl Iterator<Item = &Proc> {
        let mut seen = std::collections::HashSet::new();
        self.servers.iter().flat_map(|s| s.procs.iter()).filter(move |p| seen.insert(p.pid))
    }
}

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
    let agents: Vec<String> = crate::agents::cli_tools().into_iter().map(|t| t.command).collect();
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
            if is_system(&pr.name) || pr.name.contains(".app/") { break; }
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
        let from_terminal = ancestors.get(own).and_then(|a| by_pid.get(a)).is_some_and(|p| is_shell(&p.name) || is_parcel(&p.name));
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
    let cwds = cwds(&listeners.iter().map(|(_, pid, _)| *pid).collect::<Vec<_>>());
    let servers = find_servers(listeners, &procs, &cwds);
    let (total_mem, free_mem) = memory();
    let used_mem = total_mem.saturating_sub(free_mem);
    let servers_mem: u64 = servers.iter().map(|s| s.rss).sum();
    let other_mem = used_mem.saturating_sub(servers_mem);

    let mut server_pids = std::collections::HashSet::new();
    for s in &servers { for p in &s.procs { server_pids.insert(p.pid); } }
    let mut app_map: HashMap<String, u64> = HashMap::new();
    for p in &procs {
        if server_pids.contains(&p.pid) || p.rss == 0 { continue; }
        let src = if p.name.contains(".app/") { &p.name } else if p.args.contains(".app/") { &p.args } else { continue };
        if let Some((before, _)) = src.split_once(".app/") {
            if let Some(app_name) = before.rsplit('/').next().filter(|s| !s.is_empty()) {
                *app_map.entry(app_name.to_string()).or_default() += p.rss;
            }
        }
    }
    let mut apps: Vec<AppMem> = app_map.into_iter().filter(|(_, rss)| *rss >= 30 * 1_048_576).map(|(name, rss)| AppMem { name, rss }).collect();
    apps.sort_by(|a, b| b.rss.cmp(&a.rss));
    apps.truncate(5);
    let top_sum: u64 = apps.iter().map(|a| a.rss).sum();
    if top_sum > other_mem && top_sum > 0 {
        for a in &mut apps { a.rss = (a.rss as u128 * other_mem as u128 / top_sum as u128) as u64; }
    } else if other_mem > top_sum {
        apps.push(AppMem { name: "Everything else".into(), rss: other_mem - top_sum });
    }
    let cores = std::thread::available_parallelism().map(|n| n.get() as f32).unwrap_or(8.).max(1.);
    let total_cpu = (procs.iter().map(|p| p.cpu).sum::<f32>() / cores).clamp(0., 100.);
    Snapshot { servers, apps, total_mem, free_mem, used_mem, total_cpu }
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
        let name = it.collect::<Vec<_>>().join(" ");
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

    #[test]
    fn finds_a_listening_server() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let (l, _) = if cfg!(windows) { scan_windows() } else { scan_unix() };
        assert!(l.iter().any(|(p, pid, _)| *p == port && *pid == std::process::id()));
    }
}
