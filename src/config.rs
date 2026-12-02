//! Connection configuration: project `.vscode/sftp.json` (JSONC, arrays, profiles),
//! Parcel-native `.parcel/connections.json` (SSH / WebDAV), and global connections.
use anyhow::{Context as _, Result, bail};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Protocol { Sftp, Ftp, Ftps, FtpsImplicit, Ssh, WebDav, WebDavs }

impl Protocol {
    pub fn label(self) -> &'static str {
        match self {
            Self::Sftp => "SFTP", Self::Ftp => "FTP", Self::Ftps => "FTPS", Self::FtpsImplicit => "FTPS (implicit)",
            Self::Ssh => "SSH", Self::WebDav => "WebDAV", Self::WebDavs => "WebDAV (HTTPS)",
        }
    }
    pub fn default_port(self) -> u16 {
        match self {
            Self::Sftp | Self::Ssh => 22,
            Self::FtpsImplicit => 990,
            Self::WebDav => 80,
            Self::WebDavs => 443,
            _ => 21,
        }
    }
    /// SSH file channel (SFTP subsystem) or interactive SSH — host keys and OpenSSH terminal apply.
    pub fn is_ssh(self) -> bool { matches!(self, Self::Sftp | Self::Ssh) }
}

/// Which project file holds a connection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectStore { Sftp, Parcel }

impl ProjectStore {
    pub fn for_draft(protocol: &str) -> Self {
        match protocol { "ssh" | "webdav" | "webdavs" => Self::Parcel, _ => Self::Sftp }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    /// Entry `index` of a project connection file; `profile` when generated from a named sftp.json profile.
    Project { root: PathBuf, index: usize, profile: Option<String>, store: ProjectStore },
    Global { index: usize },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Connection {
    pub id: String,
    pub name: String,
    pub protocol: Protocol,
    pub host: String,
    pub port: u16,
    pub username: String,
    pub password: Option<String>,
    pub password_key: Option<String>,
    pub private_key_path: Option<String>,
    pub passphrase: Option<String>,
    pub passphrase_key: Option<String>,
    pub agent: bool,
    pub remote_path: String,
    /// Local folder mapped to `remote_path`, relative to the project root.
    pub context: String,
    pub ignore: Vec<String>,
    /// Optional folder in the Connections list ("Clients / Acme").
    pub group: String,
    pub source: Source,
}

impl Connection {
    pub fn has_password(&self) -> bool { self.password.is_some() || self.password_key.is_some() }
    pub fn has_passphrase(&self) -> bool { self.passphrase.is_some() || self.passphrase_key.is_some() }
    pub fn saved_password(&self) -> Result<Option<String>> {
        match &self.password_key { Some(id) => crate::credentials::load(id).map(Some), None => Ok(self.password.clone()) }
    }
    pub fn saved_passphrase(&self) -> Result<Option<String>> {
        match &self.passphrase_key { Some(id) => crate::credentials::load(id).map(Some), None => Ok(self.passphrase.clone()) }
    }
    pub fn summary(&self) -> String {
        let user = if self.username.is_empty() { String::new() } else { format!("{}@", self.username) };
        format!("{} · {user}{}", self.protocol.label(), self.host)
    }
    pub fn is_global(&self) -> bool { matches!(self.source, Source::Global { .. }) }
    pub fn editable(&self) -> bool { !matches!(self.source, Source::Project { profile: Some(_), .. }) }
}

/// Strips `//` and `/* */` comments and trailing commas so serde_json can read JSONC.
pub fn strip_jsonc(input: &str) -> String {
    let chars: Vec<char> = input.chars().collect();
    let mut out = String::with_capacity(input.len());
    let (mut i, mut in_str) = (0, false);
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() { out.push(chars[i + 1]); i += 1; } else if c == '"' { in_str = false; }
            i += 1; continue;
        }
        match c {
            '"' => { in_str = true; out.push(c); i += 1; }
            '/' if chars.get(i + 1) == Some(&'/') => { while i < chars.len() && chars[i] != '\n' { i += 1; } }
            '/' if chars.get(i + 1) == Some(&'*') => { i += 2; while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') { i += 1; } i += 2; }
            _ => { out.push(c); i += 1; }
        }
    }
    // Comments are gone before looking past commas, including `, /* note */ }`.
    let chars: Vec<char> = out.chars().collect();
    let mut result = String::with_capacity(out.len()); let mut in_str = false; let mut escaped = false;
    for (i, &c) in chars.iter().enumerate() {
        if in_str {
            result.push(c);
            if escaped { escaped = false; } else if c == '\\' { escaped = true; } else if c == '"' { in_str = false; }
            continue;
        }
        if c == '"' { in_str = true; }
        if c == ',' && matches!(chars[i + 1..].iter().find(|c| !c.is_whitespace()), Some('}' | ']')) { continue; }
        result.push(c);
    }
    result
}

fn text(map: &Map<String, Value>, key: &str) -> Option<String> {
    map.get(key).and_then(|v| match v { Value::String(s) => Some(s.clone()), Value::Number(n) => Some(n.to_string()), _ => None })
}

fn from_map(map: &Map<String, Value>, source: Source, fallback_name: &str) -> Result<Connection> {
    let protocol = match text(map, "protocol").unwrap_or_else(|| "sftp".into()).to_lowercase().as_str() {
        "sftp" | "" => Protocol::Sftp,
        "ssh" => Protocol::Ssh,
        "webdav" => Protocol::WebDav,
        "webdavs" | "webdav+https" | "https" => Protocol::WebDavs,
        "ftp" => match map.get("secure") {
            Some(Value::Bool(true)) => Protocol::Ftps,
            Some(Value::String(s)) if s == "implicit" => Protocol::FtpsImplicit,
            Some(Value::String(s)) if s == "explicit" || s == "control" => Protocol::Ftps,
            _ => Protocol::Ftp,
        },
        "ftps" => Protocol::Ftps,
        other => bail!("Unsupported protocol \"{other}\""),
    };
    let port = match map.get("port") {
        None => protocol.default_port(),
        Some(v) => {
            let port = v.as_u64().or_else(|| v.as_str()?.parse().ok()).and_then(|p| u16::try_from(p).ok()).filter(|p| *p > 0);
            port.context("Port must be a number from 1 to 65535")?
        }
    };
    let ignore = map.get("ignore").and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|s| s.as_str().map(String::from)).collect()).unwrap_or_default();
    let name = text(map, "name").filter(|n| !n.is_empty()).unwrap_or_else(|| fallback_name.to_string());
    let id = match &source {
        Source::Project { root, index, profile, store } => format!("p:{}:{index}:{}:{store:?}", root.display(), profile.clone().unwrap_or_default()),
        Source::Global { index } => format!("g:{index}:{name}"),
    };
    Ok(Connection {
        id,
        name,
        protocol,
        host: text(map, "host").unwrap_or_default(),
        port,
        username: text(map, "username").unwrap_or_default(),
        password: text(map, "password").filter(|s| !s.is_empty()),
        password_key: text(map, "passwordKey"),
        private_key_path: text(map, "privateKeyPath").filter(|s| !s.is_empty()),
        passphrase: text(map, "passphrase").filter(|s| !s.is_empty()),
        passphrase_key: text(map, "passphraseKey"),
        agent: map.get("agent").map(|v| !v.is_null() && v != &Value::Bool(false)).unwrap_or(false),
        remote_path: text(map, "remotePath").unwrap_or_else(|| "/".into()),
        context: text(map, "context").or_else(|| text(map, "localPath")).unwrap_or_default(),
        ignore,
        group: text(map, "group").unwrap_or_default(),
        source,
    })
}

/// Expands one sftp.json entry: the entry itself, or one connection per named profile.
fn expand(entry: &Value, root: &Path, index: usize, fallback: &str, store: ProjectStore) -> Result<Vec<Connection>> {
    let Some(map) = entry.as_object() else { bail!("Connection {} is not an object", index + 1) };
    let mut base = map.clone();
    let profiles = if store == ProjectStore::Sftp { base.remove("profiles") } else { None };
    let mut out = vec![from_map(&base, Source::Project { root: root.into(), index, profile: None, store }, fallback)?];
    if let Some(Value::Object(profiles)) = profiles {
        for (profile, overrides) in profiles {
            let mut merged = base.clone();
            if let Some(o) = overrides.as_object() { for (k, v) in o { merged.insert(k.clone(), v.clone()); } }
            let mut c = from_map(&merged, Source::Project { root: root.into(), index, profile: Some(profile.clone()), store }, fallback)?;
            c.name = format!("{} · {profile}", out[0].name);
            out.push(c);
        }
    }
    Ok(out)
}

pub fn project_file(root: &Path) -> PathBuf { root.join(".vscode").join("sftp.json") }

/// Parcel-native connections (SSH, WebDAV) for a project — never mixed into sftp.json.
pub fn parcel_connections_file(root: &Path) -> PathBuf { root.join(".parcel").join("connections.json") }

pub fn project_store_file(root: &Path, store: ProjectStore) -> PathBuf {
    match store { ProjectStore::Sftp => project_file(root), ProjectStore::Parcel => parcel_connections_file(root) }
}

fn load_store_file(root: &Path, store: ProjectStore) -> Result<Vec<Connection>> {
    let file = project_store_file(root, store);
    let Ok(raw) = std::fs::read_to_string(&file) else { return Ok(vec![]) };
    let mut value: Value = serde_json::from_str(&strip_jsonc(&raw)).with_context(|| format!("{} is not valid JSON", file.display()))?;
    if crate::credentials::protect(&mut value)? { write_json(&file, &value)?; }
    let fallback = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Connection".into());
    match &value {
        Value::Array(items) => Ok(items.iter().enumerate().map(|(i, v)| expand(v, root, i, &fallback, store)).collect::<Result<Vec<_>>>()?.concat()),
        Value::Object(_) => expand(&value, root, 0, &fallback, store),
        _ => bail!("{} must contain an object or an array", file.display()),
    }
}

fn load_project_dir(root: &Path) -> Result<Vec<Connection>> {
    let mut out = load_store_file(root, ProjectStore::Sftp)?;
    out.extend(load_store_file(root, ProjectStore::Parcel)?);
    Ok(out)
}

/// Folders never searched for nested connection files (dependencies, build output, VCS).
const SKIP_DIRS: &[&str] = &["node_modules", "target", "vendor", "dist", "build", "out", ".next", "storage", "backups", "uploads"];

/// Reads a project's connections from `.vscode/sftp.json` and `.parcel/connections.json` at the root
/// and up to three folder levels below (monorepos: apps/web, services/api/worker), the depth
/// `deploy::detect` scans. An unreadable file at the root fails the project; one in a subfolder is
/// left out (see `load_project_lenient` for the message).
pub fn load_project(root: &Path) -> Result<Vec<Connection>> {
    let (out, errors) = load_project_lenient(root)?;
    for e in &errors { eprintln!("parcel: {e}"); }
    Ok(out)
}

/// Like `load_project`, but a bad file in a subfolder doesn't drop the others: its error comes back
/// next to the connections that did load.
pub fn load_project_lenient(root: &Path) -> Result<(Vec<Connection>, Vec<String>)> {
    let mut out = load_project_dir(root)?;
    let mut errors = vec![];
    let mut subs: Vec<PathBuf> = vec![];
    let mut stack = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = stack.pop() {
        if depth >= 3 { continue; }
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            if !e.file_type().map(|t| t.is_dir()).unwrap_or(false) { continue; }
            let name = e.file_name().to_string_lossy().to_string();
            if name.starts_with('.') || SKIP_DIRS.contains(&name.as_str()) || name.ends_with(".xcodeproj") || name.ends_with(".xcworkspace") { continue; }
            subs.push(e.path());
            stack.push((e.path(), depth + 1));
        }
    }
    subs.sort();
    for sub in subs {
        if project_file(&sub).exists() || parcel_connections_file(&sub).exists() {
            match load_project_dir(&sub) {
                Ok(c) => out.extend(c),
                Err(e) => errors.push(format!("{:#}", e)),
            }
        }
    }
    Ok((out, errors))
}

pub fn load_global() -> Result<Vec<Connection>> {
    let Ok(raw) = std::fs::read_to_string(crate::store::global_connections_file()) else { return Ok(vec![]) };
    let mut value: Value = serde_json::from_str(&strip_jsonc(&raw))?;
    if crate::credentials::protect(&mut value)? { write_json(&crate::store::global_connections_file(), &value)?; }
    value.as_array().map(|a| a.iter().enumerate().map(|(i, v)| from_map(v.as_object().context("invalid connection")?, Source::Global { index: i }, "Connection")).collect()).unwrap_or(Ok(vec![]))
}

/// Fields edited by the connection form. Unknown fields of an existing entry are kept.
#[derive(Clone, Debug, Default)]
pub struct Draft {
    pub name: String, pub protocol: String, pub host: String, pub port: String, pub username: String,
    pub password: String, pub private_key_path: String, pub remote_path: String, pub context: String,
    /// Don't store a password; ask for it on every connection.
    pub ask_password: bool,
    pub group: String,
}

impl Draft {
    pub fn from_connection(c: &Connection) -> Self {
        Self {
            name: c.name.clone(),
            protocol: match c.protocol {
                Protocol::Sftp => "sftp", Protocol::Ftp => "ftp", Protocol::Ftps => "ftps", Protocol::FtpsImplicit => "ftps-implicit",
                Protocol::Ssh => "ssh", Protocol::WebDav => "webdav", Protocol::WebDavs => "webdavs",
            }.into(),
            host: c.host.clone(), port: c.port.to_string(), username: c.username.clone(), password: String::new(),
            private_key_path: c.private_key_path.clone().unwrap_or_default(), remote_path: c.remote_path.clone(), context: c.context.clone(),
            ask_password: !c.has_password() && c.private_key_path.is_none() && !c.agent,
            group: c.group.clone(),
        }
    }
    fn apply(&self, map: &mut Map<String, Value>) -> Result<()> {
        if self.host.trim().is_empty() { bail!("Host is required.") }
        let (protocol, secure) = match self.protocol.as_str() {
            "ftp" => ("ftp", None),
            "ftps" => ("ftp", Some(Value::Bool(true))),
            "ftps-implicit" => ("ftp", Some(Value::String("implicit".into()))),
            "ssh" => ("ssh", None),
            "webdav" => ("webdav", None),
            "webdavs" => ("webdavs", None),
            _ => ("sftp", None),
        };
        let set = |map: &mut Map<String, Value>, k: &str, v: &str| { if v.trim().is_empty() { map.remove(k); } else { map.insert(k.into(), Value::String(v.trim().into())); } };
        set(map, "name", &self.name);
        map.insert("protocol".into(), Value::String(protocol.into()));
        match secure { Some(s) => { map.insert("secure".into(), s); } None => { map.remove("secure"); } }
        set(map, "host", &self.host);
        match self.port.trim() { "" => { map.remove("port"); } p => { map.insert("port".into(), Value::from(p.parse::<u16>().ok().filter(|p| *p > 0).context("Port must be a number from 1 to 65535.")?)); } }
        set(map, "username", &self.username);
        if self.ask_password { map.remove("password"); map.remove("passwordKey"); } else if !self.password.is_empty() { map.insert("password".into(), Value::String(self.password.clone())); }
        // WebDAV has no private keys; drop leftover fields when switching protocol.
        if matches!(protocol, "webdav" | "webdavs") {
            map.remove("privateKeyPath"); map.remove("passphrase"); map.remove("passphraseKey"); map.remove("agent");
        } else {
            set(map, "privateKeyPath", &self.private_key_path);
        }
        map.insert("remotePath".into(), Value::String(if self.remote_path.trim().is_empty() { "/".into() } else { self.remote_path.trim().into() }));
        set(map, "context", &self.context);
        set(map, "group", &self.group);
        Ok(())
    }
}

fn write_json(file: &Path, value: &Value) -> Result<()> {
    let mut protected = value.clone();
    crate::credentials::protect(&mut protected)?;
    if let Some(dir) = file.parent() { std::fs::create_dir_all(dir)?; }
    crate::local::write_atomic(file, (serde_json::to_string_pretty(&protected)? + "\n").as_bytes())
}

/// Advanced fields from the connection form.
#[derive(Clone, Debug, Default)]
pub struct Extra { pub passphrase: String, pub agent: bool, pub ignore: Vec<String>, pub settings: Vec<(&'static str, Option<Value>)> }

/// How an sftp.json setting is edited.
#[derive(Clone, Copy, PartialEq)]
pub enum Kind { Bool, Text, Number, List }

/// Which protocols a setting applies to.
#[derive(Clone, Copy, PartialEq)]
pub enum Only { Any, Sftp, Ftp }

/// A setting from the sftp.json format (the VS Code SFTP extension's) that the form edits. Dotted keys
/// are nested objects ("watcher.autoUpload"). Tabs: 0 Connection, 1 Sync, 2 Files, 3 Other.
pub struct Setting { pub key: &'static str, pub label: &'static str, pub help: &'static str, pub kind: Kind, pub tab: u8, pub only: Only }

pub const SETTINGS: &[Setting] = &[
    Setting { key: "connectTimeout", label: "Connect timeout (ms)", help: "", kind: Kind::Number, tab: 0, only: Only::Any },
    Setting { key: "sshConfigPath", label: "SSH config file", help: "Read host settings from this file, like ~/.ssh/config.", kind: Kind::Text, tab: 0, only: Only::Sftp },
    Setting { key: "interactiveAuth", label: "Keyboard-interactive login", help: "For servers that ask questions during login (one-time codes).", kind: Kind::Bool, tab: 0, only: Only::Sftp },
    Setting { key: "passive", label: "Passive mode", help: "", kind: Kind::Bool, tab: 0, only: Only::Ftp },
    Setting { key: "uploadOnSave", label: "Upload on save", help: "Upload a file when it is saved.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "downloadOnOpen", label: "Download on open", help: "Fetch the remote copy when a file is opened.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "useTempFile", label: "Upload through a temporary file", help: "Write to a temporary name, then rename, so a half-uploaded file is never served.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "openSsh", label: "Use OpenSSH-compatible upload", help: "", kind: Kind::Bool, tab: 1, only: Only::Sftp },
    Setting { key: "syncOption.delete", label: "Delete remote files missing locally", help: "When syncing a folder.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "syncOption.skipCreate", label: "Only update existing files", help: "Don't create new files when syncing.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "syncOption.ignoreExisting", label: "Skip files that already exist", help: "", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "syncOption.update", label: "Only newer files", help: "Transfer a file only when it is newer than the other side's.", kind: Kind::Bool, tab: 1, only: Only::Any },
    Setting { key: "concurrency", label: "Parallel transfers", help: "", kind: Kind::Number, tab: 1, only: Only::Any },
    Setting { key: "filePerm", label: "File permissions", help: "Octal, like 644.", kind: Kind::Number, tab: 1, only: Only::Sftp },
    Setting { key: "dirPerm", label: "Folder permissions", help: "Octal, like 755.", kind: Kind::Number, tab: 1, only: Only::Sftp },
    Setting { key: "ignoreFile", label: "Ignore file", help: "A .gitignore-style file with more patterns.", kind: Kind::Text, tab: 2, only: Only::Any },
    Setting { key: "watcher.files", label: "Watch files", help: "Glob of local files to watch, like dist/**/*.", kind: Kind::Text, tab: 2, only: Only::Any },
    Setting { key: "watcher.autoUpload", label: "Upload changed files", help: "", kind: Kind::Bool, tab: 2, only: Only::Any },
    Setting { key: "watcher.autoDelete", label: "Delete removed files", help: "", kind: Kind::Bool, tab: 2, only: Only::Any },
    Setting { key: "remoteExplorer.filesExclude", label: "Hide in the remote browser", help: "Comma separated globs.", kind: Kind::List, tab: 2, only: Only::Any },
    Setting { key: "remoteExplorer.order", label: "Order in lists", help: "", kind: Kind::Number, tab: 2, only: Only::Any },
    Setting { key: "remoteTimeOffsetInHours", label: "Server clock offset (hours)", help: "When the server's times are off.", kind: Kind::Number, tab: 2, only: Only::Any },
    Setting { key: "limitOpenFilesOnRemote", label: "Max files open on the server", help: "", kind: Kind::Number, tab: 2, only: Only::Any },
    Setting { key: "debug", label: "Debug logging", help: "", kind: Kind::Bool, tab: 3, only: Only::Any },
];

/// A dotted key's value in a connection entry.
pub fn get_path<'a>(map: &'a Map<String, Value>, key: &str) -> Option<&'a Value> {
    let mut parts = key.split('.');
    let mut cur = map.get(parts.next()?)?;
    for part in parts { cur = cur.as_object()?.get(part)?; }
    Some(cur)
}

/// Sets or removes a dotted key; an object left empty is removed too.
pub fn set_path(map: &mut Map<String, Value>, key: &str, value: Option<Value>) {
    match key.split_once('.') {
        None => { match value { Some(v) => { map.insert(key.into(), v); } None => { map.remove(key); } } }
        Some((head, rest)) => {
            if value.is_none() && !map.contains_key(head) { return; }
            let entry = map.entry(head.to_string()).or_insert_with(|| Value::Object(Map::new()));
            if !entry.is_object() { *entry = Value::Object(Map::new()); }
            let child = entry.as_object_mut().expect("object");
            set_path(child, rest, value);
            if child.is_empty() { map.remove(head); }
        }
    }
}

/// The connection's own entry as stored (for settings the form doesn't model as fields).
pub fn raw_entry(source: &Source) -> Option<Map<String, Value>> {
    let (file, index) = match source {
        Source::Project { root, index, profile: None, store } => (project_store_file(root, *store), *index),
        Source::Global { index } => (crate::store::global_connections_file(), *index),
        _ => return None,
    };
    let value: Value = serde_json::from_str(&strip_jsonc(&std::fs::read_to_string(file).ok()?)).ok()?;
    match value { Value::Array(items) => items.get(index)?.as_object().cloned(), Value::Object(m) if index == 0 => Some(m), _ => None }
}

fn write_entry(file: &Path, index: Option<usize>, as_global_or_parcel_array: bool, combined: impl FnOnce(&mut Map<String, Value>) -> Result<()>) -> Result<()> {
    let mut value: Value = match std::fs::read_to_string(file) { Ok(raw) => serde_json::from_str(&strip_jsonc(&raw))?, Err(_) => Value::Null };
    match (&mut value, index) {
        (Value::Null, None) => {
            let mut m = Map::new(); combined(&mut m)?;
            value = if as_global_or_parcel_array { Value::Array(vec![Value::Object(m)]) } else { Value::Object(m) };
        }
        (Value::Object(m), Some(0)) => combined(m)?,
        (Value::Object(_), None) => { let mut m = Map::new(); combined(&mut m)?; let old = value.take(); value = Value::Array(vec![old, Value::Object(m)]); }
        (Value::Array(items), Some(i)) => combined(items.get_mut(i).and_then(|v| v.as_object_mut()).context("Connection no longer exists.")?)?,
        (Value::Array(items), None) => { let mut m = Map::new(); combined(&mut m)?; items.push(Value::Object(m)); }
        _ => bail!("{} has an unexpected format.", file.display()),
    }
    write_json(file, &value)
}

impl Extra {
    fn apply(&self, map: &mut Map<String, Value>) {
        for (key, value) in &self.settings { set_path(map, key, value.clone()); }
        if !self.passphrase.is_empty() { map.insert("passphrase".into(), Value::String(self.passphrase.clone())); }
        if self.agent { if !map.get("agent").is_some_and(|v| v.is_string()) { map.insert("agent".into(), Value::Bool(true)); } } else { map.remove("agent"); }
        if self.ignore.is_empty() { map.remove("ignore"); } else { map.insert("ignore".into(), Value::Array(self.ignore.iter().cloned().map(Value::String).collect())); }
    }
}

/// Adds (`existing = None`) or updates a connection, in the project's sftp.json or the global list.
pub fn save_with(draft: &Draft, extra: &Extra, project: Option<&Path>, existing: Option<&Source>) -> Result<()> {
    let combined = |m: &mut Map<String, Value>| -> Result<()> { draft.apply(m)?; extra.apply(m); Ok(()) };
    let global = crate::store::global_connections_file();
    let new_store = ProjectStore::for_draft(&draft.protocol);
    match (existing, project) {
        (Some(Source::Global { index }), _) => write_entry(&global, Some(*index), true, combined),
        (None, None) => write_entry(&global, None, true, combined),
        (Some(Source::Project { profile: Some(_), .. }), _) => bail!("Profile connections are edited in sftp.json."),
        (Some(Source::Project { root, index, store, .. }), _) => {
            // sftp.json keeps its own format: SFTP / FTP only, and its entries never move elsewhere.
            if *store != new_store {
                bail!(match store {
                    ProjectStore::Sftp => "This connection is in .vscode/sftp.json, which holds SFTP and FTP only. Add a new connection for SSH or WebDAV.",
                    ProjectStore::Parcel => "This connection is in .parcel/connections.json. Add a new connection for SFTP or FTP; it goes in .vscode/sftp.json.",
                });
            }
            write_entry(&project_store_file(root, *store), Some(*index), *store == ProjectStore::Parcel, combined)
        }
        (None, Some(root)) => write_entry(&project_store_file(root, new_store), None, new_store == ProjectStore::Parcel, combined),
    }
}

/// Stores a password the user chose to remember at the connect prompt.
pub fn remember_password(source: &Source, password: &str) -> Result<()> {
    let (file, index) = match source {
        Source::Project { root, index, profile: None, store } => (project_store_file(root, *store), *index),
        Source::Global { index } => (crate::store::global_connections_file(), *index),
        _ => bail!("Profile connections are edited in sftp.json."),
    };
    let mut value: Value = serde_json::from_str(&strip_jsonc(&std::fs::read_to_string(&file)?))?;
    let entry = match &mut value { Value::Array(items) => items.get_mut(index).and_then(|v| v.as_object_mut()), Value::Object(m) if index == 0 => Some(m), _ => None };
    entry.context("Connection no longer exists.")?.insert("password".into(), Value::String(password.into()));
    write_json(&file, &value)
}

/// Moves a global connection into a group ("" removes it from its group).
pub fn set_group(index: usize, group: &str) -> Result<()> {
    let file = crate::store::global_connections_file();
    let mut value: Value = serde_json::from_str(&strip_jsonc(&std::fs::read_to_string(&file)?))?;
    let Value::Array(items) = &mut value else { bail!("{} has an unexpected format.", file.display()) };
    let entry = items.get_mut(index).and_then(|v| v.as_object_mut()).context("Connection no longer exists.")?;
    if group.trim().is_empty() { entry.remove("group"); } else { entry.insert("group".into(), Value::String(group.trim().into())); }
    write_json(&file, &value)
}

/// Moves global connection `from` to `to`'s place in the file, into `group` (the group of the one it was
/// dropped on; "" for none).
pub fn move_global(from: usize, to: usize, group: &str) -> Result<()> { move_in(&crate::store::global_connections_file(), from, to, group) }

fn move_in(file: &Path, from: usize, to: usize, group: &str) -> Result<()> {
    let file = file.to_path_buf();
    let mut value: Value = serde_json::from_str(&strip_jsonc(&std::fs::read_to_string(&file)?))?;
    let Value::Array(items) = &mut value else { bail!("{} has an unexpected format.", file.display()) };
    if from >= items.len() || to >= items.len() { bail!("Connection no longer exists."); }
    let mut item = items.remove(from);
    if let Some(entry) = item.as_object_mut() {
        if group.trim().is_empty() { entry.remove("group"); } else { entry.insert("group".into(), Value::String(group.trim().into())); }
    }
    items.insert(to, item);
    write_json(&file, &value)
}

pub fn remove_global(index: usize) -> Result<()> {
    let file = crate::store::global_connections_file();
    let mut value: Value = serde_json::from_str(&strip_jsonc(&std::fs::read_to_string(&file)?))?;
    if let Value::Array(items) = &mut value { if index < items.len() { items.remove(index); } }
    write_json(&file, &value)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ssh_and_webdav_live_in_their_own_file_and_sftp_json_is_untouched() {
        let dir = std::env::temp_dir().join(format!("parcel-conn-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        let sftp = "{\"name\":\"Prod\",\"protocol\":\"sftp\",\"host\":\"h\",\"remotePath\":\"/www\"}";
        std::fs::write(dir.join(".vscode/sftp.json"), sftp).unwrap();
        let extra = Extra { passphrase: String::new(), agent: false, ignore: vec![], settings: vec![] };
        let draft = |protocol: &str, name: &str| Draft { name: name.into(), protocol: protocol.into(), host: "files.example".into(), port: String::new(), username: String::new(),
            password: String::new(), private_key_path: String::new(), remote_path: "/".into(), context: String::new(), ask_password: true, group: String::new() };
        save_with(&draft("ssh", "Box"), &extra, Some(&dir), None).unwrap();
        save_with(&draft("webdavs", "Cloud"), &extra, Some(&dir), None).unwrap();
        assert_eq!(std::fs::read_to_string(dir.join(".vscode/sftp.json")).unwrap(), sftp);
        let all = load_project(&dir).unwrap();
        let protos: Vec<Protocol> = all.iter().map(|c| c.protocol).collect();
        assert_eq!(protos, [Protocol::Sftp, Protocol::Ssh, Protocol::WebDavs]);
        // An sftp.json entry can't become SSH (it would have to leave the file).
        assert!(save_with(&draft("ssh", "Prod"), &extra, None, Some(&all[0].source)).is_err());
        // Editing the SSH one stays in .parcel/connections.json.
        save_with(&draft("ssh", "Box 2"), &extra, None, Some(&all[1].source)).unwrap();
        assert!(load_project(&dir).unwrap().iter().any(|c| c.name == "Box 2"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn nested_settings_are_set_and_cleared() {
        let mut m = Map::new();
        set_path(&mut m, "watcher.autoUpload", Some(Value::Bool(true)));
        set_path(&mut m, "watcher.files", Some(Value::String("dist/**".into())));
        assert_eq!(get_path(&m, "watcher.autoUpload"), Some(&Value::Bool(true)));
        set_path(&mut m, "watcher.autoUpload", None);
        set_path(&mut m, "watcher.files", None);
        assert!(m.is_empty());
        set_path(&mut m, "syncOption.delete", None);
        assert!(m.is_empty());
    }

    #[test]
    fn nested_sftp_json_three_levels_and_bad_one_is_skipped() {
        let dir = std::env::temp_dir().join(format!("parcel-deep-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(dir.join("apps/web/site/.vscode")).unwrap();
        std::fs::create_dir_all(dir.join("apps/api/.vscode")).unwrap();
        std::fs::create_dir_all(dir.join("node_modules/x/.vscode")).unwrap();
        std::fs::write(dir.join("apps/web/site/.vscode/sftp.json"), "{\"name\":\"Deep\",\"host\":\"h\",\"remotePath\":\"/www\"}").unwrap();
        std::fs::write(dir.join("apps/api/.vscode/sftp.json"), "{ not json").unwrap();
        std::fs::write(dir.join("node_modules/x/.vscode/sftp.json"), "{\"name\":\"Dep\",\"host\":\"h\"}").unwrap();
        let (c, errors) = load_project_lenient(&dir).unwrap();
        assert_eq!(c.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(), ["Deep"]);
        assert_eq!(errors.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn moving_a_connection_reorders_the_file_and_takes_the_target_group() {
        let dir = std::env::temp_dir().join(format!("parcel-move-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("connections.json");
        std::fs::write(&file, r#"[{"name":"A","host":"a"},{"name":"B","host":"b","group":"Work"},{"name":"C","host":"c"}]"#).unwrap();
        move_in(&file, 0, 2, "").unwrap();
        move_in(&file, 0, 1, "Work").unwrap();
        let v: Value = serde_json::from_str(&std::fs::read_to_string(&file).unwrap()).unwrap();
        let names: Vec<&str> = v.as_array().unwrap().iter().map(|x| x["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["C", "B", "A"]);
        assert_eq!(v[1]["group"], "Work");
        assert!(move_in(&file, 5, 0, "").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn jsonc_and_profiles() {
        let dir = std::env::temp_dir().join(format!("sc-test-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(dir.join(".vscode")).unwrap();
        std::fs::write(dir.join(".vscode/sftp.json"), "// c\n{\"name\":\"Site\",\"host\":\"h\",/* x */\"remotePath\":\"/www\",\"profiles\":{\"prod\":{\"remotePath\":\"/prod\",},},}").unwrap();
        let c = load_project(&dir).unwrap();
        assert_eq!(c.len(), 2);
        assert_eq!(c[1].remote_path, "/prod");
        assert_eq!(c[1].name, "Site · prod");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
