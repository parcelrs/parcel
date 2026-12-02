//! Remote file systems: SFTP (russh + russh-sftp) and FTP / FTPS (suppaftp + rustls), on a shared tokio runtime.
use crate::config::{Connection, Protocol};
use anyhow::{Context as _, Result, anyhow, bail};
use russh::client;
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, load_secret_key};
use russh_sftp::client::{RawSftpSession, SftpSession};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, SystemTime};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

static RT: LazyLock<tokio::runtime::Runtime> = LazyLock::new(|| {
    tokio::runtime::Builder::new_multi_thread().worker_threads(2).thread_name("parcel-net").enable_all().build().expect("tokio runtime")
});

/// Runs a future on the network runtime; the returned future can be awaited from any executor.
pub fn run<T: Send + 'static>(f: impl Future<Output = Result<T>> + Send + 'static) -> impl Future<Output = Result<T>> {
    let handle = RT.spawn(f);
    async move { handle.await.map_err(|e| anyhow!("task failed: {e}"))? }
}

#[derive(Clone, Debug)]
pub struct Entry { pub name: String, pub path: String, pub is_dir: bool, pub is_symlink: bool, pub size: u64, pub modified: Option<SystemTime> }

/// Why a connection did not complete and what the UI should ask for.
#[derive(Debug, Clone)]
pub enum ConnectError {
    UnknownHostKey { host: String, fingerprint: String },
    #[allow(dead_code)] // the two fingerprints are kept for the message the dialog may show
    ChangedHostKey { host: String, expected: String, fingerprint: String },
    NeedPassword,
    NeedPassphrase,
    Failed(String),
}

impl std::fmt::Display for ConnectError {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        match self {
            Self::UnknownHostKey { host, .. } => write!(f, "Unknown host key for {host}"),
            Self::ChangedHostKey { host, .. } => write!(f, "The host key for {host} has changed. Connection refused."),
            Self::NeedPassword => write!(f, "Password required"),
            Self::NeedPassphrase => write!(f, "Key passphrase required"),
            Self::Failed(e) => write!(f, "{e}"),
        }
    }
}

#[derive(Clone, Default)]
pub struct Credentials { pub password: Option<String>, pub passphrase: Option<String> }

pub fn host_id(c: &Connection) -> String { format!("{}:{}", c.host, c.port) }

pub fn expand_home(p: &str) -> PathBuf {
    if let Some(rest) = p.strip_prefix("~/") { dirs::home_dir().unwrap_or_default().join(rest) } else { PathBuf::from(p) }
}

pub fn join(dir: &str, name: &str) -> String {
    if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") }
}

pub fn parent(path: &str) -> String {
    let t = path.trim_end_matches('/');
    match t.rfind('/') { Some(0) => "/".into(), Some(i) => t[..i].into(), None => ".".into() }
}

// ───────────────────────────── SSH ─────────────────────────────

struct Client { expected: Option<String>, seen: Arc<Mutex<Option<String>>> }

impl client::Handler for Client {
    type Error = russh::Error;
    async fn check_server_key(&mut self, key: &russh::keys::PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let fp = key.public_key().fingerprint(HashAlg::Sha256).to_string();
        *self.seen.lock().unwrap() = Some(fp.clone());
        Ok(self.expected.as_deref() == Some(fp.as_str()))
    }
}

enum Ftp { Plain(suppaftp::FtpStream), Tls(suppaftp::RustlsFtpStream) }

macro_rules! ftp {
    ($f:expr, $s:ident => $body:expr) => { match $f { Ftp::Plain($s) => $body, Ftp::Tls($s) => $body } };
}

enum Inner {
    Sftp { handle: client::Handle<Client>, sftp: SftpSession, raw: Option<RawSftpSession>, os: Option<String> },
    Ftp(Arc<Mutex<Ftp>>),
    WebDav(Arc<crate::webdav::Dav>),
}

/// A live connection. Clone freely; operations are serialized per connection.
#[derive(Clone)]
pub struct Session { inner: Arc<tokio::sync::Mutex<Inner>>, pub home: String }

pub async fn connect(mut c: Connection, creds: Credentials, trusted: Option<String>) -> std::result::Result<Session, ConnectError> {
    let fail = |e: anyhow::Error| ConnectError::Failed(format!("{e:#}"));
    // Credential store access may block or ask the OS to unlock; keep it off network workers.
    let saved = c.clone();
    let need_password = creds.password.is_none(); let need_passphrase = creds.passphrase.is_none();
    let (password, passphrase) = tokio::task::spawn_blocking(move || -> Result<_> {
        Ok((if need_password { saved.saved_password()? } else { None }, if need_passphrase { saved.saved_passphrase()? } else { None }))
    }).await.map_err(|e| fail(e.into()))?.map_err(fail)?;
    c.password = password; c.passphrase = passphrase;
    match c.protocol {
        Protocol::Sftp | Protocol::Ssh => tokio::time::timeout(Duration::from_secs(45), connect_sftp(c, creds, trusted)).await.map_err(|_| ConnectError::Failed("The SSH connection timed out.".into()))?,
        Protocol::WebDav | Protocol::WebDavs => {
            let pw = creds.password.clone().or(c.password.clone()).unwrap_or_default();
            if pw.is_empty() && !c.username.is_empty() { return Err(ConnectError::NeedPassword); }
            let result = tokio::task::spawn_blocking(move || crate::webdav::Dav::connect(&c, &pw)).await.map_err(|e| fail(e.into()))?;
            match result {
                Ok((dav, home)) => Ok(Session { inner: Arc::new(tokio::sync::Mutex::new(Inner::WebDav(Arc::new(dav)))), home }),
                Err(e) if e.is::<crate::webdav::Unauthorized>() => Err(ConnectError::NeedPassword),
                Err(e) => Err(fail(e)),
            }
        }
        _ => {
            let pw = creds.password.clone().or(c.password.clone()).unwrap_or_default();
            if pw.is_empty() && !c.username.is_empty() && c.username != "anonymous" { return Err(ConnectError::NeedPassword); }
            tokio::task::spawn_blocking(move || connect_ftp(&c, &pw)).await.map_err(|e| fail(e.into()))?.map_err(fail)
        }
    }
}

async fn connect_sftp(c: Connection, creds: Credentials, trusted: Option<String>) -> std::result::Result<Session, ConnectError> {
    let fail = |e: &dyn std::fmt::Display| ConnectError::Failed(e.to_string());
    let config = Arc::new(client::Config { inactivity_timeout: Some(Duration::from_secs(900)), keepalive_interval: Some(Duration::from_secs(30)), ..Default::default() });
    let seen = Arc::new(Mutex::new(None));
    let handler = Client { expected: trusted.clone(), seen: seen.clone() };
    let connecting = tokio::time::timeout(Duration::from_secs(20), client::connect(config, (c.host.as_str(), c.port), handler)).await;
    let mut handle = match connecting {
        Err(_) => return Err(ConnectError::Failed(format!("Timed out connecting to {}:{}", c.host, c.port))),
        Ok(Ok(h)) => h,
        Ok(Err(e)) => {
            if let Some(fp) = seen.lock().unwrap().clone() {
                return Err(match trusted {
                    Some(expected) if expected != fp => ConnectError::ChangedHostKey { host: host_id(&c), expected, fingerprint: fp },
                    None => ConnectError::UnknownHostKey { host: host_id(&c), fingerprint: fp },
                    _ => fail(&e),
                });
            }
            return Err(fail(&e));
        }
    };
    let user = c.username.clone();
    let mut ok = false;
    if let Some(key_path) = &c.private_key_path {
        let passphrase = creds.passphrase.clone().or(c.passphrase.clone());
        let key = match load_secret_key(expand_home(key_path), passphrase.as_deref()) {
            Ok(k) => k,
            Err(e) if passphrase.is_none() && e.to_string().to_lowercase().contains("encrypt") => return Err(ConnectError::NeedPassphrase),
            Err(e) => return Err(ConnectError::Failed(format!("Could not read private key: {e}"))),
        };
        let hash = handle.best_supported_rsa_hash().await.map_err(|e| fail(&e))?.flatten();
        ok = handle.authenticate_publickey(&user, PrivateKeyWithHashAlg::new(Arc::new(key), hash)).await.map_err(|e| fail(&e))?.success();
    }
    #[cfg(unix)]
    if !ok && (c.agent || (c.private_key_path.is_none() && c.password.is_none() && creds.password.is_none())) {
        if let Ok(mut agent) = russh::keys::agent::client::AgentClient::connect_env().await {
            if let Ok(ids) = agent.request_identities().await {
                for id in ids {
                    if let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = id {
                        let hash = handle.best_supported_rsa_hash().await.ok().flatten().flatten();
                        if let Ok(r) = handle.authenticate_publickey_with(&user, key, hash, &mut agent).await { if r.success() { ok = true; break; } }
                    }
                }
            }
        }
    }
    if !ok {
        match creds.password.clone().or(c.password.clone()) {
            Some(pw) => {
                ok = handle.authenticate_password(&user, pw).await.map_err(|e| fail(&e))?.success();
                if !ok { return Err(ConnectError::Failed("Authentication failed. Check the username and password.".into())); }
            }
            None => return Err(ConnectError::NeedPassword),
        }
    }
    let open = async {
        let ch = handle.channel_open_session().await?;
        ch.request_subsystem(true, "sftp").await?;
        let sftp = SftpSession::new(ch.into_stream()).await?;
        // A second channel for the posix-rename extension (atomic overwrite).
        let raw = async {
            let ch = handle.channel_open_session().await.ok()?;
            ch.request_subsystem(true, "sftp").await.ok()?;
            let raw = RawSftpSession::new(ch.into_stream());
            let v = raw.init().await.ok()?;
            v.extensions.contains_key("posix-rename@openssh.com").then_some(raw)
        }.await;
        let home = sftp.canonicalize(".").await.unwrap_or_else(|_| "/".into());
        anyhow::Ok((sftp, raw, home))
    };
    let (sftp, raw, home) = open.await.map_err(|e| ConnectError::Failed(format!("SFTP is not available: {e:#}")))?;
    Ok(Session { inner: Arc::new(tokio::sync::Mutex::new(Inner::Sftp { handle, sftp, raw, os: None })), home })
}

fn tls_config() -> Arc<rustls::ClientConfig> {
    let roots = rustls::RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
    Arc::new(rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions().expect("tls versions")
        .with_root_certificates(roots).with_no_client_auth())
}

fn connect_ftp(c: &Connection, password: &str) -> Result<Session> {
    use std::net::ToSocketAddrs as _;
    let addr = (c.host.as_str(), c.port).to_socket_addrs()?.next().context("The FTP host could not be resolved")?;
    let user = if c.username.is_empty() { "anonymous" } else { c.username.as_str() };
    let mut ftp = match c.protocol {
        Protocol::Ftp => Ftp::Plain(suppaftp::FtpStream::connect_timeout(addr, Duration::from_secs(20))?),
        Protocol::Ftps => Ftp::Tls(suppaftp::RustlsFtpStream::connect_timeout(addr, Duration::from_secs(20))?.into_secure(suppaftp::RustlsConnector::from(tls_config()), &c.host)?),
        Protocol::FtpsImplicit => Ftp::Tls(suppaftp::RustlsFtpStream::connect_secure_implicit(addr, suppaftp::RustlsConnector::from(tls_config()), &c.host)?),
        Protocol::Sftp | Protocol::Ssh | Protocol::WebDav | Protocol::WebDavs => unreachable!(),
    };
    ftp!(&mut ftp, s => {
        s.get_ref().set_read_timeout(Some(Duration::from_secs(30)))?;
        s.get_ref().set_write_timeout(Some(Duration::from_secs(30)))?;
        s.login(user, password).context("Login failed")?;
        s.transfer_type(suppaftp::types::FileType::Binary)?;
    });
    let home = ftp!(&mut ftp, s => s.pwd()).unwrap_or_else(|_| "/".into());
    Ok(Session { inner: Arc::new(tokio::sync::Mutex::new(Inner::Ftp(Arc::new(Mutex::new(ftp))))), home })
}

fn ftp_entries(lines: Vec<String>, dir: &str) -> Vec<Entry> {
    lines.iter().filter_map(|l| {
        #[allow(deprecated)] // the LIST parsers are the stable ones in suppaftp 12 (the `deprecated` feature is on on purpose)
        let f = suppaftp::list::File::from_posix_line(l).or_else(|_| suppaftp::list::File::from_dos_line(l)).ok()?;
        let name = f.name().to_string();
        (name != "." && name != "..").then(|| Entry { path: join(dir, &name), is_dir: f.is_directory(), is_symlink: f.is_symlink(), size: f.size() as u64, modified: Some(f.modified()), name })
    }).collect()
}

async fn blocking<T: Send + 'static>(ftp: Arc<Mutex<Ftp>>, f: impl FnOnce(&mut Ftp) -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(move || f(&mut ftp.lock().unwrap())).await?
}

fn ssh_string(out: &mut Vec<u8>, s: &str) { out.extend_from_slice(&(s.len() as u32).to_be_bytes()); out.extend_from_slice(s.as_bytes()); }

impl Session {
    pub async fn list(&self, dir: String) -> Result<Vec<Entry>> {
        let inner = self.inner.lock().await;
        let mut entries = match &*inner {
            Inner::Sftp { sftp, .. } => sftp.read_dir(dir.clone()).await?.filter_map(|e| {
                let name = e.file_name();
                if name == "." || name == ".." { return None; }
                let m = e.metadata();
                Some(Entry { path: join(&dir, &name), is_dir: m.is_dir(), is_symlink: m.is_symlink(), size: m.size.unwrap_or(0), modified: m.mtime.map(|t| SystemTime::UNIX_EPOCH + Duration::from_secs(t as u64)), name })
            }).collect(),
            Inner::Ftp(ftp) => { let d = dir.clone(); blocking(ftp.clone(), move |f| Ok(ftp_entries(ftp!(f, s => s.list(Some(&d)))?, &d))).await? }
            Inner::WebDav(dav) => { let (dav, d) = (dav.clone(), dir.clone()); tokio::task::spawn_blocking(move || dav.list(&d)).await?? }
        };
        entries.sort_by_cached_key(|e| (!e.is_dir, e.name.to_lowercase()));
        Ok(entries)
    }

    /// Size of a remote file, or None when it does not exist.
    pub async fn stat(&self, path: String) -> Result<Option<Entry>> {
        let dir = parent(&path);
        let name = path.rsplit('/').next().unwrap_or_default().to_string();
        match self.list(dir).await { Ok(entries) => Ok(entries.into_iter().find(|e| e.name == name)), Err(_) => Ok(None) }
    }

    async fn mkdirs(&self, dir: &str) -> Result<()> {
        let inner = self.inner.lock().await;
        let mut cur = String::new();
        for part in dir.split('/').filter(|p| !p.is_empty()) {
            cur = if dir.starts_with('/') || !cur.is_empty() { format!("{cur}/{part}") } else { part.to_string() };
            match &*inner {
                Inner::Sftp { sftp, .. } => { if !sftp.try_exists(cur.clone()).await.unwrap_or(false) { sftp.create_dir(cur.clone()).await.with_context(|| format!("Could not create {cur}"))?; } }
                Inner::Ftp(ftp) => { let c = cur.clone(); let _ = blocking(ftp.clone(), move |f| Ok(ftp!(f, s => s.mkdir(&c)).ok())).await; }
                Inner::WebDav(dav) => { let (dav, c) = (dav.clone(), cur.clone()); tokio::task::spawn_blocking(move || dav.mkcol(&c)).await??; }
            }
        }
        Ok(())
    }

    /// Upload into a private temporary name; cancellation never replaces the destination.
    pub async fn upload(&self, local: PathBuf, remote: String) -> Result<u64> {
        self.upload_controlled(local, remote, Arc::new(crate::transfer::Control::default())).await
    }

    pub async fn upload_controlled(&self, local: PathBuf, remote: String, control: Arc<crate::transfer::Control>) -> Result<u64> {
        control.checkpoint().await?;
        self.mkdirs(&parent(&remote)).await?;
        let tmp = format!("{}.parcel-{}", remote, uuid::Uuid::new_v4().simple());
        let inner = self.inner.lock().await;
        match &*inner {
            Inner::Sftp { sftp, raw, .. } => {
                let result: Result<u64> = async {
                    let mut src = tokio::fs::File::open(&local).await?;
                    let mut dst = sftp.create(tmp.clone()).await?;
                    let n = crate::transfer::copy_async(&mut src, &mut dst, &control).await?;
                    dst.shutdown().await?; drop(dst);
                    control.checkpoint().await?;
                    match raw {
                        Some(raw) => { let mut data = vec![]; ssh_string(&mut data, &tmp); ssh_string(&mut data, &remote); raw.extended("posix-rename@openssh.com", data).await?; }
                        None => sftp.rename(tmp.clone(), remote.clone()).await.context("The server may not support atomic overwrite")?,
                    }
                    Ok(n)
                }.await;
                if result.is_err() { let _ = sftp.remove_file(tmp).await; }
                result
            }
            Inner::Ftp(ftp) => {
                blocking(ftp.clone(), move |f| {
                    let result: Result<u64> = (|| { ftp!(f, s => {
                        let mut file = std::fs::File::open(&local)?;
                        let mut stream = s.put_with_stream(&tmp)?;
                        stream.get_ref().get_ref().set_write_timeout(Some(Duration::from_secs(5)))?;
                        let result = crate::transfer::copy_blocking(&mut file, &mut stream, &control);
                        let finished = stream.finish();
                        let n = result?; finished?; control.checkpoint_blocking()?;
                        s.rename(&tmp, &remote)?;
                        Ok(n)
                    }) })();
                    if result.is_err() { let _ = ftp!(f, s => s.rm(&tmp)); }
                    result
                }).await
            }
            Inner::WebDav(dav) => {
                let dav = dav.clone();
                tokio::task::spawn_blocking(move || {
                    let file = std::fs::File::open(&local)?;
                    let result = dav.put(&tmp, file, control.clone()).and_then(|n| { control.checkpoint_blocking()?; dav.rename(&tmp, &remote)?; Ok(n) });
                    if result.is_err() { let _ = dav.delete(&tmp); }
                    result
                }).await?
            }
        }
    }

    pub async fn download(&self, remote: String, local: PathBuf) -> Result<u64> {
        self.download_controlled(remote, local, Arc::new(crate::transfer::Control::default())).await
    }

    /// Pausing keeps the streams at their current byte position; resume continues from there.
    pub async fn download_controlled(&self, remote: String, local: PathBuf, control: Arc<crate::transfer::Control>) -> Result<u64> {
        control.checkpoint().await?;
        if let Some(dir) = local.parent() { tokio::fs::create_dir_all(dir).await?; }
        let tmp = local.with_file_name(format!(".{}.parcel-{}", local.file_name().unwrap_or_default().to_string_lossy(), uuid::Uuid::new_v4().simple()));
        let result: Result<u64> = async {
            let inner = self.inner.lock().await;
            let n = match &*inner {
                Inner::Sftp { sftp, .. } => {
                    let mut src = sftp.open(remote.clone()).await?;
                    let mut dst = tokio::fs::File::create(&tmp).await?;
                    let n = crate::transfer::copy_async(&mut src, &mut dst, &control).await?;
                    dst.sync_all().await?;
                    n
                }
                Inner::Ftp(ftp) => {
                    let (r, t, control) = (remote.clone(), tmp.clone(), control.clone());
                    blocking(ftp.clone(), move |f| {
                        ftp!(f, s => {
                            let mut src = s.retr_as_stream(&r)?;
                            src.get_ref().get_ref().set_read_timeout(Some(Duration::from_secs(5)))?;
                            let mut out = std::fs::File::create(&t)?;
                            let result = crate::transfer::copy_blocking(&mut src, &mut out, &control);
                            let finished = src.finish();
                            let n = result?; finished?; out.sync_all()?; Ok(n)
                        })
                    }).await?
                }
                Inner::WebDav(dav) => {
                    let (dav, r, t, control) = (dav.clone(), remote.clone(), tmp.clone(), control.clone());
                    tokio::task::spawn_blocking(move || -> Result<u64> { let mut out = std::fs::File::create(&t)?; let n = dav.get(&r, &mut out, &control)?; out.sync_all()?; Ok(n) }).await??
                }
            };
            control.checkpoint().await?;
            tokio::fs::rename(&tmp, &local).await?;
            Ok(n)
        }.await;
        if result.is_err() { let _ = tokio::fs::remove_file(&tmp).await; }
        result
    }

    pub async fn read_text(&self, remote: String, limit: u64) -> Result<String> {
        let inner = self.inner.lock().await;
        let bytes = match &*inner {
            Inner::Sftp { sftp, .. } => { let mut f = sftp.open(remote).await?; let mut v = vec![]; (&mut f).take(limit.saturating_add(1)).read_to_end(&mut v).await?; v }
            Inner::Ftp(ftp) => blocking(ftp.clone(), move |f| Ok(ftp!(f, s => s.retr(&remote, |r| { let mut v = vec![]; r.take(limit.saturating_add(1)).read_to_end(&mut v).map_err(suppaftp::FtpError::ConnectionError)?; Ok(v) }))?)).await?,
            Inner::WebDav(dav) => {
                let dav = dav.clone();
                tokio::task::spawn_blocking(move || -> Result<Vec<u8>> {
                    let control = crate::transfer::Control::default();
                    let mut v = vec![];
                    // Reads the whole body; refused afterwards when over the limit.
                    dav.get(&remote, &mut v, &control)?;
                    Ok(v)
                }).await??
            }
        };
        if bytes.len() as u64 > limit { bail!("This file is too large to open in the editor."); }
        String::from_utf8(bytes).map_err(|_| anyhow!("This file is not UTF-8 text."))
    }

    pub async fn create_dir(&self, path: String) -> Result<()> {
        let inner = self.inner.lock().await;
        match &*inner {
            Inner::Sftp { sftp, .. } => { sftp.create_dir(path).await?; Ok(()) }
            Inner::Ftp(ftp) => blocking(ftp.clone(), move |f| { ftp!(f, s => s.mkdir(&path))?; Ok(()) }).await,
            Inner::WebDav(dav) => { let dav = dav.clone(); tokio::task::spawn_blocking(move || dav.mkcol(&path)).await? }
        }
    }

    /// Renames within the server. Refuses to replace an existing entry.
    pub async fn rename(&self, from: String, to: String) -> Result<()> {
        if self.stat(to.clone()).await?.is_some() { bail!("{} already exists.", to.rsplit('/').next().unwrap_or(&to)); }
        let inner = self.inner.lock().await;
        match &*inner {
            Inner::Sftp { sftp, .. } => { sftp.rename(from, to).await?; Ok(()) }
            Inner::Ftp(ftp) => blocking(ftp.clone(), move |f| { ftp!(f, s => s.rename(&from, &to))?; Ok(()) }).await,
            Inner::WebDav(dav) => { let dav = dav.clone(); tokio::task::spawn_blocking(move || dav.rename(&from, &to)).await? }
        }
    }

    /// Deletes a file or an empty folder. Folders with content are not removed recursively.
    pub async fn remove(&self, path: String, is_dir: bool) -> Result<()> {
        // WebDAV deletes a folder with everything in it; keep the same rule as SFTP and FTP.
        let webdav = matches!(&*self.inner.lock().await, Inner::WebDav(_));
        if webdav && is_dir && !self.list(path.clone()).await?.is_empty() { bail!("Could not delete the folder. Only empty folders can be deleted."); }
        let inner = self.inner.lock().await;
        match &*inner {
            Inner::Sftp { sftp, .. } => {
                if is_dir { sftp.remove_dir(path).await.map_err(|e| anyhow!("Could not delete the folder ({e}). Only empty folders can be deleted."))?; } else { sftp.remove_file(path).await?; }
                Ok(())
            }
            Inner::Ftp(ftp) => blocking(ftp.clone(), move |f| {
                if is_dir { ftp!(f, s => s.rmdir(&path)).map_err(|e| anyhow!("Could not delete the folder ({e}). Only empty folders can be deleted."))?; } else { ftp!(f, s => s.rm(&path))?; }
                Ok(())
            }).await,
            Inner::WebDav(dav) => { let dav = dav.clone(); tokio::task::spawn_blocking(move || dav.delete(&path)).await? }
        }
    }

    /// Runs a command over SSH and returns its standard output.
    async fn exec(handle: &client::Handle<Client>, cmd: &str) -> Result<String> {
        let mut ch = handle.channel_open_session().await?;
        ch.exec(true, cmd).await?;
        let mut out = vec![];
        while let Some(msg) = tokio::time::timeout(Duration::from_secs(25), ch.wait()).await.map_err(|_| anyhow!("The search took too long."))? {
            match msg { russh::ChannelMsg::Data { data } => out.extend_from_slice(&data), russh::ChannelMsg::Eof | russh::ChannelMsg::Close => break, _ => {} }
            if out.len() > 4 * 1024 * 1024 { break; }
        }
        Ok(String::from_utf8_lossy(&out).into_owned())
    }

    /// Finds files and folders whose name contains `query`, below `dir`. Uses the fastest method the server
    /// offers: `fd` or `find` on Unix-like hosts, PowerShell on Windows, and a bounded crawl for FTP.
    pub async fn search(&self, dir: String, query: String, limit: usize) -> Result<Vec<Entry>> {
        let q = query.trim().to_string();
        if q.is_empty() { return Ok(vec![]); }
        let ftp = matches!(&*self.inner.lock().await, Inner::Ftp(_) | Inner::WebDav(_));
        if ftp { return self.crawl(dir, q.to_lowercase(), limit).await; }
        let mut inner = self.inner.lock().await;
        let Inner::Sftp { handle, os, .. } = &mut *inner else { unreachable!() };
        if os.is_none() {
            let uname = Self::exec(handle, "uname -s 2>/dev/null || echo Windows").await.unwrap_or_default();
            *os = Some(if uname.trim().is_empty() { "Windows".into() } else { uname.trim().to_string() });
        }
        let quote = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let skip = ["node_modules", ".git", "vendor", ".cache"];
        let cmd = if os.as_deref() == Some("Windows") || os.as_deref().is_some_and(|o| o.contains("MINGW") || o.contains("MSYS")) {
            format!("powershell -NoProfile -Command \"Get-ChildItem -LiteralPath '{}' -Recurse -Force -ErrorAction SilentlyContinue -Filter '*{}*' | Select-Object -First {} | ForEach-Object {{ ($(if ($_.PSIsContainer) {{'d'}} else {{'f'}})) + '|' + $_.Length + '|' + $_.FullName }}\"", dir.replace('\'', "''"), q.replace('\'', "''"), limit)
        } else {
            // POSIX find works on Linux, BSD and macOS hosts; fd is used when installed (much faster on big trees).
            let prune = skip.iter().map(|d| format!("-name {d} -prune -o")).collect::<Vec<_>>().join(" ");
            let describe = "while IFS= read -r p; do if [ -d \"$p\" ]; then echo \"d|0|$p\"; else echo \"f|$(wc -c < \"$p\" 2>/dev/null | tr -d ' ')|$p\"; fi; done";
            format!("cd {} 2>/dev/null || exit 1; if command -v fd >/dev/null 2>&1; then fd --hidden --ignore-case --exclude node_modules --exclude .git --max-results {limit} --fixed-strings {} .; else find . {prune} -iname {} -print 2>/dev/null | head -n {limit}; fi | {describe}",
                quote(&dir), quote(&q), quote(&format!("*{q}*")))
        };
        let out = Self::exec(handle, &cmd).await?;
        let base = dir.trim_end_matches('/').to_string();
        Ok(out.lines().filter_map(|line| {
            let line = line.trim();
            if line.is_empty() { return None; }
            let (kind, size, path) = match line.splitn(3, '|').collect::<Vec<_>>()[..] { [k, s, p] => (k.to_string(), s.parse().unwrap_or(0), p.to_string()), _ => ("f".into(), 0, line.to_string()) };
            let rel = path.trim_start_matches("./").to_string();
            if rel.is_empty() || rel == "." { return None; }
            let full = if path.starts_with('/') || path.contains(':') { path.clone() } else { format!("{base}/{rel}") };
            let name = full.rsplit(['/', '\\']).next().unwrap_or(&full).to_string();
            Some(Entry { name, path: full, is_dir: kind == "d", is_symlink: false, size, modified: None })
        }).take(limit).collect())
    }

    /// FTP has no remote commands: walk folders breadth-first, a bounded number of listings.
    async fn crawl(&self, dir: String, q: String, limit: usize) -> Result<Vec<Entry>> {
        let mut out = vec![];
        let mut queue = std::collections::VecDeque::from([(dir, 0usize)]);
        let mut listed = 0;
        while let Some((d, depth)) = queue.pop_front() {
            if listed >= 200 || out.len() >= limit { break; }
            listed += 1;
            let Ok(entries) = self.list(d).await else { continue };
            for e in entries {
                if e.name.to_lowercase().contains(&q) { out.push(e.clone()); }
                if e.is_dir && depth < 6 && !["node_modules", ".git", "vendor"].contains(&e.name.as_str()) { queue.push_back((e.path.clone(), depth + 1)); }
            }
        }
        out.truncate(limit);
        Ok(out)
    }

    pub async fn close(&self) {
        let inner = self.inner.lock().await;
        if let Inner::Ftp(ftp) = &*inner { let _ = blocking(ftp.clone(), |f| Ok(ftp!(f, s => s.quit()).ok())).await; }
    }
}

use std::io::Read as _;
#[allow(unused)]
fn _assert_path(_: &Path) {}

#[cfg(test)]
mod tests {
    //! Live SFTP checks. Run with PARCEL_SFTP_TEST="host:port:user:key_path[:encrypted_key_path:passphrase]".
    use super::*;
    use crate::config::{Connection, Protocol, Source};

    fn conn(host: &str, port: u16, user: &str, key: &str, root: &str) -> Connection {
        Connection { id: "t".into(), name: "test".into(), protocol: Protocol::Sftp, host: host.into(), port, username: user.into(), password: None, password_key: None, passphrase_key: None,
            private_key_path: Some(key.into()), passphrase: None, agent: false, remote_path: root.into(), context: String::new(), ignore: vec![], group: String::new(), source: Source::Global { index: 0 } }
    }

    #[test]
    fn live_sftp_round_trip() {
        let Ok(spec) = std::env::var("PARCEL_SFTP_TEST") else { eprintln!("skipped: PARCEL_SFTP_TEST not set"); return };
        let f: Vec<&str> = spec.split(':').collect();
        let (host, port, user, key) = (f[0], f[1].parse().unwrap(), f[2], f[3]);
        let dir = std::env::temp_dir().join(format!("sc-sftp-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let root = std::fs::canonicalize(&dir).unwrap().display().to_string();
        let c = conn(host, port, user, key, &root);
        RT.block_on(async {
            // Unknown host key is reported with its fingerprint, and connecting with it trusted works.
            let fp = match connect(c.clone(), Credentials::default(), None).await { Err(ConnectError::UnknownHostKey { fingerprint, .. }) => fingerprint, Err(e) => panic!("expected unknown host key, got {e}"), Ok(_) => panic!("connected without trust") };
            assert!(fp.starts_with("SHA256:"));
            match connect(c.clone(), Credentials::default(), Some("SHA256:wrong".into())).await { Err(ConnectError::ChangedHostKey { .. }) => {}, other => panic!("expected changed host key, got {:?}", other.err()) }
            let s = connect(c.clone(), Credentials::default(), Some(fp.clone())).await.unwrap_or_else(|e| panic!("connect: {e}"));
            // Upload into a nested folder, then overwrite it atomically.
            let local = dir.join("local.txt");
            std::fs::write(&local, "first").unwrap();
            let remote = format!("{root}/site/deep/index.html");
            s.upload(local.clone(), remote.clone()).await.unwrap();
            std::fs::write(&local, "second version").unwrap();
            s.upload(local.clone(), remote.clone()).await.expect("overwrite");
            assert_eq!(std::fs::read_to_string(dir.join("site/deep/index.html")).unwrap(), "second version");
            let listing = s.list(format!("{root}/site/deep")).await.unwrap();
            assert_eq!(listing.len(), 1, "no temporary files left: {listing:?}");
            assert_eq!(listing[0].size, 14);
            assert!(s.stat(remote.clone()).await.unwrap().is_some());
            assert!(s.stat(format!("{root}/missing.txt")).await.unwrap().is_none());
            // Download replaces the local file; reading text works.
            let back = dir.join("back/copy.html");
            s.download(remote.clone(), back.clone()).await.unwrap();
            assert_eq!(std::fs::read_to_string(&back).unwrap(), "second version");
            assert_eq!(s.read_text(remote.clone(), 1024).await.unwrap(), "second version");
            // A failed download leaves the existing local file untouched.
            assert!(s.download(format!("{root}/nope.txt"), back.clone()).await.is_err());
            assert_eq!(std::fs::read_to_string(&back).unwrap(), "second version");
            // Server-side search finds nested files by name.
            let found = s.search(root.clone(), "index".into(), 50).await.expect("search");
            assert!(found.iter().any(|e| e.path.ends_with("site/deep/index.html")), "search result: {found:?}");
            // Folder management: create, rename (never over an existing entry), delete.
            s.create_dir(format!("{root}/new")).await.unwrap();
            s.rename(format!("{root}/new"), format!("{root}/renamed")).await.unwrap();
            assert!(s.rename(format!("{root}/renamed"), format!("{root}/site")).await.is_err(), "rename must not replace");
            assert!(s.remove(format!("{root}/site"), true).await.is_err(), "non-empty folder is kept");
            s.remove(format!("{root}/renamed"), true).await.unwrap();
            s.remove(remote.clone(), false).await.unwrap();
            assert!(s.stat(remote.clone()).await.unwrap().is_none());
            s.close().await;
            if f.len() >= 6 {
                let mut enc = c.clone();
                enc.private_key_path = Some(f[4].into());
                assert!(matches!(connect(enc.clone(), Credentials::default(), Some(fp.clone())).await, Err(ConnectError::NeedPassphrase)), "encrypted key asks for passphrase");
                connect(enc, Credentials { passphrase: Some(f[5].into()), ..Default::default() }, Some(fp)).await.unwrap_or_else(|e| panic!("passphrase connect: {e}"));
            }
        });
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
