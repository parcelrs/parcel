//! When to tell the user something through a system notification, without flooding them:
//! - only kinds turned on in Settings › Notifications;
//! - by default only while Parcel isn't the app in front, and never for the tab already on screen;
//! - the same tab and kind at most once a minute;
//! - what arrives together (within a second and a half) goes out as one ("3 agents need you");
//! - clicking one brings Parcel forward on that tab.
use super::*;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(crate) enum NoteKind { Waiting, Done, Failed, Upload, Limit, GitHub }

#[derive(Clone)]
pub(crate) struct Note { kind: NoteKind, tab: Option<u64>, title: String, body: String, session: Option<String> }

/// Notification state kept by the workspace.
#[derive(Default)]
pub(crate) struct Notes {
    /// Parcel's window is the active one.
    pub active: bool,
    queue: Vec<Note>,
    /// The last notification per kind and tab: when, and what it said. The same text within a minute is
    /// dropped; a different question from the same tab goes out.
    last: HashMap<(NoteKind, Option<u64>), (std::time::Instant, String)>,
    /// When each terminal's current agent turn or command started (by terminal id).
    pub started: HashMap<String, std::time::Instant>,
    /// Plan limit windows already warned about ("Codex 5-hour 1730000000").
    pub limits: HashSet<String>,
    clicks: Option<futures::channel::mpsc::UnboundedSender<Option<u64>>>,
}

/// "Claude Code" for `claude`, and so on.
pub(crate) fn agent_name(agent: &str) -> String {
    let cmd = Path::new(agent).file_name().and_then(|s| s.to_str()).unwrap_or(agent);
    match cmd {
        "claude" => "Claude Code", "codex" => "Codex", "agy" | "antigravity" => "Antigravity",
        "opencode" => "OpenCode", "cursor-agent" => "Cursor", "droid" => "Droid", "kiro-cli" => "Kiro", "copilot" => "Copilot",
        "kimi" => "Kimi", "grok" => "Grok", "qwen" => "Qwen", "hermes" => "Hermes",
        other => other,
    }.to_string()
}

impl Workspace {
    /// Starts listening for clicks on notifications and for the window coming forward or going back.
    pub(crate) fn start_notifications(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // On the main thread: the notification delegate (clicks) is set together with the permission request.
        crate::notify::authorize();
        self.notes.active = window.is_window_active();
        cx.observe_window_activation(window, |ws, window, _| ws.notes.active = window.is_window_active()).detach();
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<Option<u64>>();
        self.notes.clicks = Some(tx);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(tab) = rx.next().await {
                if this.update(cx, |ws, cx| { cx.activate(true); if let Some(tab) = tab { ws.reveal_noted_tab(tab, cx); } }).is_err() { break; }
            }
        }).detach();
    }

    /// Goes to a tab from a notification: its project first, then the tab.
    fn reveal_noted_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(a) = self.activities(cx).into_iter().find(|a| a.tab == Some(id)) {
            if let Some(key) = &a.project {
                if self.selected.as_ref() != Some(key) { self.selected = Some(key.clone()); self.expanded.insert(key.clone()); self.refresh_project(cx); }
            }
        }
        self.settings_page = None;
        self.reveal_tab.set(true);
        self.activate_tab(id, cx);
        cx.notify();
    }

    fn note_enabled(&self, kind: NoteKind) -> bool {
        let s = &self.state.settings;
        match kind { NoteKind::Waiting => s.notify_waiting, NoteKind::Done => s.notify_done, NoteKind::Failed => s.notify_failed, NoteKind::Upload => s.notify_uploads, NoteKind::Limit => s.notify_limits, NoteKind::GitHub => s.notify_github }
    }

    /// Queues a notification if the user wants it and isn't already looking at it.
    pub(crate) fn note(&mut self, kind: NoteKind, tab: Option<u64>, title: String, body: String, session: Option<String>, cx: &mut Context<Self>) {
        if !self.note_enabled(kind) { return; }
        if self.notes.active && (self.state.settings.notify_background_only || (tab.is_some() && tab == self.active_tab && self.settings_page.is_none())) { return; }
        let now = std::time::Instant::now();
        if self.notes.last.get(&(kind, tab)).is_some_and(|(t, said)| now.duration_since(*t).as_secs() < 60 && *said == body) { return; }
        self.notes.last.insert((kind, tab), (now, body.clone()));
        self.notes.queue.retain(|n| !(n.kind == kind && n.tab == tab));
        self.notes.queue.push(Note { kind, tab, title, body, session });
        if self.notes.queue.len() > 1 { return; }
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
            let _ = this.update(cx, |ws, _| ws.flush_notes());
        }).detach();
    }

    /// Sends what has queued up: one notification per kind, combined when several arrived together.
    fn flush_notes(&mut self) {
        let queue = std::mem::take(&mut self.notes.queue);
        let sound = self.state.settings.notify_sound;
        let clicks = self.notes.clicks.clone();
        let mut kinds: Vec<NoteKind> = vec![];
        for n in &queue { if !kinds.contains(&n.kind) { kinds.push(n.kind); } }
        for kind in kinds {
            let group: Vec<Note> = queue.iter().filter(|n| n.kind == kind).cloned().collect();
            let tab = group.iter().find_map(|n| n.tab);
            let clicks = clicks.clone();
            let on_click: Option<Box<dyn FnOnce() + Send>> = clicks.map(|tx| Box::new(move || { let _ = tx.unbounded_send(tab); }) as Box<dyn FnOnce() + Send>);
            if group.len() == 1 {
                let n = group.into_iter().next().unwrap();
                // A finished agent says what it did, from its own log.
                std::thread::spawn(move || {
                    let reply = n.session.as_deref().filter(|_| n.kind == NoteKind::Done).and_then(|s| crate::transcript::last_reply(s, 160));
                    let body = match reply { Some(r) => format!("{}: {}", n.body, r.replace('\n', " ")), None => n.body };
                    crate::notify::show(&n.title, &body, sound, on_click);
                });
            } else {
                let count = group.len();
                let body = match kind {
                    NoteKind::Waiting => format!("{count} agents need you"),
                    NoteKind::Done => format!("{count} agents finished"),
                    NoteKind::Failed => format!("{count} commands failed"),
                    NoteKind::Upload => format!("{count} uploads finished"),
                    NoteKind::Limit => format!("{count} plan limits are almost used up"),
                    NoteKind::GitHub => format!("{count} GitHub updates"),
                };
                let names: Vec<String> = group.iter().map(|n| n.title.clone()).collect();
                // Waiting agents say what each asks, one per line, when that fits; otherwise the tabs' names.
                let asks = (kind == NoteKind::Waiting).then(|| group.iter().map(|n| n.body.clone()).collect::<Vec<_>>().join("\n"))
                    .filter(|a| a.chars().count() <= 240);
                crate::notify::show(&body, &asks.unwrap_or_else(|| names.join(", ")), sound, on_click);
            }
        }
    }

    /// The tab holding terminal `terminal_id`, if it is a tab (not the bottom panel).
    pub(crate) fn tab_of_terminal(&self, terminal_id: &str, cx: &App) -> Option<u64> {
        self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view, .. } if view.read(cx).id == terminal_id)).map(|t| t.id)
    }

    /// Warns once per window when a plan limit passes 90%.
    pub(crate) fn note_limits(&mut self, tool: &str, limits: &[crate::usage::Limit], cx: &mut Context<Self>) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        for l in limits {
            if l.used < 90. || l.resets_at.is_some_and(|t| t <= now) { continue; }
            let key = format!("{tool} {} {}", l.label, l.resets_at.unwrap_or(0));
            if !self.notes.limits.insert(key) { continue; }
            self.note(NoteKind::Limit, None, format!("{tool}: {} limit {}% used", l.label, l.used.round() as i64), "Work may pause until the limit resets.".into(), None, cx);
        }
    }
}

/// "2 min 5 s", "45 s".
pub(crate) fn duration(secs: u64) -> String {
    if secs < 60 { format!("{secs} s") } else if secs < 3600 { format!("{} min {} s", secs / 60, secs % 60) } else { format!("{} h {} min", secs / 3600, secs / 60 % 60) }
}
