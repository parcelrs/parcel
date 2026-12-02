//! Add / edit connection form with a collapsible Advanced section.
use super::metrics;
use super::{Workspace, theme::Palette};
use crate::config::{self, Connection, Draft, Source};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{
    ActiveTheme as _, Icon, h_flex, v_flex,
    input::{Input, InputState},
};
use gpui_kit_assets::IconName;
use gpui_component::Sizable as _;
use std::path::PathBuf;

/// File protocols. SFTP and FTP are kept in the project's .vscode/sftp.json (VS Code SFTP format);
/// SSH and WebDAV in .parcel/connections.json, so sftp.json never holds anything its own tools can't read.
const PROTOCOLS: [(&str, &str); 7] = [("sftp", "SFTP"), ("ssh", "SSH"), ("ftp", "FTP"), ("ftps", "FTPS"), ("ftps-implicit", "FTPS 990"), ("webdav", "WebDAV"), ("webdavs", "WebDAVS")];

pub struct ConnectionForm {
    workspace: WeakEntity<Workspace>,
    project: Option<PathBuf>,
    source: Option<Source>,
    protocol: String,
    advanced: bool,
    agent: bool,
    #[allow(dead_code)]
    has_password: bool,
    ask_password: bool,
    name: Entity<InputState>,
    host: Entity<InputState>,
    port: Entity<InputState>,
    username: Entity<InputState>,
    password: Entity<InputState>,
    remote: Entity<InputState>,
    key: Entity<InputState>,
    passphrase: Entity<InputState>,
    context: Entity<InputState>,
    ignore: Entity<InputState>,
    group: Entity<InputState>,
    /// The other sftp.json settings (`config::SETTINGS`), by index: a switch or a text field.
    settings: Vec<SettingField>,
    /// Advanced tab: 0 Connection, 1 Sync, 2 Files, 3 Other.
    tab: usize,
    error: Option<String>,
}

enum SettingField { Bool(bool), Input(Entity<InputState>) }

impl ConnectionForm {
    fn input(value: &str, placeholder: &str, masked: bool, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        let (v, ph) = (value.to_string(), placeholder.to_string());
        cx.new(|cx| InputState::new(window, cx).placeholder(ph).default_value(v).masked(masked))
    }

    fn new(workspace: WeakEntity<Workspace>, existing: Option<Connection>, project: Option<PathBuf>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let d = existing.as_ref().map(Draft::from_connection).unwrap_or_else(|| Draft { protocol: "sftp".into(), port: "22".into(), remote_path: "/".into(), ..Default::default() });
        let has_password = existing.as_ref().is_some_and(|c| c.has_password());
        let has_passphrase = existing.as_ref().is_some_and(|c| c.has_passphrase());
        let raw = existing.as_ref().and_then(|c| config::raw_entry(&c.source)).unwrap_or_default();
        let settings: Vec<SettingField> = config::SETTINGS.iter().map(|st| {
            let v = config::get_path(&raw, st.key);
            match st.kind {
                config::Kind::Bool => SettingField::Bool(v.and_then(|v| v.as_bool()).unwrap_or(false)),
                config::Kind::List => SettingField::Input(Self::input(&v.and_then(|v| v.as_array()).map(|a| a.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join(", ")).unwrap_or_default(), "", false, window, cx)),
                _ => SettingField::Input(Self::input(&v.map(|v| match v { serde_json::Value::String(s) => s.clone(), other => other.to_string() }).unwrap_or_default(), "", false, window, cx)),
            }
        }).collect();
        let any_setting = config::SETTINGS.iter().any(|st| config::get_path(&raw, st.key).is_some());
        let advanced = any_setting || existing.as_ref().is_some_and(|c| c.private_key_path.is_some() || c.agent || !c.context.is_empty() || !c.ignore.is_empty());
        Self {
            workspace,
            source: existing.as_ref().map(|c| c.source.clone()),
            protocol: d.protocol.clone(),
            advanced,
            agent: existing.as_ref().is_some_and(|c| c.agent),
            has_password,
            ask_password: d.ask_password,
            name: Self::input(&d.name, "Production", false, window, cx),
            host: Self::input(&d.host, "example.com", false, window, cx),
            port: Self::input(&d.port, "22", false, window, cx),
            username: Self::input(&d.username, "deploy", false, window, cx),
            password: Self::input("", if has_password { "Saved — leave blank to keep" } else { "Optional" }, true, window, cx),
            remote: Self::input(&d.remote_path, "/var/www/site", false, window, cx),
            key: Self::input(&d.private_key_path, "~/.ssh/id_ed25519", false, window, cx),
            passphrase: Self::input("", if has_passphrase { "Saved — leave blank to keep" } else { "Optional" }, true, window, cx),
            context: Self::input(&d.context, "dist", false, window, cx),
            ignore: Self::input(&existing.as_ref().map(|c| c.ignore.join(", ")).unwrap_or_default(), "node_modules, .DS_Store", false, window, cx),
            group: Self::input(&d.group, "Clients / Acme", false, window, cx),
            settings,
            tab: 0,
            error: None,
            project,
        }
    }

    fn is_project(&self) -> bool { self.project.is_some() || matches!(self.source, Some(Source::Project { .. })) }

    fn set_protocol(&mut self, p: &str, window: &mut Window, cx: &mut Context<Self>) {
        let old_default = config_default_port(&self.protocol);
        self.protocol = p.into();
        let port = self.port.read(cx).value().to_string();
        if port.trim().is_empty() || port == old_default {
            let new = config_default_port(p);
            self.port.update(cx, |s, cx| s.set_value(new, window, cx));
        }
        cx.notify();
    }

    pub fn save(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let v = |e: &Entity<InputState>, cx: &App| e.read(cx).value().to_string();
        let draft = Draft {
            name: v(&self.name, cx), protocol: self.protocol.clone(), host: v(&self.host, cx), port: v(&self.port, cx), username: v(&self.username, cx),
            password: v(&self.password, cx), private_key_path: v(&self.key, cx), remote_path: v(&self.remote, cx), context: v(&self.context, cx),
            ask_password: self.ask_password,
            group: if self.is_project() { String::new() } else { v(&self.group, cx) },
        };
        let mut settings = vec![];
        for (st, field) in config::SETTINGS.iter().zip(&self.settings) {
            let value = match field {
                SettingField::Bool(b) => b.then_some(serde_json::Value::Bool(true)),
                SettingField::Input(e) => {
                    let t = v(e, cx).trim().to_string();
                    if t.is_empty() { None } else { match st.kind {
                        config::Kind::Number => match t.parse::<i64>().map(serde_json::Value::from).or_else(|_| t.parse::<f64>().map(serde_json::Value::from)) {
                            Ok(n) => Some(n),
                            Err(_) => { self.error = Some(format!("{} must be a number.", st.label)); cx.notify(); return false; }
                        },
                        config::Kind::List => Some(serde_json::Value::Array(t.split(',').map(|x| x.trim()).filter(|x| !x.is_empty()).map(|x| serde_json::Value::String(x.into())).collect())),
                        _ => Some(serde_json::Value::String(t)),
                    } }
                }
            };
            settings.push((st.key, value));
        }
        let extra = config::Extra {
            passphrase: v(&self.passphrase, cx),
            agent: self.agent,
            ignore: v(&self.ignore, cx).split([',', '\n']).map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect(),
            settings,
        };
        match config::save_with(&draft, &extra, self.project.as_deref(), self.source.as_ref()) {
            Ok(()) => {
                let _ = self.workspace.update(cx, |ws, cx| ws.reload_connections(cx));
                crate::ui::toast("Connection saved", cx);
                true
            }
            Err(e) => { self.error = Some(e.to_string()); cx.notify(); false }
        }
    }
}

impl ConnectionForm {
    /// Advanced settings in tabs: Connection (keys, agent, timeouts), Sync, Files, Other. Every setting of
    /// the sftp.json format is here; what doesn't apply to the chosen protocol is left out.
    fn advanced_section(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // SSH keys, the agent and SSH-only settings apply to SFTP and SSH alike.
        let sftp = matches!(self.protocol.as_str(), "sftp" | "ssh");
        let this = cx.entity().downgrade();
        let tabs = metrics::segmented("conn-adv-tabs", &["Connection", "Sync", "Files", "Other"], self.tab, metrics::small(), p, window, cx,
            move |i, _, cx| { let _ = this.update(cx, |f, cx| { f.tab = i; cx.notify(); }); });
        let check = |on: bool, p: &Palette| div().size(px(14.)).flex_shrink_0().rounded(px(4.)).border_1().border_color(p.border_strong)
            .when(on, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size_3().text_color(gpui::white())));
        let mut body = v_flex().gap_3();
        match self.tab {
            0 => {
                body = body
                    .when(sftp, |d| d
                        .child(h_flex().gap_3().child(field("Private key", &self.key, p)).child(field("Passphrase", &self.passphrase, p)))
                        .child(h_flex().id("agent").gap_2().cursor_pointer()
                            .child(check(self.agent, p))
                            .child(div().text_size(px(metrics::body())).text_color(p.text).child("Use SSH agent"))
                            .on_click(cx.listener(|f, _, _, cx| { f.agent = !f.agent; cx.notify(); }))))
                    .when(!sftp, |d| d.child(div().text_size(px(metrics::small())).text_color(p.faint).child(match self.protocol.as_str() {
                        "ftp" => "Plain FTP sends credentials unencrypted. Prefer FTPS or SFTP.",
                        "ftps" => "Explicit TLS (AUTH TLS) on the control port. Certificates are verified.",
                        "webdav" => "Plain HTTP sends the password unencrypted. Prefer WebDAVS (HTTPS). The remote path is the WebDAV folder, like /remote.php/dav/files/you.",
                        "webdavs" => "WebDAV over HTTPS with basic authentication. Certificates are verified. The remote path is the WebDAV folder, like /remote.php/dav/files/you.",
                        _ => "Implicit TLS, usually on port 990. Certificates are verified.",
                    })));
            }
            1 => { body = body.when(self.is_project(), |d| d.child(field("Local folder (relative to project)", &self.context, p))); }
            2 => { body = body.child(field("Ignore (comma separated)", &self.ignore, p)); }
            _ => {}
        }
        for (i, (st, f)) in config::SETTINGS.iter().zip(&self.settings).enumerate() {
            if st.tab as usize != self.tab { continue; }
            let applies = match st.only { config::Only::Any => true, config::Only::Sftp => sftp, config::Only::Ftp => !sftp };
            if !applies { continue; }
            body = body.child(match f {
                SettingField::Bool(on) => h_flex().id(("adv", i)).gap_2().items_start().cursor_pointer()
                    .child(div().pt(px(2.)).child(check(*on, p)))
                    .child(v_flex().child(div().text_size(px(metrics::body())).text_color(p.text).child(st.label))
                        .when(!st.help.is_empty(), |d| d.child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child(st.help))))
                    .on_click(cx.listener(move |f, _, _, cx| { if let Some(SettingField::Bool(b)) = f.settings.get_mut(i) { *b = !*b; } cx.notify(); }))
                    .into_any_element(),
                SettingField::Input(e) => v_flex().gap_1()
                    .child(field(st.label, e, p))
                    .when(!st.help.is_empty(), |d| d.child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child(st.help)))
                    .into_any_element(),
            });
        }
        if self.tab == 3 {
            body = body.child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child("Settings Parcel doesn't know are kept in the file as they are."));
        }
        v_flex().gap_3().pl_5().child(tabs).child(body).into_any_element()
    }
}

fn config_default_port(p: &str) -> String { match p { "sftp" | "ssh" => "22", "ftps-implicit" => "990", "webdav" => "80", "webdavs" => "443", _ => "21" }.into() }

fn field(label: &str, input: &Entity<InputState>, p: &Palette) -> Div {
    v_flex().gap_1().flex_1().min_w_0()
        .child(div().text_size(px(metrics::small())).text_color(p.muted).child(label.to_string()))
        .child(Input::new(input).small())
}

impl Render for ConnectionForm {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let scope = match (&self.source, &self.project) {
            (Some(Source::Global { .. }), _) | (None, None) => "Global connection — available in every project".to_string(),
            (Some(Source::Project { root, store, .. }), _) => format!("Saved in {}", config::project_store_file(root, *store).display()),
            (None, Some(root)) => format!("Saved in {}", config::project_store_file(root, config::ProjectStore::for_draft(&self.protocol)).display()),
        };
                let labels: Vec<&str> = PROTOCOLS.iter().map(|(_, l)| *l).collect();
        let current = PROTOCOLS.iter().position(|(k, _)| *k == self.protocol).unwrap_or(0);
        let this = cx.entity().downgrade();
        let protocols = metrics::segmented("conn-protocol", &labels, current, metrics::small(), &p, window, cx,
            move |i, w, cx| { let _ = this.update(cx, |f, cx| f.set_protocol(PROTOCOLS[i].0, w, cx)); });
        v_flex().gap_2p5().text_size(px(metrics::body()))
            .child(div().text_size(px(metrics::small())).text_color(p.faint).child(scope))
            .child(protocols)
            .child(h_flex().gap_3().child(field("Name", &self.name, &p)).when(!self.is_project(), |d| d.child(div().w(px(190.)).child(field("Group (optional)", &self.group, &p)))))
            .child(h_flex().gap_3().child(field("Host", &self.host, &p)).child(div().w(px(96.)).child(field("Port", &self.port, &p))))
            .child(h_flex().gap_3().child(field("Username", &self.username, &p))
                .child(div().flex_1().when(self.ask_password, |d| d.opacity(0.45)).child(field("Password", &self.password, &p))))
            .child(h_flex().id("ask-pw").gap_2().cursor_pointer()
                .child(div().size(px(14.)).rounded(px(4.)).border_1().border_color(p.border_strong).when(self.ask_password, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(11.)).text_color(gpui::white()))))
                .child(v_flex().child(div().text_size(px(metrics::body())).text_color(p.text).child("Ask for the password when connecting"))
                    .child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child("Nothing is saved; you are asked each time you connect.")))
                .on_click(cx.listener(|f, _, _, cx| { f.ask_password = !f.ask_password; cx.notify(); })))
            .child(field("Remote path", &self.remote, &p))
            .child(
                h_flex().id("advanced-toggle").gap_1p5().py_1().cursor_pointer().text_color(p.muted).hover(|d| d.text_color(p.text))
                    .child(Icon::new(if self.advanced { IconName::ChevronDown } else { IconName::ChevronRight }).size_3p5())
                    .child(div().text_size(px(metrics::body())).font_weight(FontWeight::MEDIUM).child("Advanced"))
                    .on_click(cx.listener(|f, _, _, cx| { f.advanced = !f.advanced; cx.notify(); })),
            )
            .when(self.advanced, |d| d.child(self.advanced_section(&p, window, cx)))
            .when_some(self.error.clone(), |d, e| d.child(div().text_size(px(metrics::small())).text_color(p.danger).child(e)))
    }
}

pub fn open(ws: &mut Workspace, existing: Option<Connection>, project: Option<PathBuf>, window: &mut Window, cx: &mut Context<Workspace>) {
    ws.form_conn = existing.as_ref().filter(|c| c.id.starts_with("g:")).map(|c| c.id.clone());
    let title = if existing.is_some() { "Edit connection" } else { "New connection" };
    let weak = cx.entity().downgrade();
    let form = cx.new(|cx| ConnectionForm::new(weak, existing, project, window, cx));
    let first = std::cell::Cell::new(true);
    super::dialogs::open_panel(window, cx, move |dialog, window, cx| {
        if first.replace(false) { let f = form.read(cx); let target = if f.host.read(cx).value().is_empty() { f.host.clone() } else { f.name.clone() }; target.focus_handle(cx).focus(window, cx); }
        let save_form = form.clone();
        dialog.title(metrics::heading(title)).size(px(500.)).child(form.clone())
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("save").cursor_pointer().primary().label("Save").on_click(move |_, window, cx| {
                    if save_form.update(cx, |f, cx| f.save(window, cx)) { super::dialogs::close_panel(window, cx); }
                })))
    });
}
