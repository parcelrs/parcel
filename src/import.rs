//! Import connections from other clients: FileZilla, ForkLift, Cyberduck, WinSCP and ~/.ssh/config.
//! Nothing is saved here; the UI shows the candidates and the user picks what to add.
use crate::config::{Draft, Extra};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug)]
pub struct Candidate {
    pub source: &'static str,
    pub group: String,
    pub draft: Draft,
    pub extra: Extra,
    /// The source stored a password (only applied when the user opts in).
    pub password: Option<String>,
}

impl Candidate {
}

fn home() -> PathBuf { dirs::home_dir().unwrap_or_default() }

fn unescape(s: &str) -> String {
    s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#10;", "\n").replace("&amp;", "&")
}

fn tag(block: &str, name: &str) -> Option<String> {
    let start = block.find(&format!("<{name}"))?;
    let open_end = start + block[start..].find('>')? + 1;
    if block[start..open_end].ends_with("/>") { return None; }
    let close = open_end + block[open_end..].find(&format!("</{name}>"))?;
    Some(unescape(block[open_end..close].trim()))
}

fn b64(s: &str) -> Option<String> {
    const T: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = vec![];
    let (mut buf, mut bits) = (0u32, 0);
    for c in s.bytes().filter(|c| !c.is_ascii_whitespace() && *c != b'=') {
        buf = (buf << 6) | T.iter().position(|&t| t == c)? as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; out.push((buf >> bits) as u8); buf &= (1 << bits) - 1; }
    }
    String::from_utf8(out).ok()
}

fn draft(name: &str, protocol: &str, host: &str, port: &str, user: &str, remote: &str) -> Draft {
    Draft { name: name.into(), protocol: protocol.into(), host: host.into(), port: port.into(), username: user.into(), remote_path: if remote.is_empty() { "/".into() } else { remote.into() }, ..Default::default() }
}

/// FileZilla Site Manager (sitemanager.xml), including folders.
pub fn filezilla() -> Vec<Candidate> {
    let candidates = [home().join(".config/filezilla/sitemanager.xml"), dirs::config_dir().unwrap_or_default().join("FileZilla/sitemanager.xml")];
    let Some(xml) = candidates.iter().find_map(|p| std::fs::read_to_string(p).ok()) else { return vec![] };
    let mut out = vec![];
    let mut folders: Vec<String> = vec![];
    let mut i = 0;
    while i < xml.len() {
        let rest = &xml[i..];
        let Some(lt) = rest.find('<') else { break };
        let at = i + lt;
        let r = &xml[at..];
        if r.starts_with("<Folder") {
            let gt = at + r.find('>').unwrap_or(0) + 1;
            let name_end = gt + xml[gt..].find('<').unwrap_or(0);
            folders.push(unescape(xml[gt..name_end].trim()));
            i = name_end;
        } else if r.starts_with("</Folder>") {
            folders.pop();
            i = at + 9;
        } else if r.starts_with("<Server>") {
            let end = at + r.find("</Server>").unwrap_or(r.len());
            let block = &xml[at..end];
            let protocol = match tag(block, "Protocol").as_deref() { Some("1") => "sftp", Some("3") => "ftps-implicit", Some("4") => "ftps", _ => "ftp" };
            let host = tag(block, "Host").unwrap_or_default();
            let mut d = draft(&tag(block, "Name").unwrap_or_else(|| host.clone()), protocol, &host, &tag(block, "Port").unwrap_or_default(), &tag(block, "User").unwrap_or_default(), &tag(block, "RemoteDir").map(|r| filezilla_path(&r)).unwrap_or_default());
            let key = tag(block, "Keyfile").unwrap_or_default();
            d.private_key_path = key;
            let password = block.find("<Pass").and_then(|_| tag(block, "Pass")).and_then(|p| if block.contains("encoding=\"base64\"") { b64(&p) } else { Some(p) }).filter(|p| !p.is_empty());
            if !host.is_empty() { out.push(Candidate { source: "FileZilla", group: folders.join(" / "), draft: d, extra: Extra::default(), password }); }
            i = end + 9;
        } else {
            i = at + 1;
        }
    }
    out
}

/// FileZilla stores remote paths as "1 0 3 var 3 www" (type, prefix length, then length-prefixed segments).
fn filezilla_path(raw: &str) -> String {
    let parts: Vec<&str> = raw.split(' ').collect();
    if parts.len() < 2 { return raw.to_string(); }
    let mut segs = vec![];
    let mut i = 2;
    while i + 1 < parts.len() + 1 && i < parts.len() {
        let Ok(n) = parts[i].parse::<usize>() else { break };
        let mut seg = String::new();
        i += 1;
        while i < parts.len() && seg.len() < n { if !seg.is_empty() { seg.push(' '); } seg.push_str(parts[i]); i += 1; }
        segs.push(seg);
    }
    if segs.is_empty() { "/".into() } else { format!("/{}", segs.join("/")) }
}

/// ForkLift favorites (Favorites.json): remote items carry server attributes.
pub fn forklift() -> Vec<Candidate> {
    let path = home().join("Library/Application Support/ForkLift/Favorites/Favorites.json");
    let Some(v) = std::fs::read_to_string(path).ok().and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok()) else { return vec![] };
    let mut out = vec![];
    fn walk(items: &serde_json::Value, group: &str, out: &mut Vec<Candidate>) {
        for it in items.as_array().into_iter().flatten() {
            let a = &it["attributes"];
            let get = |k: &[&str]| k.iter().find_map(|k| a[*k].as_str().map(String::from).or_else(|| a[*k].as_u64().map(|n| n.to_string()))).unwrap_or_default();
            let host = get(&["Server", "Host", "Hostname", "server", "host"]);
            if !host.is_empty() {
                let kind = format!("{} {}", it["type"].as_str().unwrap_or_default(), get(&["Protocol", "protocol"])).to_lowercase();
                let protocol = if kind.contains("sftp") || kind.contains("ssh") { "sftp" } else if kind.contains("ftps") { "ftps" } else if kind.contains("ftp") { "ftp" } else { "" };
                if !protocol.is_empty() {
                    let d = draft(&get(&["Name", "name"]), protocol, &host, &get(&["Port", "port"]), &get(&["Username", "User", "username"]), &get(&["RemotePath", "Path", "path"]));
                    out.push(Candidate { source: "ForkLift", group: group.to_string(), draft: d, extra: Extra::default(), password: None });
                }
            }
            let name = a["Name"].as_str().unwrap_or(group);
            walk(&it["childItems"], if it["type"] == "Group" { name } else { group }, out);
        }
    }
    walk(&v["favorites"], "", &mut out);
    out
}

fn plist_dict(xml: &str) -> std::collections::HashMap<String, String> {
    let mut map = std::collections::HashMap::new();
    let mut rest = xml;
    while let Some(k) = rest.find("<key>") {
        let after = &rest[k + 5..];
        let Some(ke) = after.find("</key>") else { break };
        let key = unescape(&after[..ke]);
        let tail = &after[ke + 6..];
        let tail = tail.trim_start();
        if let Some(v) = tail.strip_prefix("<string>") { if let Some(ve) = v.find("</string>") { map.insert(key, unescape(&v[..ve])); } }
        else if let Some(v) = tail.strip_prefix("<integer>") { if let Some(ve) = v.find("</integer>") { map.insert(key, v[..ve].to_string()); } }
        rest = tail;
    }
    map
}

/// Cyberduck / Mountain Duck bookmarks (*.duckbookmark property lists).
pub fn cyberduck() -> Vec<Candidate> {
    let dirs = [home().join("Library/Group Containers/G69SCX94XU.duck/Library/Application Support/duck/Bookmarks"), home().join("Library/Application Support/Cyberduck/Bookmarks"), dirs::config_dir().unwrap_or_default().join("Cyberduck/Bookmarks")];
    let mut out = vec![];
    for dir in dirs {
        for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.path().extension().is_none_or(|x| x != "duckbookmark") { continue; }
            let Ok(xml) = std::fs::read_to_string(e.path()) else { continue };
            let m = plist_dict(&xml);
            let protocol = match m.get("Protocol").map(String::as_str) { Some("sftp") => "sftp", Some("ftps") => "ftps", Some("ftp") => "ftp", _ => continue };
            let host = m.get("Hostname").cloned().unwrap_or_default();
            let mut d = draft(m.get("Nickname").unwrap_or(&host), protocol, &host, m.get("Port").map(String::as_str).unwrap_or(""), m.get("Username").map(String::as_str).unwrap_or(""), m.get("Path").map(String::as_str).unwrap_or(""));
            d.private_key_path = m.get("Private Key File").cloned().unwrap_or_default();
            out.push(Candidate { source: "Cyberduck", group: String::new(), draft: d, extra: Extra::default(), password: None });
        }
    }
    out
}

/// WinSCP sessions (WinSCP.ini). Passwords are encrypted by WinSCP and are not imported.
pub fn winscp() -> Vec<Candidate> {
    let paths = [dirs::config_dir().unwrap_or_default().join("WinSCP.ini"), home().join("AppData/Roaming/WinSCP.ini")];
    let Some(ini) = paths.iter().find_map(|p| std::fs::read_to_string(p).ok()) else { return vec![] };
    let mut out = vec![];
    for section in ini.split("\n[").skip(1) {
        let (head, body) = section.split_once(']').unwrap_or((section, ""));
        let Some(name) = head.strip_prefix("Sessions\\") else { continue };
        let get = |k: &str| body.lines().find_map(|l| l.trim().strip_prefix(&format!("{k}=")).map(|v| v.trim().to_string())).unwrap_or_default();
        let name = name.replace("%20", " ");
        let (group, name) = name.rsplit_once('/').map(|(g, n)| (g.to_string(), n.to_string())).unwrap_or((String::new(), name));
        let protocol = match get("FSProtocol").as_str() { "5" => match get("Ftps").as_str() { "1" => "ftps-implicit", "2" | "3" => "ftps", _ => "ftp" }, _ => "sftp" };
        let host = get("HostName");
        if host.is_empty() { continue; }
        out.push(Candidate { source: "WinSCP", group, draft: draft(&name, protocol, &host, &get("PortNumber"), &get("UserName"), &get("RemoteDirectory")), extra: Extra::default(), password: None });
    }
    out
}

/// SSH hosts from ~/.ssh/config, as SFTP connections.
pub fn ssh_config() -> Vec<Candidate> {
    let Ok(raw) = std::fs::read_to_string(home().join(".ssh/config")) else { return vec![] };
    let mut out = vec![];
    let mut cur: Option<(String, std::collections::HashMap<String, String>)> = None;
    let flush = |cur: &mut Option<(String, std::collections::HashMap<String, String>)>, out: &mut Vec<Candidate>| {
        if let Some((alias, m)) = cur.take() {
            let host = m.get("hostname").cloned().unwrap_or_else(|| alias.clone());
            let mut d = draft(&alias, "sftp", &host, m.get("port").map(String::as_str).unwrap_or(""), m.get("user").map(String::as_str).unwrap_or(""), "");
            d.private_key_path = m.get("identityfile").cloned().unwrap_or_default();
            out.push(Candidate { source: "SSH config", group: String::new(), draft: d, extra: Extra::default(), password: None });
        }
    };
    for line in raw.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let (k, v) = line.split_once(|c: char| c.is_whitespace() || c == '=').map(|(k, v)| (k.to_lowercase(), v.trim().trim_matches('"').to_string())).unwrap_or_default();
        if k == "host" || k == "match" {
            flush(&mut cur, &mut out);
            if k == "host" && !v.contains(['*', '?', '!']) { cur = Some((v.split_whitespace().next().unwrap_or_default().to_string(), Default::default())); }
        } else if let Some((_, m)) = cur.as_mut() { m.entry(k).or_insert(v); }
    }
    flush(&mut cur, &mut out);
    out
}

/// Transmit 5 (Panic): an NSKeyedArchiver store of favorites. Passwords live in the Keychain and are not read.
pub fn transmit() -> Vec<Candidate> {
    use plist::Value;
    let path = home().join("Library/Application Support/Transmit/Connections.transmitstore");
    let Ok(root) = Value::from_file(&path) else { return vec![] };
    let Some(objects) = root.as_dictionary().and_then(|d| d.get("$objects")).and_then(|o| o.as_array()) else { return vec![] };
    fn resolve<'a>(objects: &'a [Value], v: Option<&'a Value>) -> Option<&'a Value> { match v? { Value::Uid(u) => objects.get(u.get() as usize), other => Some(other) } }
    let text = |v: Option<&Value>| -> String { resolve(objects, v).and_then(|x| x.as_string()).filter(|s| *s != "$null").unwrap_or_default().to_string() };
    let mut out = vec![];
    for obj in objects {
        let Some(d) = obj.as_dictionary() else { continue };
        if !d.contains_key("address") { continue; }
        let host = text(d.get("address"));
        if host.is_empty() { continue; }
        // Protocol is a four-character code, e.g. "FTP ", "SFTP", "FTPS".
        let code = d.get("protocol").and_then(|v| v.as_unsigned_integer()).unwrap_or(0) as u32;
        let four: String = code.to_be_bytes().iter().map(|b| *b as char).collect::<String>().trim().to_uppercase();
        let protocol = match four.as_str() { "SFTP" => "sftp", "FTPS" => "ftps", "FTPI" | "FTSI" => "ftps-implicit", "FTP" => "ftp", _ => continue };
        let port = d.get("port").and_then(|v| v.as_unsigned_integer()).filter(|p| *p > 0).map(|p| p.to_string()).unwrap_or_default();
        let group = resolve(objects, d.get("parent")).and_then(|p| p.as_dictionary()).map(|p| text(p.get("name"))).unwrap_or_default();
        let name = text(d.get("name"));
        out.push(Candidate { source: "Transmit", group, draft: draft(if name.is_empty() { &host } else { &name }, protocol, &host, &port, &text(d.get("username")), &text(d.get("remotePath"))), extra: Extra::default(), password: None });
    }
    out
}

/// Every candidate from every supported client found on this computer.
pub fn scan() -> Vec<Candidate> {
    let mut all = transmit();
    all.extend(filezilla());
    all.extend(forklift());
    all.extend(cyberduck());
    all.extend(winscp());
    all.extend(ssh_config());
    all
}

#[allow(dead_code)]
fn _p(_: &Path) {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_filezilla_paths_and_base64() {
        assert_eq!(filezilla_path("1 0 3 var 3 www"), "/var/www");
        assert_eq!(filezilla_path("1 0 11 public_html"), "/public_html");
        assert_eq!(b64("c2VjcmV0").as_deref(), Some("secret"));
        let xml = "<Server><Host>h.example</Host><Port>22</Port><Protocol>1</Protocol><User>u</User><Pass encoding=\"base64\">cHc=</Pass><Name>Site &amp; Co</Name></Server>";
        assert_eq!(tag(xml, "Name").as_deref(), Some("Site & Co"));
        assert_eq!(tag(xml, "Protocol").as_deref(), Some("1"));
    }
}
