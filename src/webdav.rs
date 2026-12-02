//! WebDAV file access (Nextcloud, ownCloud, Apache mod_dav, NAS boxes…) over plain HTTP calls:
//! PROPFIND to list, GET / PUT to transfer, MKCOL, MOVE and DELETE. Basic authentication, TLS through
//! rustls with the system's web roots. Blocking; callers run it off the async workers.
use crate::config::{Connection, Protocol};
use crate::remote::Entry;
use crate::transfer::Control;
use anyhow::{Context as _, Result, bail};
use std::io::{Read, Write};
use std::sync::atomic::Ordering;
use std::time::{Duration, SystemTime};

pub struct Dav { agent: ureq::Agent, base: String, auth: Option<String> }

/// The server asked for credentials that were missing or wrong.
#[derive(Debug)]
pub struct Unauthorized;
impl std::fmt::Display for Unauthorized { fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result { f.write_str("The server refused the user name or password.") } }
impl std::error::Error for Unauthorized {}

const PROPFIND_BODY: &str = r#"<?xml version="1.0" encoding="utf-8"?><d:propfind xmlns:d="DAV:"><d:prop><d:resourcetype/><d:getcontentlength/><d:getlastmodified/></d:prop></d:propfind>"#;

impl Dav {
    /// Connects and checks the remote path answers; returns the client and the folder to start in.
    pub fn connect(c: &Connection, password: &str) -> Result<(Dav, String)> {
        let scheme = if c.protocol == Protocol::WebDavs { "https" } else { "http" };
        let default = if c.protocol == Protocol::WebDavs { 443 } else { 80 };
        let host = c.host.trim().trim_start_matches("https://").trim_start_matches("http://").trim_end_matches('/');
        let base = if c.port == default || c.port == 0 { format!("{scheme}://{host}") } else { format!("{scheme}://{host}:{}", c.port) };
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_connect(Some(Duration::from_secs(20)))
            .timeout_global(Some(Duration::from_secs(600)))
            .http_status_as_error(false)
            .allow_non_standard_methods(true)
            .build()
            .into();
        let auth = (!c.username.is_empty()).then(|| format!("Basic {}", base64(&format!("{}:{password}", c.username))));
        let dav = Dav { agent, base, auth };
        let home = if c.remote_path.trim().is_empty() { "/".to_string() } else { c.remote_path.trim().to_string() };
        dav.propfind(&home, 0)?;
        Ok((dav, home))
    }

    fn url(&self, path: &str) -> String {
        let encoded: Vec<String> = path.split('/').map(encode).collect();
        let p = encoded.join("/");
        format!("{}{}{}", self.base, if p.starts_with('/') { "" } else { "/" }, p)
    }

    fn request(&self, method: &str, path: &str) -> ureq::http::request::Builder {
        let mut b = ureq::http::Request::builder().method(method).uri(self.url(path));
        if let Some(a) = &self.auth { b = b.header("Authorization", a); }
        b
    }

    fn check(status: u16, what: &str) -> Result<()> {
        match status {
            200..=299 => Ok(()),
            401 | 403 => Err(Unauthorized.into()),
            404 => bail!("{what}: not found on the server"),
            405 => bail!("{what}: the server does not allow this here"),
            s => bail!("{what}: the server answered {s}"),
        }
    }

    fn propfind(&self, path: &str, depth: u8) -> Result<String> {
        let req = self.request("PROPFIND", path).header("Depth", depth.to_string()).header("Content-Type", "application/xml; charset=utf-8")
            .body(PROPFIND_BODY).context("Invalid WebDAV request")?;
        let mut res = self.agent.run(req).with_context(|| format!("Could not reach {}", self.base))?;
        Self::check(res.status().as_u16(), path)?;
        Ok(res.body_mut().read_to_string()?)
    }

    pub fn list(&self, dir: &str) -> Result<Vec<Entry>> {
        let dir_path = if dir.ends_with('/') { dir.to_string() } else { format!("{dir}/") };
        let xml = self.propfind(&dir_path, 1)?;
        let own = decode(&dir_path).trim_end_matches('/').to_string();
        Ok(parse_multistatus(&xml).into_iter().filter_map(|(href, is_dir, size, modified)| {
            // href may be a full URL or an absolute path; compare paths without the trailing slash.
            let path = href.split_once("://").map(|(_, rest)| rest.find('/').map(|i| rest[i..].to_string()).unwrap_or_default()).unwrap_or(href);
            let path = decode(&path).trim_end_matches('/').to_string();
            if path == own || path.is_empty() { return None; }
            let name = path.rsplit('/').next()?.to_string();
            Some(Entry { path: crate::remote::join(dir, &name), name, is_dir, is_symlink: false, size, modified })
        }).collect())
    }

    pub fn get(&self, path: &str, out: &mut impl Write, control: &Control) -> Result<u64> {
        let req = self.request("GET", path).body(()).context("Invalid request")?;
        let mut res = self.agent.run(req).with_context(|| format!("Could not reach {}", self.base))?;
        Self::check(res.status().as_u16(), path)?;
        let mut reader = res.body_mut().as_reader();
        crate::transfer::copy_blocking(&mut reader, out, control)
    }

    pub fn put(&self, path: &str, file: std::fs::File, control: std::sync::Arc<Control>) -> Result<u64> {
        let reader = Progress { inner: file, control: control.clone(), total: 0 };
        let req = self.request("PUT", path).body(ureq::SendBody::from_owned_reader(reader)).context("Invalid request")?;
        let res = self.agent.run(req).with_context(|| format!("Could not reach {}", self.base))?;
        Self::check(res.status().as_u16(), path)?;
        control.checkpoint_blocking()?;
        Ok(control.transferred())
    }

    pub fn mkcol(&self, path: &str) -> Result<()> {
        let req = self.request("MKCOL", path).body(()).context("Invalid request")?;
        let status = self.agent.run(req)?.status().as_u16();
        // 405: already exists.
        if status == 405 { return Ok(()); }
        Self::check(status, path)
    }

    pub fn delete(&self, path: &str) -> Result<()> {
        let req = self.request("DELETE", path).body(()).context("Invalid request")?;
        Self::check(self.agent.run(req)?.status().as_u16(), path)
    }

    pub fn rename(&self, from: &str, to: &str) -> Result<()> {
        let req = self.request("MOVE", from).header("Destination", self.url(to)).header("Overwrite", "T").body(()).context("Invalid request")?;
        Self::check(self.agent.run(req)?.status().as_u16(), from)
    }
}

/// Counts bytes as the upload reads them and stops it on cancel.
struct Progress { inner: std::fs::File, control: std::sync::Arc<Control>, total: u64 }
impl Read for Progress {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.control.checkpoint_blocking().map_err(|e| std::io::Error::new(std::io::ErrorKind::Interrupted, e.to_string()))?;
        let n = self.inner.read(buf)?;
        self.total += n as u64;
        self.control.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

/// (href, is folder, size, modified) for each `response` in a PROPFIND answer, whatever the namespace prefix.
fn parse_multistatus(xml: &str) -> Vec<(String, bool, u64, Option<SystemTime>)> {
    let mut out = vec![];
    let lower = xml.to_lowercase();
    let mut pos = 0;
    while let Some(start) = find_tag(&lower, "response", pos) {
        let end = find_close(&lower, "response", start).unwrap_or(lower.len());
        let block = &xml[start..end];
        let block_l = &lower[start..end];
        let href = tag_text(block, block_l, "href").map(|h| h.trim().to_string()).unwrap_or_default();
        let is_dir = block_l.contains("collection");
        let size = tag_text(block, block_l, "getcontentlength").and_then(|s| s.trim().parse().ok()).unwrap_or(0);
        let modified = tag_text(block, block_l, "getlastmodified").and_then(|s| httpdate(s.trim()));
        if !href.is_empty() { out.push((href, is_dir, size, modified)); }
        pos = end.max(start + 1);
    }
    out
}

/// Start of `<x:name` or `<name` (followed by `>`, space or `/`) at or after `from`.
fn find_tag(lower: &str, name: &str, from: usize) -> Option<usize> {
    let mut i = from;
    while let Some(off) = lower[i..].find('<') {
        let at = i + off;
        let rest = &lower[at + 1..];
        if !rest.starts_with('/') {
            let tag: String = rest.chars().take_while(|c| !matches!(c, '>' | ' ' | '/' | '\n' | '\t' | '\r')).collect();
            if tag == name || tag.ends_with(&format!(":{name}")) { return Some(at); }
        }
        i = at + 1;
    }
    None
}

fn find_close(lower: &str, name: &str, from: usize) -> Option<usize> {
    let mut i = from;
    while let Some(off) = lower[i..].find("</") {
        let at = i + off;
        let tag: String = lower[at + 2..].chars().take_while(|c| *c != '>').collect();
        if tag == name || tag.ends_with(&format!(":{name}")) { return Some(at + 2 + tag.len() + 1); }
        i = at + 2;
    }
    None
}

fn tag_text<'a>(block: &'a str, lower: &str, name: &str) -> Option<&'a str> {
    let start = find_tag(lower, name, 0)?;
    let open_end = start + lower[start..].find('>')? + 1;
    if lower[start..open_end].ends_with("/>") { return Some(""); }
    let close = lower[open_end..].find("</")? + open_end;
    Some(&block[open_end..close])
}

/// RFC 1123 dates ("Tue, 03 Nov 2026 10:15:00 GMT").
fn httpdate(s: &str) -> Option<SystemTime> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    if parts.len() < 5 { return None; }
    let day: u64 = parts[1].parse().ok()?;
    let month = ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| parts[2].to_lowercase().starts_with(m))? as u64 + 1;
    let year: i64 = parts[3].parse().ok()?;
    let hms: Vec<u64> = parts[4].split(':').filter_map(|x| x.parse().ok()).collect();
    if hms.len() != 3 { return None; }
    // Days from 1970-01-01 (civil calendar).
    let (y, m) = if month <= 2 { (year - 1, month + 9) } else { (year, month - 3) };
    let era = y.div_euclid(400);
    let yoe = (y - era * 400) as u64;
    let doy = (153 * m + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe as i64 - 719468;
    let secs = days * 86400 + (hms[0] * 3600 + hms[1] * 60 + hms[2]) as i64;
    (secs >= 0).then(|| SystemTime::UNIX_EPOCH + Duration::from_secs(secs as u64))
}

fn encode(segment: &str) -> String {
    segment.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~!$&'()*+,;=:@".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) { out.push(v); i += 3; continue; }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn base64(s: &str) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let b = s.as_bytes();
    let mut out = String::new();
    for chunk in b.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        out.push(T[(n >> 18) as usize & 63] as char);
        out.push(T[(n >> 12) as usize & 63] as char);
        out.push(if chunk.len() > 1 { T[(n >> 6) as usize & 63] as char } else { '=' });
        out.push(if chunk.len() > 2 { T[n as usize & 63] as char } else { '=' });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_propfind_with_any_prefix() {
        let xml = r#"<?xml version="1.0"?><d:multistatus xmlns:d="DAV:">
<d:response><d:href>/dav/site/</d:href><d:propstat><d:prop><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response>
<d:response><d:href>/dav/site/My%20File.txt</d:href><d:propstat><d:prop><d:resourcetype/><d:getcontentlength>42</d:getcontentlength><d:getlastmodified>Tue, 03 Nov 2026 10:15:00 GMT</d:getlastmodified></d:prop></d:propstat></d:response>
<D:response xmlns:D="DAV:"><D:href>https://h.example/dav/site/img/</D:href><D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat></D:response>
</d:multistatus>"#;
        let r = parse_multistatus(xml);
        assert_eq!(r.len(), 3);
        assert!(r[0].1);
        assert_eq!((r[1].0.as_str(), r[1].1, r[1].2), ("/dav/site/My%20File.txt", false, 42));
        assert!(r[1].3.is_some());
        assert!(r[2].1);
        assert_eq!(decode("/a/My%20File.txt"), "/a/My File.txt");
        assert_eq!(encode("My File.txt"), "My%20File.txt");
    }

    #[test]
    fn basic_auth_and_dates() {
        assert_eq!(base64("user:pass"), "dXNlcjpwYXNz");
        assert_eq!(base64("ab"), "YWI=");
        let t = httpdate("Thu, 01 Jan 1970 00:01:00 GMT").unwrap();
        assert_eq!(t, SystemTime::UNIX_EPOCH + Duration::from_secs(60));
    }
}
