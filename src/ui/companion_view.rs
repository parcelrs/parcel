//! The phone companion on Parcel's side: starts and restarts the relay link, keeps the phone's picture of
//! the agents fresh, carries out what the phone asks (a prompt, a key, a new agent), and draws the pairing
//! QR code in Settings › Phone.
use super::*;
use super::theme::Palette;
use crate::companion::{AgentInfo, Down, ProjectInfo, State as PhoneState, Up};
use futures::channel::mpsc;
use gpui_component::v_flex;

impl Workspace {
    /// The link the phone opens: the relay's page with the pairing key in its fragment.
    pub(crate) fn companion_link(&self) -> String {
        let secret = self.state.companion_secret.as_deref().and_then(crate::companion::unb64).unwrap_or_default();
        crate::companion::pair_link(&self.state.settings.relay_url, &secret)
    }

    /// Shows or hides the pairing code; the first time, a key is made and the link starts.
    pub(crate) fn toggle_companion_qr(&mut self, cx: &mut Context<Self>) {
        if self.state.companion_secret.is_none() {
            self.state.companion_secret = Some(crate::companion::b64(&crate::companion::new_secret()));
            self.save_state();
            self.restart_companion(cx);
        }
        self.companion_qr = !self.companion_qr;
        cx.notify();
    }

    /// Drops the key: every phone paired with it is cut off, and the link stops.
    pub(crate) fn forget_companion(&mut self, cx: &mut Context<Self>) {
        self.state.companion_secret = None;
        self.companion_qr = false;
        self.save_state();
        self.restart_companion(cx);
        cx.notify();
    }

    pub(crate) fn restart_companion(&mut self, cx: &mut Context<Self>) {
        // Closing the channel ends the old link's task.
        self.companion_tx = None;
        self.companion_online = false;
        self.companion_error.clear();
        self.companion_last = (None, vec![]);
        self.companion_icons_sent.clear();
        self.companion_chat = (None, vec![]);
        self.companion_chat_told = false;
        self.start_companion(cx);
    }

    /// Starts the link when a relay is set and a phone is paired; the state goes out every half second
    /// when it changed, the watched agent's screen with it.
    pub(crate) fn start_companion(&mut self, cx: &mut Context<Self>) {
        let relay = self.state.settings.relay_url.trim().to_string();
        let Some(secret) = self.state.companion_secret.as_deref().and_then(crate::companion::unb64).filter(|s| s.len() == 32) else { return };
        if relay.is_empty() { return; }
        let mut key = [0u8; 32]; key.copy_from_slice(&secret);
        let (up_tx, up_rx) = mpsc::unbounded::<Up>();
        let (down_tx, mut down_rx) = mpsc::unbounded::<Down>();
        self.companion_tx = Some(up_tx.clone());
        cx.background_spawn(crate::remote::run(async move { crate::companion::run(relay, key, up_rx, down_tx).await })).detach();
        // What the phone says, done here on the main thread.
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            use futures::StreamExt as _;
            while let Some(d) = down_rx.next().await {
                let alive = this.update(cx, |ws, _| ws.companion_tx.as_ref().is_some_and(|t| t.same_receiver(&up_tx))).unwrap_or(false);
                if !alive { break; }
                upd(&this, handle, cx, move |ws, window, cx| ws.companion_command(d, window, cx));
            }
        }).detach();
        // The phone's picture, refreshed while the link lives.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                // Nothing is worked out while the relay isn't reachable: nobody is there to see it (a Hello and the
                // reconnection send everything again).
                let go = this.update(cx, |ws, cx| { if ws.companion_tx.is_none() { return false; } if ws.companion_online { ws.companion_push(cx); } true }).unwrap_or(false);
                if !go { break; }
            }
        }).detach();
    }

    fn companion_state(&mut self, cx: &mut Context<Self>) -> (PhoneState, HashMap<String, String>) {
        let acts = self.activities(cx);
        let agents = acts.iter().filter_map(|a| {
            let term = a.term.as_ref()?;
            let (id, ask) = { let r = term.read(cx); (r.id.clone(), r.ask.clone().filter(|_| r.needs_attention)) };
            let project = a.project.as_ref().and_then(|k| self.known.iter().find(|p| &p.key == k)).map(|p| p.name.clone())
                .unwrap_or_else(|| a.cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            let used = (a.tab.map(|t| self.tab_recency(t)).filter(|u| *u > 0).or_else(|| a.project.as_deref().map(|k| self.project_recency(k, cx))).unwrap_or(0) / 1000) as u64;
            // An agent's title animates (a spinner glyph in front); without it the state doesn't change every tick.
            let title = a.title.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
            let review = a.tab.and_then(|t| self.review_for_phone(t, cx));
            Some(AgentInfo { id, project, title: if title.is_empty() { a.title.clone() } else { title }, state: a.state, agent: a.agent.clone(), branch: a.branch.clone(), ask, used, review })
        }).collect();
        // Each project's icon, drawn for the phone once in the background and kept.
        let mut keys: Vec<(String, PathBuf, String)> = self.known.iter().map(|p| (p.key.clone(), p.root.clone(), p.name.clone())).collect();
        // A folder in several workspaces is known once per workspace: the phone lists it once.
        { let mut seen = HashSet::new(); keys.retain(|(k, _, _)| seen.insert(k.clone())); }
        let added: HashMap<String, usize> = keys.iter().enumerate().map(|(i, (k, _, _))| (k.clone(), i)).collect();
        // The project used last first, as on the Mac. Each project's recency is worked out once (it walks every
        // tab), not at every comparison of the sort.
        let recency: HashMap<String, u128> = keys.iter().map(|(k, _, _)| (k.clone(), self.project_recency(k, cx))).collect();
        keys.sort_by_key(|(k, _, _)| std::cmp::Reverse(recency.get(k).copied().unwrap_or(0)));
        let mut projects = vec![];
        let mut icons: HashMap<String, String> = HashMap::new();
        let mut missing: Vec<PathBuf> = vec![];
        for (key, root, name) in keys {
            let file = { let (own, logo) = self.deck_icon(&key, cx); own.or(logo).cloned() };
            let icon = file.as_ref().and_then(|f| match self.companion_icons.get(f) {
                Some(done) => done.clone(),
                None => { if self.companion_icon_jobs.borrow_mut().insert(f.clone()) { missing.push(f.clone()); } None }
            });
            let workspace = self.known.iter().find(|p| p.key == key).map(|p| p.ws_name.clone()).unwrap_or_default();
            let used = (recency.get(&key).copied().unwrap_or(0) / 1000) as u64;
            let order = added.get(&key).copied().unwrap_or(usize::MAX);
            let root = root.display().to_string();
            if let Some(i) = icon { icons.insert(root.clone(), i); }
            projects.push(ProjectInfo { root, name, icon: None, workspace, order, used });
        }
        if !missing.is_empty() {
            cx.spawn(async move |this, cx| {
                let made: Vec<(PathBuf, Option<String>)> = cx.background_spawn(async move { missing.into_iter().map(|f| { let i = crate::companion::icon_png64(&f); (f, i) }).collect() }).await;
                let _ = this.update(cx, |ws, cx| { for (f, i) in made { ws.companion_icon_jobs.borrow_mut().remove(&f); ws.companion_icons.insert(f, i); } cx.notify(); });
            }).detach();
        }
        let tools = self.cli_tools.iter().filter(|t| t.key != "ssh").map(|t| t.command.clone()).collect();
        let workspaces = self.workspace_entries().into_iter().map(|e| e.1).collect();
        let awake = crate::awake::supported().then(|| crate::companion::AwakeInfo { on: self.state.settings.keep_awake, holding: crate::awake::holding(), ready: crate::awake::ready() });
        (PhoneState { agents, projects, tools, workspaces, accounts: self.accounts.clone(), switching: self.account_switch_to.as_ref().map(|(t, p)| format!("{t}|{p}")), awake }, icons)
    }

    fn companion_push(&mut self, cx: &mut Context<Self>) {
        let Some(tx) = self.companion_tx.clone() else { return };
        let (state, icons) = self.companion_state(cx);
        // Icons go once each (a few KB apiece), apart from the state that changes several times a second.
        let fresh_icons: HashMap<String, String> = icons.into_iter().filter(|(k, _)| !self.companion_icons_sent.contains(k)).collect();
        if !fresh_icons.is_empty() {
            self.companion_icons_sent.extend(fresh_icons.keys().cloned());
            let _ = tx.unbounded_send(Up::Icons { icons: fresh_icons });
        }
        if self.companion_last.0.as_ref() != Some(&state) {
            // An agent newly waiting for the user: the relay pushes a notification to the phone.
            let waiting_now: Vec<&str> = state.agents.iter().filter(|a| a.state == 1).map(|a| a.id.as_str()).collect();
            let waiting_before: Vec<String> = self.companion_last.0.as_ref().map(|s| s.agents.iter().filter(|a| a.state == 1).map(|a| a.id.clone()).collect()).unwrap_or_default();
            let fresh = state.agents.iter().find(|a| a.state == 1 && !waiting_before.iter().any(|b| b == &a.id));
            if let (true, Some(a)) = (self.companion_last.0.is_some(), fresh) {
                // The push says who asks what ("Claude Code: Which database? · Postgres / SQLite"), sealed for the phone.
                let who = a.agent.as_deref().map(super::notifications::agent_name).unwrap_or_else(|| "The agent".into());
                let body = match &a.ask { Some(ask) => format!("{who}: {ask}"), None => format!("{who} is waiting for you") };
                let title = if a.project.is_empty() { a.title.clone() } else { a.project.clone() };
                let _ = tx.unbounded_send(Up::Alert { waiting: waiting_now.len(), title, body, agent: a.id.clone() });
            }
            let _ = tx.unbounded_send(Up::State(state.clone()));
            self.companion_last.0 = Some(state);
        }
        if let Some(id) = self.companion_watch.clone() {
            let lines = self.tabs.iter().find_map(|t| match &t.kind { TabKind::Terminal { view, .. } if view.read(cx).id == id => Some(view.read(cx).screen_text(60)), _ => None }).unwrap_or_default();
            if lines != self.companion_last.1 {
                let _ = tx.unbounded_send(Up::Screen { id: id.clone(), lines: lines.clone() });
                self.companion_last.1 = lines;
            }
            // The conversation from the agent's log, read again when the log changed.
            // Antigravity, Copilot and OpenCode don't say which conversation they are: their folder's newest since
            // the agent started (a small read).
            let term = self.companion_terminal(&id, cx);
            // A conversation Parcel can't read (Cursor's, Kimi's…) is kept for the next start, not shown on the phone.
            let mut readable = true;
            if let Some(t) = &term {
                let (none, agent, cwd, since) = { let r = t.read(cx); (r.agent_session.is_none(), r.active_agent.clone(), r.cwd.clone(), r.agent_started) };
                let agent = agent.or_else(|| self.tabs.iter().find_map(|tab| match &tab.kind { TabKind::Terminal { view, agent: Some(a), .. } if view == t => Some(a.clone()), _ => None }));
                readable = agent.as_deref().is_none_or(super::chat_view::chat_supported);
                if let Some(agent) = agent.filter(|a| none && readable && crate::resume::reports_nothing(a)) {
                    if let Some(found) = crate::resume::latest_in(&agent, &cwd, since) { t.update(cx, |t, _| t.agent_session = Some(found)); }
                }
            }
            let session = term.filter(|_| readable).and_then(|t| t.read(cx).agent_session.clone());
            let changed = session.as_deref().and_then(crate::transcript::chat_changed);
            if changed != self.companion_chat.0 || (self.companion_chat.0.is_none() && self.companion_chat.1.is_empty() && session.is_some()) {
                // The phone's window counts what it shows as bubbles: a long run of tool calls would otherwise push
                // every prompt and reply out of it.
                let max = self.companion_chat_max;
                let messages = session.as_deref().and_then(|s| crate::transcript::chat(s, max * 4)).map(|m| last_bubbles(m, max)).unwrap_or_default();
                // A log never shrinks to nothing: an empty read of a conversation that had turns (the file mid-write,
                // a session id that went missing for a moment) keeps what the phone has.
                let glitch = messages.is_empty() && !self.companion_chat.1.is_empty();
                if !glitch && (messages != self.companion_chat.1 || self.companion_chat.0.is_none()) {
                    let _ = tx.unbounded_send(Up::Chat { id: id.clone(), messages: messages.clone(), session: session.clone() });
                }
                // An empty read of a conversation that exists (the log not found yet, mid-write) is tried again on the
                // next round rather than taken as read, or the phone would wait on an empty chat until the log changes.
                if !glitch { self.companion_chat = (if messages.is_empty() { None } else { changed }, messages); }
                self.companion_chat_told = self.companion_chat_told || session.is_some();
            }
            // No conversation to read (the agent keeps none, or hasn't started one): said once, so the phone shows
            // the terminal at once instead of waiting for a chat that isn't coming; one that appears later follows.
            if !self.companion_chat_told && session.is_none() {
                self.companion_chat_told = true;
                let _ = tx.unbounded_send(Up::Chat { id: id.clone(), messages: vec![], session: None });
            }
        }
    }

    fn companion_terminal(&self, id: &str, cx: &App) -> Option<Entity<terminal::TerminalView>> {
        self.tabs.iter().find_map(|t| match &t.kind { TabKind::Terminal { view, .. } if view.read(cx).id == id => Some(view.clone()), _ => None })
    }

    fn companion_command(&mut self, d: Down, window: &mut Window, cx: &mut Context<Self>) {
        match d {
            Down::Close { id } => {
                let tab = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view, .. } if view.read(cx).id == id)).map(|t| t.id);
                if let Some(tab) = tab { self.close_tab(tab, cx); self.companion_push(cx); }
            }
            Down::Hello => { self.companion_last = (None, vec![]); self.companion_icons_sent.clear(); self.companion_chat = (None, vec![]); self.companion_chat_told = false; self.companion_push(cx); }
            Down::Online { on, why } => { if self.companion_online != on || self.companion_error != why { self.companion_online = on; self.companion_error = why; cx.notify(); } }
            Down::Watch { id } => { self.companion_watch = id; self.companion_last.1 = vec![]; self.companion_chat = (None, vec![]); self.companion_chat_told = false; self.companion_chat_max = 60; self.companion_push(cx); }
            Down::Earlier { id } => {
                if self.companion_watch.as_deref() != Some(id.as_str()) { return; }
                self.companion_chat_max = (self.companion_chat_max + 100).min(5000);
                self.companion_chat.0 = None;
                self.companion_push(cx);
            }
            Down::Send { id, text, files } => {
                let paths: Vec<PathBuf> = files.iter().filter_map(|f| f.save()).collect();
                let ok = match self.companion_terminal(&id, cx) {
                    Some(t) => t.update(cx, |t, cx| { if !t.exited { t.person_took_over(); } if t.exited { false } else if paths.is_empty() { t.send_prompt(&text, cx); true } else { t.send_prompt_with(&paths, &text, cx); true } }),
                    None => false,
                };
                if let Some(tx) = &self.companion_tx { let _ = tx.unbounded_send(Up::Sent { id, text, ok }); }
            }
            Down::Key { id, key } => {
                let ok = ["enter", "escape", "up", "down", "left", "right", "tab", "shift-tab", "ctrl-c", "backspace"].contains(&key.as_str()) || key.chars().count() == 1;
                if !ok { return; }
                if let Some(t) = self.companion_terminal(&id, cx) { t.update(cx, |t, _| t.send_key(&key)); }
            }
            Down::Review { id, action } => {
                let tab = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view, .. } if view.read(cx).id == id)).map(|t| t.id);
                if let Some(tab) = tab { self.review_from_phone(tab, &action, window, cx); self.companion_push(cx); }
            }
            Down::Account { tool, profile } => self.switch_account(tool, profile, cx),
            Down::Awake { on } => {
                // Allowing it asks for the Mac's password, so it is done at the Mac once; from here only the switch.
                if on && !(crate::awake::supported() && crate::awake::ready()) {
                    if let Some(tx) = &self.companion_tx { let _ = tx.unbounded_send(Up::Note { text: "Set up Keep awake on the Mac first: Parcel › Settings › General › Sleep".into() }); }
                    return;
                }
                self.set_keep_awake(on, cx);
                self.companion_push(cx);
            }
            Down::Inspect { root } => self.companion_inspect(PathBuf::from(root), cx),
            Down::Git { root, action, arg } => self.companion_git(PathBuf::from(root), action, arg, window, cx),
            Down::New { root, tool, text } => {
                let root = PathBuf::from(root);
                let Some(key) = self.known.iter().find(|p| p.root == root).map(|p| p.key.clone()) else { return };
                let Some(tool) = self.cli_tools.iter().find(|t| t.command == tool).cloned() else { return };
                self.select_project(key, cx);
                self.open_terminal_tab(Some(tool), window, cx);
                // The prompt goes in once the agent has drawn its screen.
                if text.trim().is_empty() { return; }
                let Some(Tab { kind: TabKind::Terminal { view, .. }, .. }) = self.active() else { return };
                let (view, text) = (view.clone(), text);
                let watch = view.read(cx).id.clone();
                self.companion_watch = Some(watch);
                cx.spawn(async move |_, cx| {
                    for _ in 0..60 {
                        cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
                        if view.read_with(cx, |v, _| v.ready || v.exited) { break; }
                    }
                    cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
                    let _ = view.update(cx, |v, cx| v.send_prompt(&text, cx));
                }).detach();
            }
        }
    }
}

impl Workspace {
    /// A tool whose account in use is near a limit moves to the saved account with the most left (see
    /// `ToolAccounts::next`), once per tool in ten minutes. An account chosen by hand stays until it is used up.
    /// The saved accounts are read again first when what is known of them isn't fresh: one that has reset, or was
    /// signed in to again, must be seen as it is now.
    fn auto_switch_accounts(&mut self, cx: &mut Context<Self>) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
        for t in self.accounts.clone() {
            if t.saved.len() < 2 || !t.near_limit(now) { continue; }
            if self.account_chosen.get(&t.tool) == Some(&t.profile) && !t.used_up(now) { continue; }
            if self.account_moved.get(&t.tool).is_some_and(|at| at.elapsed().as_secs() < 600) { continue; }
            if self.accounts_saved_read.is_none_or(|at| at.elapsed().as_secs() >= 110) { self.refresh_accounts_with(true, cx); return; }
            let Some((room, s)) = t.next(now) else { continue };
            self.account_moved.insert(t.tool.clone(), std::time::Instant::now());
            let name = super::notifications::agent_name(&t.tool);
            crate::ui::toast(format!("{name} is near its limit: switching to {} ({}% left)", s.profile, room.round() as i64), cx);
            self.account_chosen.remove(&t.tool);
            self.start_switch(t.tool.clone(), s.profile.clone(), cx);
            return;
        }
    }

    /// The saved accounts' limits again when they are about to be looked at (the limits shown) and were last read
    /// more than two minutes ago, so what shows is current without waiting for the ten-minute round.
    pub(crate) fn refresh_saved_limits_if_old(&mut self, cx: &mut Context<Self>) {
        if self.accounts_saved_read.is_some_and(|at| at.elapsed().as_secs() < 120) { return; }
        self.refresh_accounts_with(true, cx);
    }

    /// `saved`: also reads the limits of the accounts not in use (once at launch and now and then; each costs a
    /// request to the provider).
    pub(crate) fn refresh_accounts_with(&mut self, saved: bool, cx: &mut Context<Self>) {
        if !crate::accounts::available() { return; }
        // One at a time; what is asked meanwhile comes right after.
        if self.accounts_refreshing || self.account_switching { self.accounts_again = Some(saved || self.accounts_again == Some(true)); return; }
        self.accounts_refreshing = true;
        let switches = self.account_switches;
        if saved { self.accounts_saved_read = Some(std::time::Instant::now()); }
        cx.spawn(async move |this, cx| {
            let (list, stamp) = cx.background_spawn(async move {
                let before = crate::accounts::stamp();
                let list = crate::accounts::status(saved);
                // Reading the saved logins may refresh and write them itself: that is no news.
                (list, if saved { crate::accounts::stamp() } else { before })
            }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.accounts_refreshing = false;
                ws.accounts_stamp = Some(stamp);
                // Read before or during a switch: it would show the old account again.
                if ws.account_switching || ws.account_switches != switches {
                    ws.accounts_again = Some(saved || ws.accounts_again == Some(true));
                    if !ws.account_switching { ws.accounts_read_again(cx); }
                    return;
                }
                if ws.accounts_again.is_some() { ws.accounts_read_again(cx); }
                if std::mem::take(&mut ws.accounts_asked) { cx.notify(); }
                // Remember each account's limits while it is the one in use, and give every saved account the
                // last ones known, so switching can be chosen by what is left.
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                let Some(mut list) = list else { return };
                if saved { ws.accounts_saved_read = Some(std::time::Instant::now()); }
                let mut changed = false;
                for t in &list {
                    // The accounts not in use whose limits aisw read itself just now (`--saved`).
                    for s in t.saved.iter().filter(|s| !s.active && !s.account.is_empty()) {
                        let Some(u) = &s.usage else { continue };
                        let key = format!("{}|{}", t.tool, s.account);
                        let remembered = ws.state.account_limits.get(&key).and_then(|(old, _)| old.week_resets);
                        ws.state.account_limits.insert(key, (u.clone().with_week_reset(None, remembered, now as i64), now));
                        changed = true;
                    }
                    // Keyed like the rows that read it back: by the saved account's own label, which isn't always the one the
                    // tool reports for itself (Codex reports "· Free" for an account it saved as "· Plus").
                    let account = t.saved.iter().find(|s| s.active).map(|s| s.account.as_str()).unwrap_or(&t.account);
                    if let (Some(u), false) = (&t.usage, account.is_empty()) {
                        let key = format!("{}|{}", t.tool, account);
                        // The weekly reset as aisw says it, else the one known before for this account. Not the one in
                        // Codex's own logs: those are of whichever account ran last.
                        let remembered = ws.state.account_limits.get(&key).and_then(|(old, _)| old.week_resets);
                        ws.state.account_limits.insert(key, (u.clone().with_week_reset(None, remembered, now as i64), now));
                        changed = true;
                    }
                }
                // Only the rounds that read the saved accounts say which of them the provider refuses: the others keep
                // what the last one said, and so does an account that round couldn't read (the provider said nothing,
                // or asked to wait).
                for t in list.iter_mut() {
                    let Some(old) = ws.accounts.iter().find(|o| o.tool == t.tool) else { continue };
                    t.keep_refusals(old, saved);
                }
                for t in list.iter_mut() {
                    let tool = t.tool.clone();
                    for s in t.saved.iter_mut() {
                        if let Some((u, at)) = ws.state.account_limits.get(&format!("{tool}|{}", s.account)) { s.usage = Some(u.clone()); s.as_of = Some(*at); }
                    }
                }
                if changed { ws.save_state(); }
                if ws.accounts != list { ws.accounts = list; cx.notify(); }
                if ws.state.settings.auto_switch_accounts { ws.auto_switch_accounts(cx); }
            });
        }).detach();
    }

    /// `aisw <tool> <profile>`: the tool's running sessions go on with the new account. Limits are read again
    /// after, and the phone is told. Chosen by a person: it stays until its limit is used up.
    pub(crate) fn switch_account(&mut self, tool: String, profile: String, cx: &mut Context<Self>) {
        self.account_chosen.insert(tool.clone(), profile.clone());
        self.start_switch(tool, profile, cx);
    }

    /// The accounts again, as asked while they couldn't be read.
    fn accounts_read_again(&mut self, cx: &mut Context<Self>) {
        if let Some(saved) = self.accounts_again.take() { self.refresh_accounts_with(saved, cx); }
    }

    fn start_switch(&mut self, tool: String, profile: String, cx: &mut Context<Self>) {
        // Another one is under way: this one follows it (the last asked for, when there are more).
        if self.account_switching {
            if self.account_switch_to.as_ref() != Some(&(tool.clone(), profile.clone())) { self.account_next = Some((tool, profile)); } else { self.account_next = None; }
            return;
        }
        self.account_switching = true;
        self.account_switches += 1;
        self.account_switch_to = Some((tool.clone(), profile.clone()));
        self.account_pick = false;
        cx.notify();
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let (t, p) = (tool.clone(), profile.clone());
            let r = cx.background_spawn(async move { crate::accounts::switch(&t, &p) }).await;
            super::upd(&this, handle, cx, move |ws, window, cx| {
                ws.account_switching = false;
                ws.account_switch_to = None;
                ws.account_switches += 1;
                match r {
                    Ok(()) => {
                        if let Some(t) = ws.accounts.iter_mut().find(|t| t.tool == tool) { t.switched_to(&profile); }
                        // Codex reads its login only when it starts: its tabs start again in their conversations.
                        let (now, later) = ws.restart_after_switch(&tool, window, cx);
                        let name = super::notifications::agent_name(&tool);
                        let mut text = format!("{name}: switched to {profile}");
                        if now > 0 { text += &format!(" · {now} tab{} restarted in {}", if now == 1 { "" } else { "s" }, if now == 1 { "its conversation" } else { "their conversations" }); }
                        if later > 0 { text += &format!(" · {later} at work restart{} when done", if later == 1 { "s" } else { "" }); }
                        crate::ui::toast(text.clone(), cx);
                        if let Some(tx) = &ws.companion_tx { let _ = tx.unbounded_send(Up::Note { text }); }
                    }
                    Err(e) => {
                        ws.account_chosen.remove(&tool);
                        crate::ui::toast(format!("Couldn't switch: {e}"), cx);
                        if let Some(tx) = &ws.companion_tx { let _ = tx.unbounded_send(Up::Note { text: format!("Couldn't switch: {e}") }); }
                    }
                }
                if let Some((tool, profile)) = ws.account_next.take() { ws.start_switch(tool, profile, cx); }
                // As it is now, whether it went well or not.
                else { ws.accounts_again = Some(ws.accounts_again == Some(true)); ws.accounts_read_again(cx); }
                cx.notify();
            });
        }).detach();
    }
}

/// The pairing link as a QR code, drawn as squares.
pub(crate) fn qr_code(link: &str, p: &Palette) -> AnyElement {
    let Ok(code) = qrcode::QrCode::with_error_correction_level(link.as_bytes(), qrcode::EcLevel::M) else { return div().into_any_element() };
    let n = code.width();
    let colors: Vec<bool> = code.to_colors().into_iter().map(|c| c == qrcode::Color::Dark).collect();
    let cell = (220. / n as f32).floor().max(2.);
    let size = cell * n as f32;
    let (dark, light) = (p.text, p.card);
    v_flex().p(px(12.)).rounded(px(10.)).bg(light).border_1().border_color(p.border)
        .child(canvas(|_, _, _| {}, move |b, _, window, _| {
            for (i, is_dark) in colors.iter().enumerate() {
                if !*is_dark { continue; }
                let (x, y) = ((i % n) as f32, (i / n) as f32);
                let origin = point(b.origin.x + px(x * cell), b.origin.y + px(y * cell));
                window.paint_quad(fill(Bounds::new(origin, gpui::size(px(cell), px(cell))), dark));
            }
        }).w(px(size)).h(px(size)))
        .into_any_element()
}

// ───────────────────────────── the project page ─────────────────────────────

impl Workspace {
    /// Reads a project's git and deploy picture in the background and sends it to the phone.
    pub(crate) fn companion_inspect(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        let Some(known) = self.known.iter().find(|k| k.root == root || k.worktrees.contains(&root)).cloned() else { return };
        let name = known.name.clone();
        let base = self.state.base_branch.get(&root.display().to_string()).cloned();
        let deploys: Vec<crate::deploy::Target> = self.deploys.get(&root).cloned().unwrap_or_default();
        let gh = self.github.get(&root).cloned();
        let Some(tx) = self.companion_tx.clone() else { return };
        cx.spawn(async move |_, cx| {
            let detail = cx.background_spawn(async move { project_detail(&root, &name, base, deploys, gh) }).await;
            let _ = tx.unbounded_send(Up::Project(detail));
        }).detach();
    }

    /// A git, PR, worktree, deploy or server command from the phone; the page is read again when it is done.
    pub(crate) fn companion_git(&mut self, root: PathBuf, action: String, arg: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(tx) = self.companion_tx.clone() else { return };
        let Some(key) = self.known.iter().find(|k| k.root == root || k.worktrees.contains(&root)).map(|k| k.key.clone()) else { return };
        let say = |tx: &mpsc::UnboundedSender<Up>, text: String| { let _ = tx.unbounded_send(Up::Note { text }); };
        match action.as_str() {
            "switch_worktree" => { self.choose_worktree(key, PathBuf::from(arg), cx); self.companion_inspect(root, cx); return; }
            "new_worktree" => { self.new_worktree(key, window, cx); return; }
            "deploy" => {
                let (id, label) = arg.split_once('|').map(|(a, b)| (a.to_string(), b.to_string())).unwrap_or((arg.clone(), String::new()));
                let Some(t) = self.deploys.get(&root).and_then(|list| list.iter().find(|t| t.id == id)).cloned() else { say(&tx, "That deploy target is gone".into()); return };
                let Some(c) = t.commands.iter().find(|c| c.label == label).or_else(|| t.commands.iter().find(|c| c.primary)).cloned() else { return };
                self.select_project(key, cx);
                self.run_command(t.dir.clone(), c, t.name.clone(), window, cx);
                return;
            }
            "stop_server" => { if let Ok(pid) = arg.parse::<u32>() { crate::servers::stop(pid); say(&tx, "Stopping…".into()); } let r = root.clone(); cx.spawn(async move |this, cx| { cx.background_executor().timer(std::time::Duration::from_millis(800)).await; let _ = this.update(cx, |ws, cx| ws.companion_inspect(r, cx)); }).detach(); return; }
            _ => {}
        }
        let what = action.clone();
        let _ = tx.unbounded_send(Up::Busy { root: root.display().to_string(), what: what.clone(), done: false });
        let base = self.state.base_branch.get(&root.display().to_string()).cloned();
        let commit = self.commit_op(vec![], &arg, action == "commit_push");
        let r = root.clone();
        cx.spawn(async move |this, cx| {
            let result: anyhow::Result<String> = cx.background_spawn(async move {
                use crate::git;
                let all_paths = || -> Vec<PathBuf> { git::changes(&r).unwrap_or_default().iter().map(|c| r.join(&c.path)).collect() };
                match what.as_str() {
                    "stage_all" => git::stage(&r, &all_paths()).map(|_| "Staged".into()),
                    "unstage_all" => git::unstage(&r, &all_paths()).map(|_| "Unstaged".into()),
                    "discard_all" => git::discard(&r, &all_paths()).map(|_| "Changes discarded".into()),
                    "commit" | "commit_push" => { if arg.trim().is_empty() { anyhow::bail!("A commit needs a message"); } let paths = all_paths(); let op = commit; op(&r).map(|_| if what == "commit_push" { "Committed and pushed".into() } else { "Committed".into() }).and_then(|m: String| { let _ = paths; Ok(m) }) }
                    "push" => git::commit_and_push(&r, &[], "", true).or_else(|_| crate::git::push_only(&r)).map(|_| "Pushed".into()),
                    "fetch" => { git::fetch_quietly(&r); Ok("Fetched".into()) }
                    "update" => { let b = base.unwrap_or_else(|| git::default_branch(&r)); git::update_branch(&r, &b) }
                    "create_pr" => { let b = base.unwrap_or_else(|| git::default_branch(&r)); let title = if arg.trim().is_empty() { git::branch(&r).unwrap_or_else(|| "Changes".into()) } else { arg.trim().to_string() }; crate::github::create_pr(&r, &b, &title, "", false).map_err(|e| anyhow::anyhow!(e)) }
                    "ready_pr" => { let n: u64 = arg.trim().parse().map_err(|_| anyhow::anyhow!("Which pull request?"))?; crate::github::ready_pr(&r, n).map_err(|e| anyhow::anyhow!(e)) }
                    "merge" => { let (n, m) = arg.split_once('|').ok_or_else(|| anyhow::anyhow!("Which pull request?"))?; let n: u64 = n.trim().parse()?; crate::github::merge_pr(&r, n, m.trim()).map_err(|e| anyhow::anyhow!(e)) }
                    "switch_branch" => git::switch_branch(&r, arg.trim()),
                    other => anyhow::bail!("Unknown command {other}"),
                }
            }).await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(tx) = &ws.companion_tx {
                    let _ = tx.unbounded_send(Up::Busy { root: root.display().to_string(), what: action.clone(), done: true });
                    match &result { Ok(m) => { let _ = tx.unbounded_send(Up::Note { text: m.lines().next().unwrap_or("Done").to_string() }); } Err(e) => { let _ = tx.unbounded_send(Up::Note { text: format!("{e}") }); } }
                }
                if ws.current().is_some_and(|p| p.root == root) { ws.refresh_git(cx); }
                ws.github_due(&root, cx);
                ws.companion_inspect(root, cx);
            });
        }).detach();
    }
}

fn project_detail(root: &Path, name: &str, base: Option<String>, deploys: Vec<crate::deploy::Target>, gh: Option<crate::github::Snapshot>) -> crate::companion::ProjectDetail {
    use crate::companion::*;
    use crate::git;
    let (status, changes) = git::status_and_changes(root).unwrap_or_else(|_| (git::RepoStatus { branch: None, upstream: None, has_remote: false, pr_url: None, ahead: 0, behind: 0, staged: 0, unstaged: 0, untracked: 0, conflicts: 0 }, vec![]));
    let branch = status.branch.clone().unwrap_or_default();
    let base = base.unwrap_or_else(|| git::default_branch(root));
    let wts = git::worktrees(root);
    let worktrees = wts.iter().map(|w| WorktreeInfo { path: w.path.display().to_string(), name: w.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), branch: w.branch.clone().unwrap_or_default(), main: w.main, current: w.path == root }).collect();
    let unpushed = git::unpushed(root).unwrap_or_default();
    let commits = git::log(root, 12).unwrap_or_default().into_iter().map(|c| CommitInfo { pushed: !unpushed.contains(&c.hash), short: c.short, subject: c.subject, when: c.when }).collect();
    let gh = gh.filter(|g| g.error.is_none());
    let pr = gh.as_ref().and_then(|g| g.pr_for(&branch)).map(|p| PrInfo {
        number: p.number, title: p.title.clone(), url: p.url.clone(), draft: p.draft,
        checks: p.checks.as_ref().map(|c| format!("{:?}", c.state).to_lowercase()).unwrap_or_default(),
        checks_name: p.checks.as_ref().map(|c| c.name.clone()).unwrap_or_default(),
        merge_state: p.merge_state.clone(), review: format!("{:?}", p.review).to_lowercase() });
    let merged = pr.is_none() && gh.as_ref().is_some_and(|g| g.merged_for(&branch).is_some());
    let merge_methods = gh.as_ref().map(|g| { let m = &g.merge_methods; let mut v = vec![]; if m.squash { v.push("squash".to_string()); } if m.merge { v.push("merge".to_string()); } if m.rebase { v.push("rebase".to_string()); } v }).unwrap_or_default();
    let deploys = deploys.iter().map(|t| DeployInfo { id: t.id.clone(), name: t.name.clone(), kind: format!("{:?}", t.kind), commands: t.commands.iter().map(|c| DeployCommand { label: c.label.clone(), command: c.command.clone(), production: c.production, primary: c.primary }).collect() }).collect();
    let servers = crate::servers::scan().servers.into_iter().filter(|s| s.root.as_deref().is_some_and(|r| r == root) || s.cwd.as_deref().is_some_and(|c| c.starts_with(root)))
        .map(|s| ServerInfo { pid: s.pid, port: s.port, name: s.name, command: s.command, uptime: s.uptime }).collect();
    ProjectDetail {
        root: root.display().to_string(), name: name.to_string(), branch, behind_base: git::behind_base(root, &base), base,
        worktrees, ahead: status.ahead, behind: status.behind, staged: status.staged, unstaged: status.unstaged, untracked: status.untracked, conflicts: status.conflicts,
        has_remote: status.has_remote, has_upstream: status.upstream.is_some(),
        changes: changes.iter().map(|c| ChangeInfo { path: c.path.clone(), status: c.status.to_string(), staged: c.staged }).collect(),
        pr, merged, commits, deploys, servers, merge_methods, web_url: git::web_url(root),
    }
}

/// The newest turns holding `max` that aren't tool calls, with the tool calls among them.
fn last_bubbles(mut msgs: Vec<crate::transcript::ChatMsg>, max: usize) -> Vec<crate::transcript::ChatMsg> {
    let mut seen = 0;
    let mut from = 0;
    for (i, m) in msgs.iter().enumerate().rev() {
        if m.role != "tool" { seen += 1; if seen > max { from = i + 1; break; } }
    }
    msgs.split_off(from)
}

#[cfg(test)]
mod bubble_tests {
    use crate::transcript::ChatMsg;
    #[test]
    fn tool_calls_do_not_push_prompts_out() {
        let mut v = vec![ChatMsg::new("user", "old"), ChatMsg::new("user", "ask")];
        v.extend((0..100).map(|i| ChatMsg::new("tool", format!("t{i}"))));
        v.push(ChatMsg::new("assistant", "done"));
        let out = super::last_bubbles(v, 2);
        assert_eq!(out.first().unwrap().text, "ask");
        assert_eq!(out.len(), 102);
    }
}
