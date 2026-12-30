//! Projects and workspaces other apps on this machine know about, for bringing them into Parcel: the lists
//! editors keep of what was opened (VS Code and its kin, Sublime Text), the folders coding agents worked in
//! (Claude Code, Codex), Orca's repositories and project groups, local site managers (Local, Laravel Herd /
//! Valet, DDEV), super.engineering's workspaces, and any folder scanned for git repositories. Everything is read only; the user picks what to
//! take. A source that keeps a workspace list of its own can be followed ("Keep in sync").
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedProject { pub name: String, pub path: PathBuf }

#[derive(Clone, Debug, PartialEq)]
pub struct ImportedWorkspace { pub id: String, pub title: String, pub icon: Option<String>, pub projects: Vec<ImportedProject> }

/// One app's offer: its workspaces (one, named after the app, for apps that only keep a list of folders).
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub key: String,
    pub name: String,
    /// Its list changes as the app is used, and following it makes sense.
    pub syncable: bool,
    pub workspaces: Vec<ImportedWorkspace>,
}

impl Source {
    pub fn folders(&self) -> usize { self.workspaces.iter().map(|w| w.projects.len()).sum() }
    /// The key an imported workspace is remembered under: the app's own id for super.engineering (as it was
    /// before other sources existed), else the source and the workspace.
    pub fn workspace_key(&self, ws: &ImportedWorkspace) -> String { if self.key == "se" { ws.id.clone() } else { format!("{}:{}", self.key, ws.id) } }
}

fn home() -> PathBuf { dirs::home_dir().unwrap_or_default() }

/// Where apps keep their data on this platform.
fn app_support() -> PathBuf {
    if cfg!(target_os = "macos") { home().join("Library/Application Support") }
    else if cfg!(windows) { std::env::var_os("APPDATA").map(PathBuf::from).unwrap_or_else(|| home().join("AppData/Roaming")) }
    else { std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".config")) }
}

fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") { Some(rest) => home().join(rest), None => PathBuf::from(p.replace("$USER_HOME$", &home().to_string_lossy())) }
}

fn name_of(path: &Path) -> String { path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string()) }

/// Folders that exist, each once, as projects.
fn projects(paths: impl IntoIterator<Item = PathBuf>) -> Vec<ImportedProject> {
    let mut out: Vec<ImportedProject> = vec![];
    for p in paths {
        if !p.is_dir() || p.parent().is_none() || out.iter().any(|o| o.path == p) { continue; }
        out.push(ImportedProject { name: name_of(&p), path: p });
    }
    out
}

fn one(key: &str, name: &str, syncable: bool, paths: Vec<PathBuf>) -> Option<Source> {
    let projects = projects(paths);
    if projects.is_empty() { return None; }
    Some(Source { key: key.into(), name: name.into(), syncable, workspaces: vec![ImportedWorkspace { id: key.into(), title: name.into(), icon: None, projects }] })
}

/// Every source found on this machine with something in it. Blocking (reads files, runs a CLI): call it off
/// the main thread.
pub fn sources() -> Vec<Source> {
    let mut out = vec![];
    if let Some(s) = super_engineering() { out.push(s); }
    for (dir, key, name) in [("Code", "vscode", "VS Code"), ("Code - Insiders", "vscode-insiders", "VS Code Insiders"), ("Cursor", "cursor", "Cursor"), ("Windsurf", "windsurf", "Windsurf"),
        ("Antigravity IDE", "antigravity", "Antigravity"), ("Antigravity", "antigravity", "Antigravity"), ("VSCodium", "vscodium", "VSCodium")] {
        if out.iter().any(|s| s.key == key) { continue; }
        if let Some(s) = vscode_like(dir, key, name) { out.push(s); }
    }
    if let Some(s) = jetbrains() { out.push(s); }
    if let Some(s) = zed() { out.push(s); }
    if let Some(s) = sublime() { out.push(s); }
    if let Some(s) = sourcetree() { out.push(s); }
    if let Some(s) = claude_code() { out.push(s); }
    if let Some(s) = codex() { out.push(s); }
    if let Some(s) = orca() { out.push(s); }
    if let Some(s) = local_by_flywheel() { out.push(s); }
    if let Some(s) = valet("Laravel Herd", "herd", &app_support().join("Herd/config/valet/config.json")) { out.push(s); }
    if let Some(s) = valet("Laravel Valet", "valet", &home().join(".config/valet/config.json")) { out.push(s); }
    if let Some(s) = ddev() { out.push(s); }
    out
}

/// One source read again, for a sync.
pub fn source(key: &str) -> Option<Source> { sources().into_iter().find(|s| s.key == key) }

// ───────────────────────────── super.engineering ─────────────────────────────

fn sc_cli() -> Option<PathBuf> {
    [home().join(".super.engineering/bin/sc"), PathBuf::from("/Applications/super.engineering.app/Contents/MacOS/sc"), home().join("Applications/super.engineering.app/Contents/MacOS/sc")]
        .into_iter().find(|p| p.exists())
}

fn se_cache() -> PathBuf { crate::store::dir().join("se-workspaces.json") }

/// Whether anything can be imported from super.engineering (its CLI, or a list read before).
pub fn super_engineering_available() -> bool { sc_cli().is_some() || se_cache().is_file() }

fn super_engineering() -> Option<Source> {
    let live = sc_cli().and_then(|sc| Command::new(sc).args(["workspace", "list", "--json"]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok())
        .and_then(|out| serde_json::from_slice::<Value>(&out.stdout).ok())
        .filter(|v| v["response"]["workspaces"].is_array());
    if let Some(v) = &live {
        let _ = std::fs::create_dir_all(crate::store::dir());
        if let Ok(json) = serde_json::to_vec(&v["response"]) { let _ = crate::local::write_atomic(&se_cache(), &json); }
    }
    let v = match live { Some(v) => v["response"].clone(), None => serde_json::from_slice(&std::fs::read(se_cache()).ok()?).ok()? };
    let workspaces = parse_se(&v);
    (!workspaces.is_empty()).then(|| Source { key: "se".into(), name: "super.engineering".into(), syncable: true, workspaces })
}

fn parse_se(v: &Value) -> Vec<ImportedWorkspace> {
    v["workspaces"].as_array().into_iter().flatten().map(|w| {
        let projects = w["sections"].as_array().into_iter().flatten()
            .flat_map(|s| s["projects"].as_array().into_iter().flatten())
            .filter_map(|p| {
                let items: Vec<&Value> = p["items"].as_array().into_iter().flatten().filter(|i| i["visible"].as_bool() != Some(false)).collect();
                let main = items.iter().find(|i| i["is_primary"].as_bool() == Some(true)).or(items.first())?;
                Some(ImportedProject { name: p["name"].as_str().unwrap_or_default().to_string(), path: PathBuf::from(main["path"].as_str()?) })
            }).collect();
        let icon = (w["icon"]["kind"].as_str() == Some("emoji")).then(|| w["icon"]["text"].as_str().map(String::from)).flatten();
        ImportedWorkspace { id: w["id"].as_str().unwrap_or_default().to_string(), title: w["title"].as_str().unwrap_or_default().to_string(), icon, projects }
    }).filter(|w| !w.id.is_empty()).collect()
}

// ───────────────────────────── editors ─────────────────────────────

/// A SQLite table's one value, read from a copy of the database (the app may hold it open or locked).
fn sqlite_value(db: &Path, sql: &str) -> Option<String> {
    let tmp = std::env::temp_dir().join(format!("parcel-import-{}", uuid::Uuid::new_v4().simple()));
    std::fs::create_dir_all(&tmp).ok()?;
    let copy = tmp.join("db.sqlite");
    std::fs::copy(db, &copy).ok()?;
    for suffix in ["-wal", "-shm"] {
        let side = PathBuf::from(format!("{}{suffix}", db.display()));
        if side.is_file() { let _ = std::fs::copy(&side, tmp.join(format!("db.sqlite{suffix}"))); }
    }
    // Not `-readonly`: a database in WAL mode whose app is closed (Cursor, VS Code) has no `-shm` file, and can only be
    // opened by making one. This is our own copy, so writing beside it is fine.
    let out = Command::new("sqlite3").args([&*copy.to_string_lossy(), sql]).stdin(Stdio::null()).stderr(Stdio::null()).output().ok();
    let _ = std::fs::remove_dir_all(&tmp);
    let out = out?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).trim_end().to_string()).filter(|s| !s.is_empty())
}

fn file_uri_path(uri: &str) -> Option<PathBuf> {
    let rest = uri.strip_prefix("file://")?;
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    // Percent-decoding, for spaces and non-ASCII names.
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() { if let Ok(b) = u8::from_str_radix(&rest[i + 1..i + 3], 16) { out.push(b); i += 3; continue; } }
        out.push(bytes[i]); i += 1;
    }
    let s = String::from_utf8(out).ok()?;
    // "/C:/Users/…" on Windows.
    Some(PathBuf::from(if cfg!(windows) { s.trim_start_matches('/').to_string() } else { s }))
}

/// VS Code and the editors built on it: the folders opened lately, and each `.code-workspace` file as a
/// workspace of its own (its folders, relative to the file).
fn vscode_like(dir: &str, key: &str, name: &str) -> Option<Source> {
    let db = app_support().join(dir).join("User/globalStorage/state.vscdb");
    if !db.is_file() { return None; }
    let json = sqlite_value(&db, "select value from ItemTable where key='history.recentlyOpenedPathsList'")?;
    let v: Value = serde_json::from_str(&json).ok()?;
    let mut folders = vec![];
    let mut workspaces = vec![];
    for e in v["entries"].as_array().into_iter().flatten() {
        if let Some(p) = e["folderUri"].as_str().and_then(file_uri_path) { folders.push(p); }
        if let Some(file) = e["workspace"]["configPath"].as_str().and_then(file_uri_path) {
            let Some(text) = std::fs::read_to_string(&file).ok() else { continue };
            let Some(cfg) = serde_json::from_str::<Value>(&text).ok() else { continue };
            let base = file.parent().unwrap_or(Path::new("/"));
            let paths = cfg["folders"].as_array().into_iter().flatten().filter_map(|f| f["path"].as_str()).map(|p| { let p = expand_home(p); if p.is_absolute() { p } else { base.join(p) } });
            let projects = projects(paths);
            if projects.is_empty() { continue; }
            let title = file.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "Workspace".into());
            workspaces.push(ImportedWorkspace { id: file.display().to_string(), title, icon: None, projects });
        }
    }
    let recent = projects(folders);
    if !recent.is_empty() { workspaces.insert(0, ImportedWorkspace { id: key.into(), title: name.into(), icon: None, projects: recent }); }
    (!workspaces.is_empty()).then(|| Source { key: key.into(), name: name.into(), syncable: false, workspaces })
}

/// JetBrains IDEs: each product's recent projects, together.
fn jetbrains() -> Option<Source> {
    let root = app_support().join("JetBrains");
    let mut paths = vec![];
    for product in std::fs::read_dir(&root).ok()?.flatten() {
        let file = product.path().join("options/recentProjects.xml");
        let Some(text) = std::fs::read_to_string(&file).ok() else { continue };
        for key in text.split("entry key=\"").skip(1).filter_map(|s| s.split('"').next()) { paths.push(expand_home(key)); }
    }
    one("jetbrains", "JetBrains IDEs", false, paths)
}

/// Zed: its workspaces, latest first; one with several folders becomes a workspace of its own.
fn zed() -> Option<Source> {
    let db = ["Zed/db/0-stable/db.sqlite", "Zed/db/0-preview/db.sqlite"].iter().map(|f| app_support().join(f)).find(|f| f.is_file())?;
    let rows = sqlite_value(&db, "select paths from workspaces where remote_connection_id is null and paths != '' order by timestamp desc")?;
    let mut folders = vec![];
    let mut workspaces = vec![];
    for row in rows.lines() {
        let mut paths: Vec<PathBuf> = vec![];
        for p in row.split(['\n', '\u{0}']).map(str::trim).filter(|p| p.starts_with('/') || p.get(1..3) == Some(":\\")).map(PathBuf::from) { if !paths.contains(&p) { paths.push(p); } }
        if paths.len() > 1 {
            let projects = projects(paths.clone());
            if projects.len() > 1 {
                let title = projects.iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(" + ");
                workspaces.push(ImportedWorkspace { id: format!("zed:{}", paths.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("|")), title, icon: None, projects });
                continue;
            }
        }
        folders.extend(paths);
    }
    let recent = projects(folders);
    if !recent.is_empty() { workspaces.insert(0, ImportedWorkspace { id: "zed".into(), title: "Zed".into(), icon: None, projects: recent }); }
    (!workspaces.is_empty()).then(|| Source { key: "zed".into(), name: "Zed".into(), syncable: false, workspaces })
}

/// SourceTree: the repositories in its bookmarks (an archive; every folder named in it that is a repository).
fn sourcetree() -> Option<Source> {
    let file = app_support().join("SourceTree/browser.plist");
    let root = plist::Value::from_file(&file).ok()?;
    let objects = root.as_dictionary()?.get("$objects")?.as_array()?;
    let paths: Vec<PathBuf> = objects.iter().filter_map(|v| v.as_string()).filter(|s| s.starts_with('/')).map(PathBuf::from).filter(|p| p.join(".git").exists()).collect();
    one("sourcetree", "SourceTree", false, paths)
}

/// Sublime Text: the folders of its session.
fn sublime() -> Option<Source> {
    let file = ["Sublime Text/Local/Session.sublime_session", "Sublime Text 3/Local/Session.sublime_session"].iter().map(|f| app_support().join(f)).find(|f| f.is_file())?;
    let v: Value = serde_json::from_str(&std::fs::read_to_string(file).ok()?).ok()?;
    let mut paths: Vec<PathBuf> = v["folder_history"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(PathBuf::from).collect();
    for w in v["windows"].as_array().into_iter().flatten() {
        for f in w["workspace"]["project"].as_str().into_iter().chain(w["folders"].as_array().into_iter().flatten().filter_map(|f| f.as_str())) { paths.push(PathBuf::from(f)); }
    }
    one("sublime", "Sublime Text", false, paths)
}

// ───────────────────────────── agents ─────────────────────────────

/// The folder a log's first lines name as the working directory.
fn cwd_in(file: &Path) -> Option<PathBuf> {
    use std::io::Read as _;
    let mut head = vec![0u8; 16 * 1024];
    let n = std::fs::File::open(file).ok()?.read(&mut head).ok()?;
    let text = String::from_utf8_lossy(&head[..n]);
    let at = text.find("\"cwd\":\"")? + 7;
    let end = text[at..].find('"')?;
    Some(PathBuf::from(text[at..at + end].replace("\\/", "/")))
}

/// Claude Code: the folders its conversations ran in (worktrees of Parcel's or other apps' making left out).
fn claude_code() -> Option<Source> {
    let root = std::env::var_os("CLAUDE_CONFIG_DIR").map(PathBuf::from).unwrap_or_else(|| home().join(".claude")).join("projects");
    let mut paths = vec![];
    for dir in std::fs::read_dir(&root).ok()?.flatten() {
        let Some(log) = std::fs::read_dir(dir.path()).ok().and_then(|d| d.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "jsonl"))) else { continue };
        if let Some(cwd) = cwd_in(&log) { paths.push(cwd); }
    }
    one("claude", "Claude Code", false, not_worktrees(paths))
}

/// Codex: the folders its sessions ran in.
fn codex() -> Option<Source> {
    let root = std::env::var_os("CODEX_HOME").map(PathBuf::from).unwrap_or_else(|| home().join(".codex")).join("sessions");
    let mut paths = vec![];
    let mut stack = vec![root];
    while let Some(dir) = stack.pop() {
        for e in std::fs::read_dir(&dir).ok().into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() { stack.push(p); } else if p.extension().is_some_and(|x| x == "jsonl") { if let Some(cwd) = cwd_in(&p) { paths.push(cwd); } }
        }
    }
    one("codex", "Codex", false, not_worktrees(paths))
}

/// Worktrees made by Parcel or other apps are left out: the project is their main folder.
fn not_worktrees(paths: Vec<PathBuf>) -> Vec<PathBuf> {
    let homes = [home().join(".parcel/worktrees"), home().join(".super.engineering/worktrees"), home().join(".superconductor/worktrees")];
    paths.into_iter().filter(|p| !homes.iter().any(|h| p.starts_with(h))).collect()
}

// ───────────────────────────── local sites ─────────────────────────────

/// Local (by Flywheel / WP Engine): its sites.
fn local_by_flywheel() -> Option<Source> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(app_support().join("Local/sites.json")).ok()?).ok()?;
    let paths = v.as_object()?.values().filter_map(|s| s["path"].as_str()).map(expand_home).collect();
    one("local", "Local", true, paths)
}

/// Laravel Herd / Valet: every site in a parked folder, and linked sites.
fn valet(name: &str, key: &str, config: &Path) -> Option<Source> {
    let v: Value = serde_json::from_str(&std::fs::read_to_string(config).ok()?).ok()?;
    let mut paths = vec![];
    for parked in v["paths"].as_array().into_iter().flatten().filter_map(|p| p.as_str()).map(expand_home) {
        for e in std::fs::read_dir(&parked).ok().into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() && !name_of(&p).starts_with('.') { paths.push(p); }
        }
    }
    let sites = config.parent().map(|d| d.join("Sites"));
    for e in sites.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() { if let Ok(target) = std::fs::read_link(e.path()) { paths.push(target); } }
    one(key, name, true, paths)
}

/// DDEV: the projects it knows (`approot` lines of its global config).
fn ddev() -> Option<Source> {
    let text = std::fs::read_to_string(home().join(".ddev/global_config.yaml")).ok()?;
    let paths = text.lines().filter_map(|l| l.trim().strip_prefix("approot:")).map(|p| PathBuf::from(p.trim().trim_matches('"').trim_matches('\''))).collect();
    one("ddev", "DDEV", true, paths)
}

// ───────────────────────────── Orca ─────────────────────────────

/// Orca (onorca.dev): the repositories each profile keeps, with its project groups as workspaces and the
/// ungrouped repositories under the profile's name. A profile's state is its SQLite database
/// (`profile_state_documents`: `repos` and `projectGroups` documents), or `orca-data.json` on older builds.
/// Repositories on SSH hosts are skipped: their paths are not on this machine.
fn orca() -> Option<Source> { orca_at(&app_support().join("Orca")) }

fn orca_at(root: &Path) -> Option<Source> {
    let index: Option<Value> = std::fs::read_to_string(root.join("orca-profile-index.json")).ok().and_then(|s| serde_json::from_str(&s).ok());
    let mut profiles: Vec<(String, String, PathBuf)> = index.as_ref().and_then(|i| i["profiles"].as_array()).into_iter().flatten()
        .filter_map(|p| Some((p["id"].as_str()?.to_string(), p["name"].as_str().unwrap_or("Personal").to_string())))
        .map(|(id, name)| (id.clone(), name, root.join("profiles").join(id))).collect();
    // Before profiles existed, the state sat in the data folder itself.
    if profiles.is_empty() { profiles.push(("local-default".into(), "Personal".into(), root.join("profiles/local-default"))); }
    if profiles.iter().all(|(.., d)| !d.is_dir()) { profiles = vec![("legacy".into(), "Personal".into(), root.to_path_buf())]; }
    let many = profiles.len() > 1;
    let mut workspaces = vec![];
    for (id, name, dir) in &profiles {
        let Some((repos, groups)) = orca_state(dir) else { continue };
        workspaces.extend(orca_workspaces(id, if many { name } else { "Orca" }, many, &repos, &groups));
    }
    (!workspaces.is_empty()).then(|| Source { key: "orca".into(), name: "Orca".into(), syncable: true, workspaces })
}

/// A profile's `repos` and `projectGroups`, from its database when there is one, else from its JSON file.
fn orca_state(dir: &Path) -> Option<(Value, Value)> {
    let db = dir.join("profile-state.db");
    if db.is_file() {
        let doc = |domain: &str| sqlite_value(&db, &format!("SELECT payload FROM profile_state_documents WHERE domain = '{domain}'")).and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null);
        return Some((doc("repos"), doc("projectGroups")));
    }
    let v: Value = serde_json::from_str(&std::fs::read_to_string(dir.join("orca-data.json")).ok()?).ok()?;
    Some((v["repos"].clone(), v["projectGroups"].clone()))
}

/// One workspace per project group holding a local repository (nested groups read "Parent / Child"), and
/// one for the rest, named after the profile. With several profiles the profile's name leads every title.
fn orca_workspaces(profile: &str, title: &str, prefixed: bool, repos: &Value, groups: &Value) -> Vec<ImportedWorkspace> {
    let groups: Vec<&Value> = groups.as_array().into_iter().flatten().collect();
    let group_title = |id: &str| -> String {
        let (mut parts, mut cur, mut hops) = (vec![], Some(id.to_string()), 0);
        while let (Some(gid), true) = (cur.take(), hops < 8) {
            let Some(g) = groups.iter().find(|g| g["id"].as_str() == Some(gid.as_str())) else { break };
            parts.insert(0, g["name"].as_str().unwrap_or("Group").to_string());
            cur = g["parentGroupId"].as_str().map(String::from);
            hops += 1;
        }
        parts.join(" / ")
    };
    let mut out: Vec<ImportedWorkspace> = vec![ImportedWorkspace { id: profile.into(), title: title.into(), icon: None, projects: vec![] }];
    for r in repos.as_array().into_iter().flatten() {
        let remote = r["connectionId"].as_str().is_some_and(|c| !c.is_empty())
            || r["executionHostId"].as_str().is_some_and(|h| h != "local");
        let Some(path) = r["path"].as_str().filter(|p| !p.is_empty() && !remote).map(expand_home) else { continue };
        if !path.is_dir() { continue; }
        let name = r["displayName"].as_str().filter(|n| !n.trim().is_empty()).map(String::from).unwrap_or_else(|| name_of(&path));
        let slot = match r["projectGroupId"].as_str().filter(|g| !g.is_empty()) {
            Some(gid) => {
                let id = format!("{profile}/{gid}");
                match out.iter().position(|w| w.id == id) {
                    Some(i) => i,
                    None => {
                        let t = group_title(gid);
                        out.push(ImportedWorkspace { id, title: if prefixed { format!("{title} · {t}") } else { t }, icon: None, projects: vec![] });
                        out.len() - 1
                    }
                }
            }
            None => 0,
        };
        if out.iter().any(|w| w.projects.iter().any(|p| p.path == path)) { continue; }
        out[slot].projects.push(ImportedProject { name, path });
    }
    out.retain(|w| !w.projects.is_empty());
    out
}

// ───────────────────────────── folders ─────────────────────────────

/// Git repositories under `root`, three levels deep at most, as a source named after the folder.
pub fn scan_folder(root: &Path) -> Option<Source> {
    let mut paths = vec![];
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if dir.join(".git").exists() { paths.push(dir); continue; }
        if depth >= 3 { continue; }
        let mut kids: Vec<PathBuf> = std::fs::read_dir(&dir).ok().into_iter().flatten().flatten().map(|e| e.path())
            .filter(|p| p.is_dir() && !name_of(p).starts_with('.') && !matches!(name_of(p).as_str(), "node_modules" | "vendor" | "target" | "build" | "dist" | "Pods" | "DerivedData")).collect();
        kids.sort();
        for k in kids.into_iter().rev() { stack.push((k, depth + 1)); }
    }
    paths.sort();
    let key = format!("folder:{}", root.display());
    one(&key, &name_of(root), false, paths)
}

#[cfg(test)]
mod tests {
    use super::*;
    /// An editor's database is in WAL mode, and its `-wal` and `-shm` files are gone once the editor has quit.
    #[test]
    fn reads_a_wal_database_whose_app_has_quit() {
        if !Command::new("sqlite3").arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) { return; }
        let dir = std::env::temp_dir().join(format!("parcel-wal-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let db = dir.join("state.vscdb");
        assert!(Command::new("sqlite3").arg(&db).arg("PRAGMA journal_mode=WAL; CREATE TABLE ItemTable (key TEXT, value TEXT); INSERT INTO ItemTable VALUES ('k', 'found');")
            .stdin(Stdio::null()).stdout(Stdio::null()).status().unwrap().success());
        // The system's sqlite3 leaves them behind (empty); an editor doesn't.
        for side in ["state.vscdb-wal", "state.vscdb-shm"] { let _ = std::fs::remove_file(dir.join(side)); }
        let value = sqlite_value(&db, "SELECT value FROM ItemTable WHERE key='k'");
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(value.as_deref(), Some("found"));
    }
    #[test]
    fn parses_super_engineering_workspaces_with_their_main_folders() {
        let v = serde_json::json!({"workspaces": [{"id": "w1", "title": "Apps", "icon": {"kind": "emoji", "text": "🌎"}, "sections": [{"projects": [
            {"name": "A", "items": [{"path": "/x/a-wt", "is_primary": false}, {"path": "/x/a", "is_primary": true}]},
            {"name": "B", "items": [{"path": "/x/b", "visible": false}]},
            {"name": "C", "items": [{"path": "/x/c"}]}]}]}]});
        let ws = parse_se(&v);
        assert_eq!(ws.len(), 1);
        assert_eq!((ws[0].title.as_str(), ws[0].icon.as_deref()), ("Apps", Some("🌎")));
        assert_eq!(ws[0].projects.iter().map(|p| p.path.to_string_lossy().to_string()).collect::<Vec<_>>(), ["/x/a", "/x/c"]);
    }
    #[test]
    fn reads_orca_profiles_groups_and_local_repos() {
        let t = std::env::temp_dir().join(format!("parcel-orca-{}", uuid::Uuid::new_v4().simple()));
        for d in ["repos/a", "repos/b", "repos/c", "repos/d", "profiles/p1", "profiles/p2"] { std::fs::create_dir_all(t.join(d)).unwrap(); }
        let r = |n: &str| t.join("repos").join(n).to_string_lossy().to_string();
        std::fs::write(t.join("orca-profile-index.json"), serde_json::json!({"schemaVersion": 1, "activeProfileId": "p1", "profiles": [{"id": "p1", "name": "Personal"}, {"id": "p2", "name": "Work"}]}).to_string()).unwrap();
        // p1 as the JSON file older builds wrote.
        std::fs::write(t.join("profiles/p1/orca-data.json"), serde_json::json!({
            "repos": [{"id": "1", "path": r("a"), "displayName": "Alpha", "projectGroupId": "g2"}, {"id": "2", "path": r("b"), "displayName": "Beta"},
                      {"id": "3", "path": "/srv/remote", "displayName": "Far", "connectionId": "ssh-1"}, {"id": "4", "path": t.join("repos/missing").to_string_lossy()}],
            "projectGroups": [{"id": "g1", "name": "Clients", "parentGroupId": null}, {"id": "g2", "name": "Acme", "parentGroupId": "g1"}]}).to_string()).unwrap();
        // p2 as the SQLite database current builds keep.
        if Command::new("sqlite3").arg("-version").stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok_and(|s| s.success()) {
            let repos = serde_json::json!([{"id": "5", "path": r("c"), "displayName": "Gamma"}, {"id": "6", "path": r("d"), "displayName": "Delta", "executionHostId": "ssh:x"}]).to_string();
            let sql = format!("CREATE TABLE profile_state_documents (domain TEXT PRIMARY KEY NOT NULL, payload TEXT NOT NULL, domain_version INTEGER NOT NULL, revision INTEGER NOT NULL, updated_at INTEGER NOT NULL, content_hash TEXT NOT NULL); INSERT INTO profile_state_documents VALUES ('repos', '{repos}', 1, 1, 0, 'x');");
            assert!(Command::new("sqlite3").arg(t.join("profiles/p2/profile-state.db")).arg(sql).stdin(Stdio::null()).status().unwrap().success());
        }
        let s = orca_at(&t).unwrap();
        let titles: Vec<(String, Vec<String>)> = s.workspaces.iter().map(|w| (w.title.clone(), w.projects.iter().map(|p| p.name.clone()).collect())).collect();
        assert_eq!(titles[0], ("Personal".to_string(), vec!["Beta".to_string()]));
        assert_eq!(titles[1], ("Personal · Clients / Acme".to_string(), vec!["Alpha".to_string()]));
        if titles.len() > 2 { assert_eq!(titles[2], ("Work".to_string(), vec!["Gamma".to_string()])); }
        assert_eq!(s.workspace_key(&s.workspaces[1]), "orca:p1/g2");
        let _ = std::fs::remove_dir_all(&t);
    }
    #[test]
    fn file_uris_become_paths() {
        // On Windows a file URI carries the drive: "file:///C:/Users/…" is "C:/Users/…".
        let (scheme, root) = if cfg!(windows) { ("file:///C:", "C:") } else { ("file://", "") };
        assert_eq!(file_uri_path(&format!("{scheme}/Users/me/My%20App")).unwrap(), PathBuf::from(format!("{root}/Users/me/My App")));
        assert_eq!(file_uri_path(&format!("{scheme}/Users/me/%C3%BCr%C3%BCn")).unwrap(), PathBuf::from(format!("{root}/Users/me/ürün")));
        assert!(file_uri_path("vscode-remote://x").is_none());
    }
    #[test]
    fn scans_repositories_under_a_folder() {
        let t = std::env::temp_dir().join(format!("parcel-scan-{}", uuid::Uuid::new_v4().simple()));
        for d in ["a/.git", "deep/b/.git", "deep/node_modules/c/.git", "plain"] { std::fs::create_dir_all(t.join(d)).unwrap(); }
        let s = scan_folder(&t).unwrap();
        let names: Vec<String> = s.workspaces[0].projects.iter().map(|p| p.name.clone()).collect();
        assert_eq!(names, ["a", "b"]);
        let _ = std::fs::remove_dir_all(&t);
    }
}
