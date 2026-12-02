//! Welcome and setup: shown on the first launch when there are no projects yet, and from the title bar's ⋯
//! menu any time. A short hero with what Parcel does, then four steps in order: projects, servers, appearance,
//! AI agents; each can be skipped.
use super::*;
use super::theme::Palette;
use super::view::Tipped as _;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

impl Workspace {
    /// Opens several project folders at once.
    pub(crate) fn open_folders(&mut self, cx: &mut Context<Self>) { self.prompt_folders(true, "Add Projects", cx); }

    /// Closes the first-run setup (and remembers it was done).
    pub(crate) fn finish_welcome(&mut self, cx: &mut Context<Self>) {
        self.setup_open = false;
        self.welcome_open = false;
        self.state.settings.onboarded = true;
        self.save_state();
        if let Some((root, name)) = self.current().map(|p| (p.root.clone(), p.name.clone())) { self.open_home(root, name, cx); }
        cx.notify();
    }

    /// How much of the setup is done: (done, of).
    pub(crate) fn setup_progress(&self) -> (usize, usize) {
        let servers = self.globals.len() + self.projects.iter().map(|p| p.connections.len()).sum::<usize>();
        let agents = self.cli_tools.iter().any(|t| t.key != "ssh");
        ([!self.projects.is_empty(), servers > 0, true, agents].iter().filter(|d| **d).count(), 4)
    }

    /// The welcome page (the house button): a start page like other editors' — open something, pick up a
    /// recent project, get back to an agent — with setup a click away while it isn't finished.
    /// Welcome · Dashboard · Setup, above all three pages, to go between them.
    fn page_tabs(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let this = cx.entity().downgrade();
        let active = if self.setup_open { 2 } else { self.start_page.min(1) };
        h_flex().w_full().justify_center().child(super::view::underline_tabs("welcome-tabs", &["Welcome", "Dashboard", "Setup"], active, self.ui_size(), p, window, cx,
            move |i, _, cx| { let _ = this.update(cx, |ws, cx| {
                ws.setup_open = i == 2;
                ws.welcome_open = i < 2;
                if i < 2 { ws.start_page = i; }
                if i == 1 { ws.load_dashboard(cx); }
                cx.notify();
            }); })).into_any_element()
    }

    /// Reads every known project's git state, goal and notes in the background, for the Dashboard.
    pub(crate) fn load_dashboard(&mut self, cx: &mut Context<Self>) {
        if self.dash_loading { return; }
        self.dash_loading = true;
        let roots: Vec<PathBuf> = { let mut r: Vec<PathBuf> = self.known.iter().map(|k| k.root.clone()).collect(); r.sort(); r.dedup(); r };
        cx.spawn(async move |this, cx| {
            let found: HashMap<PathBuf, DashProject> = cx.background_spawn(async move {
                roots.into_iter().filter(|r| r.is_dir()).map(|r| {
                    let git = r.join(".git").exists().then(|| crate::git::status(&r).ok()).flatten();
                    let d = DashProject { git, goal: crate::goal::load(&r), notes: crate::notes::load(&r) };
                    (r, d)
                }).collect()
            }).await;
            let _ = this.update(cx, |ws, cx| { ws.dash = found; ws.dash_loading = false; cx.notify(); });
        }).detach();
    }

    /// The Dashboard: what needs you across every workspace, then goals, deploys, to-dos and git, each with the
    /// projects it concerns. A row opens its project.
    pub(super) fn render_dashboard(&self, p: &Palette, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let today = crate::usage::today();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let acts = self.activities(cx);
        // One entry per folder, the first workspace that has it.
        let mut projects: Vec<&KnownProject> = vec![];
        for k in &self.known { if !projects.iter().any(|x| x.root == k.root) { projects.push(k); } }
        let name_of = |dir: &Path| projects.iter().filter(|k| dir.starts_with(&k.root)).max_by_key(|k| k.root.as_os_str().len()).map(|k| (k.key.clone(), k.name.clone()));
        let open = |key: String| move |ws: &mut Workspace, _: &ClickEvent, _: &mut Window, cx: &mut Context<Workspace>| { ws.welcome_open = false; ws.deck_switch(key.clone(), None, cx); };
        let row = |id: SharedString| h_flex().id(id).min_h(px(34.)).px_2().mx(px(-8.)).gap_2p5().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover));
        let panel = |title: &str, hint: String| v_flex().p_4().gap_1().rounded(px(12.)).border_1().border_color(p.border).bg(p.card)
            .child(h_flex().pb_1p5().gap_2().items_baseline()
                .child(div().text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title.to_string()))
                .child(div().text_size(px(small)).text_color(p.faint).child(hint)));
        let empty = |t: &str| div().py_1().text_size(px(small)).text_color(p.faint).child(t.to_string());

        // Needs you: what to act on first, most urgent first. (severity, icon, colour, text, project key)
        let mut attention: Vec<(u8, IconName, Hsla, String, Option<String>, Option<Activity>)> = vec![];
        for a in acts.iter().filter(|a| a.agent.is_some() && a.state == 1) {
            attention.push((0, IconName::MessageCircle, p.warning, format!("{} is waiting for you · {}", crate::ui::notifications::agent_name(a.agent.as_deref().unwrap_or_default()), a.title), a.project.clone(), Some(a.clone())));
        }
        for k in &projects {
            let Some(d) = self.dash.get(&k.root) else { continue };
            if let Some(g) = d.git.as_ref().filter(|g| g.conflicts > 0) {
                attention.push((0, IconName::GitMerge, p.danger, format!("{}: {} conflicted file{}", k.name, g.conflicts, if g.conflicts == 1 { "" } else { "s" }), Some(k.key.clone()), None));
            }
            if let Some(goal) = d.goal.as_ref().filter(|g| g.is_open()) {
                if let Some(left) = goal.due.as_deref().and_then(|due| crate::goal::days_between(&today, due)) {
                    if left < 0 { attention.push((1, IconName::Goal, p.danger, format!("{}: goal overdue by {} day{} · {}", k.name, -left, if left == -1 { "" } else { "s" }, goal.title), Some(k.key.clone()), None)); }
                    else if left <= 2 { attention.push((2, IconName::Goal, p.warning, format!("{}: goal due {} · {}", k.name, if left == 0 { "today".to_string() } else { format!("in {left} day{}", if left == 1 { "" } else { "s" }) }, goal.title), Some(k.key.clone()), None)); }
                }
            }
        }
        // The last deploy of each place failed.
        let mut last_deploy: Vec<&crate::store::RunRecord> = vec![];
        for r in self.state.run_history.iter().filter(|r| r.deploy).rev() { if !last_deploy.iter().any(|x| x.dir == r.dir && x.label == r.label) { last_deploy.push(r); } }
        for r in last_deploy.iter().filter(|r| r.code.is_some_and(|c| c != 0) && now.saturating_sub(r.started) < 7 * 86_400) {
            let (key, name) = name_of(&r.dir).unzip();
            attention.push((1, IconName::Rocket, p.danger, format!("{}: {} failed {}", name.unwrap_or_default(), r.label, super::view::ago(r.started)), key, None));
        }
        attention.sort_by_key(|a| a.0);
        let mut needs = panel("Needs you", if attention.is_empty() { String::new() } else { attention.len().to_string() });
        if attention.is_empty() { needs = needs.child(empty("Nothing waiting: no agent asks for you, no conflicts, no failed deploys, no goal due.")); }
        for (i, (_, icon, color, text, key, act)) in attention.into_iter().take(8).enumerate() {
            let el = row(SharedString::from(format!("dash-need-{i}")))
                .child(Icon::new(icon).size(px(14.)).text_color(color))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(text))
                .child(Icon::new(IconName::ChevronRight).size(px(12.)).text_color(p.faint));
            needs = needs.child(match (act, key) {
                (Some(a), _) => el.on_click(cx.listener(move |ws, _, w, cx| { ws.welcome_open = false; ws.open_activity(&a, w, cx); })).into_any_element(),
                (None, Some(k)) => el.on_click(cx.listener(open(k))).into_any_element(),
                _ => el.into_any_element(),
            });
        }

        // Goals: progress, days left and spend against the budget.
        let mut goals = panel("Goals", String::new());
        let mut any_goal = false;
        for (i, k) in projects.iter().enumerate() {
            let Some(goal) = self.dash.get(&k.root).and_then(|d| d.goal.as_ref()).filter(|g| g.is_open()) else { continue };
            any_goal = true;
            let items: Vec<&crate::goal::Item> = if goal.checks.is_empty() { goal.steps.iter().collect() } else { goal.checks.iter().collect() };
            let done = items.iter().filter(|x| x.done).count();
            let frac = if items.is_empty() { 0. } else { done as f32 / items.len() as f32 };
            let left = goal.due.as_deref().and_then(|due| crate::goal::days_between(&today, due));
            let spent = goal.started.as_deref().and_then(|s| crate::goal::days_between(s, &today)).map(|d| self.usage.as_ref().map(|u| u.daily((d.max(0) + 1) as usize, Some(&k.root), &today).iter().map(|(_, v)| v).sum::<f64>()).unwrap_or(0.));
            let color = match left { Some(l) if l < 0 => p.danger, Some(l) if l <= 2 => p.warning, _ => p.success };
            goals = goals.child(v_flex().id(("dash-goal", i)).py_1p5().px_2().mx(px(-8.)).gap_1().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(h_flex().gap_2()
                    .child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child(k.name.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(goal.title.clone()))
                    .child(div().flex_shrink_0().text_size(px(small)).text_color(color).child(match left { Some(l) if l < 0 => format!("{} d late", -l), Some(0) => "today".into(), Some(l) => format!("{l} d left"), None => String::new() })))
                .child(h_flex().gap_2()
                    .child(div().flex_1().h(px(4.)).rounded_full().bg(p.hover_strong).child(div().h_full().rounded_full().bg(color).w(relative(frac))))
                    .child(div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(format!("{done}/{}", items.len())))
                    .when_some(spent.filter(|s| *s >= 0.01), |d, s| d.child(div().flex_shrink_0().text_size(px(small)).text_color(if goal.budget.is_some_and(|b| s > b) { p.danger } else { p.faint })
                        .child(match goal.budget { Some(b) => format!("{} of {}", super::usage_view::money(s), super::usage_view::money(b)), None => super::usage_view::money(s) }))))
                .on_click(cx.listener(open(k.key.clone()))));
        }
        if !any_goal { goals = goals.child(empty("No open goals. Set one on a project's page (Goals, ⌥⌘G).")); }

        // Deploys: the latest runs and how they ended.
        let deploys: Vec<&crate::store::RunRecord> = self.state.run_history.iter().filter(|r| r.deploy).rev().take(7).collect();
        let mut dep = panel("Deploys", String::new());
        if deploys.is_empty() { dep = dep.child(empty("No deploys yet. Deploy from a project's page or the ship button.")); }
        for (i, r) in deploys.into_iter().enumerate() {
            let (key, name) = name_of(&r.dir).unzip();
            let (icon, color) = match r.code { Some(0) => (IconName::CircleCheck, p.success), Some(_) => (IconName::CircleX, p.danger), None => (IconName::CircleDot, p.faint) };
            let el = row(SharedString::from(format!("dash-dep-{i}")))
                .child(Icon::new(icon).size(px(14.)).text_color(color))
                .child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child(name.unwrap_or_default()))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(r.label.clone()))
                .child(div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(super::view::ago(r.started)));
            dep = dep.child(match key { Some(k) => el.on_click(cx.listener(open(k))).into_any_element(), None => el.into_any_element() });
        }

        // To-dos: open items per project, the first ones by name.
        let mut todos = panel("To-dos", String::new());
        let mut any_todo = false;
        for (i, k) in projects.iter().enumerate() {
            let Some(n) = self.dash.get(&k.root).and_then(|d| d.notes.as_ref()).filter(|n| n.open_todos() > 0) else { continue };
            any_todo = true;
            let first: Vec<String> = n.todos.iter().filter(|t| !t.done).take(2).map(|t| t.text.clone()).collect();
            todos = todos.child(v_flex().id(("dash-todo", i)).py_1p5().px_2().mx(px(-8.)).rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(h_flex().gap_2().child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child(k.name.clone()))
                    .child(div().text_size(px(small)).text_color(p.muted).child(format!("{} open", n.open_todos()))))
                .children(first.into_iter().map(|t| div().pl_2().truncate().text_size(px(small)).text_color(p.faint).child(format!("· {t}"))))
                .on_click(cx.listener(open(k.key.clone()))));
        }
        if !any_todo { todos = todos.child(empty("No open to-dos. Add them on a project's Notes page (⇧⌘N).")); }

        // Git: what's waiting to be committed, pushed or pulled.
        let mut gitp = panel("Git", if self.dash_loading && self.dash.is_empty() { "reading…".into() } else { String::new() });
        let mut any_git = false;
        for (i, k) in projects.iter().enumerate() {
            let Some(g) = self.dash.get(&k.root).and_then(|d| d.git.as_ref()).filter(|g| !g.clean() || g.ahead > 0 || g.behind > 0) else { continue };
            any_git = true;
            let n = g.staged + g.unstaged + g.untracked;
            gitp = gitp.child(row(SharedString::from(format!("dash-git-{i}")))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(k.name.clone()))
                .child(div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(g.branch.clone().unwrap_or_default()))
                .when(n > 0, |d| d.child(div().flex_shrink_0().text_size(px(small)).text_color(p.ship_text).child(format!("{n} change{}", if n == 1 { "" } else { "s" }))))
                .when(g.ahead > 0, |d| d.child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child(format!("↑{}", g.ahead))))
                .when(g.behind > 0, |d| d.child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child(format!("↓{}", g.behind))))
                .on_click(cx.listener(open(k.key.clone()))));
        }
        if !any_git && !self.dash.is_empty() { gitp = gitp.child(empty("Everything is committed and pushed.")); }

        let wide = self.viewport_w.get() >= px(900.);
        let grid = div().grid().grid_cols(if wide { 2 } else { 1 }).gap(px(12.)).child(goals).child(dep).child(todos).child(gitp);
        v_flex().gap_3().child(needs).child(grid).into_any_element()
    }

    pub(super) fn render_start(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let narrow = self.viewport_w.get() < px(760.);
        let section = |t: &str| div().pb_1p5().text_size(px((ui - 1.5).max(10.))).font_weight(FontWeight::MEDIUM).text_color(p.faint).child(t.to_string());
        let action = |id: &'static str, icon: IconName, label: &str, keys: &str| h_flex().id(id).h(px(32.)).px_2().mx(px(-8.)).gap_2p5().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(Icon::new(icon).size(px(15.)).text_color(p.accent))
            .child(div().flex_1().text_size(px(ui)).text_color(p.text).child(label.to_string()))
            .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(keys.to_string()));
        let close = |ws: &mut Workspace| { ws.welcome_open = false; };

        // Left: who we are, and what to start with.
        let left = v_flex().w(if narrow { relative(1.) } else { px(260.).into() }).flex_shrink_0().gap_6()
            .child(h_flex().gap_3()
                .child(super::view::logo(44.))
                .child(v_flex()
                    .child(div().text_size(px(ui + 8.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Parcel"))
                    .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(format!("Version {}", crate::update::VERSION)))))
            .child(v_flex()
                .child(section("Start"))
                .child(action("home-open", IconName::FolderOpen, "Open folder…", "⌘O").on_click(cx.listener(move |ws, _, _, cx| { close(ws); ws.open_folder(cx); })))
                .child(action("home-server", IconName::Server, "Add a server…", "⌘N").on_click(cx.listener(move |ws, _, w, cx| { close(ws); form::open(ws, None, None, w, cx); })))
                .child(action("home-import", IconName::Download, "Import connections…", "").on_click(cx.listener(move |ws, _, w, cx| { close(ws); ws.import_connections(w, cx); })))
                .child(action("home-agent", IconName::SquareTerminal, "New tab…", "").on_click(cx.listener(move |ws, _, _, cx| { close(ws); ws.new_menu = true; ws.new_menu_at = None; cx.notify(); }))))
            .child(v_flex()
                .child(section("More"))
                .child(action("home-settings", IconName::Settings, "Settings", "⌘,").on_click(cx.listener(move |ws, _, w, cx| { close(ws); ws.toggle_settings(w, cx); })))
                .child(action("home-setup", IconName::ListChecks, "Setup", "").on_click(cx.listener(|ws, _, _, cx| { ws.welcome_open = false; ws.setup_open = true; cx.notify(); }))));

        // Right: recent projects across workspaces, then agents that are running or waiting.
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let mut recent: Vec<&KnownProject> = self.known.iter().collect();
        recent.sort_by_key(|k| std::cmp::Reverse(self.state.activity.get(&k.root.display().to_string()).copied().unwrap_or(0)));
        recent.dedup_by(|a, b| a.root == b.root);
        let mut list = v_flex().child(section("Recent"));
        if recent.is_empty() {
            list = list.child(div().py_2().text_size(px(ui - 1.)).text_color(p.faint).child("Projects you open show here."));
        }
        for (i, k) in recent.into_iter().take(8).enumerate() {
            let key = k.key.clone();
            let hue = theme::hue_for(&k.name);
            let path = k.root.display().to_string().replacen(&home, "~", 1);
            list = list.child(h_flex().id(("home-recent", i)).h(px(46.)).px_2().mx(px(-8.)).gap_3().rounded(px(8.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(div().size(px(30.)).flex_shrink_0().rounded(px(8.)).flex().items_center().justify_center()
                    .bg(hsla(hue / 360., 0.40, if p.dark { 0.28 } else { 0.90 }, 1.)).text_size(px(ui)).font_weight(FontWeight::SEMIBOLD)
                    .text_color(hsla(hue / 360., 0.50, if p.dark { 0.80 } else { 0.35 }, 1.)).child(k.name.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default()))
                .child(v_flex().flex_1().min_w_0()
                    .child(h_flex().gap_2().child(div().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(k.name.clone()))
                        .when_some(k.branch.clone(), |d, b| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(b))))
                    .child(div().min_w_0().truncate().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(if k.ws_name.is_empty() { path } else { format!("{} · {path}", k.ws_name) })))
                .on_click(cx.listener(move |ws, _, _, cx| { ws.welcome_open = false; ws.deck_switch(key.clone(), None, cx); })));
        }
        let agents: Vec<Activity> = self.activities(cx).into_iter().filter(|a| a.agent.is_some() && a.state < 2).collect();
        let mut right = v_flex().flex_1().min_w_0().gap_6().child(list);
        if !agents.is_empty() {
            let mut col = v_flex().child(section("Agents at work"));
            for (i, a) in agents.into_iter().take(6).enumerate() {
                let waiting = a.state == 1;
                let tool = a.agent.clone().unwrap_or_default();
                col = col.child(h_flex().id(("home-agent-row", i)).h(px(36.)).px_2().mx(px(-8.)).gap_2p5().rounded(px(8.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(cli_icons::tool_icon(&tool, 16., p))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(a.title.clone()))
                    .child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(if waiting { p.warning } else { p.muted }).child(if waiting { "needs you" } else { "working" }))
                    .on_click(cx.listener(move |ws, _, w, cx| { ws.welcome_open = false; ws.open_activity(&a, w, cx); })));
            }
            right = right.child(col);
        }

        // Setup still to finish: one quiet line at the top.
        let (done, of) = self.setup_progress();
        let strip = (!self.state.settings.onboarded || done < of).then(|| h_flex().id("home-setup-strip").w_full().px_3().py_2().gap_2().rounded(px(9.)).cursor_pointer()
            .bg(p.accent.opacity(if p.dark { 0.12 } else { 0.07 })).hover(|d| d.bg(p.accent.opacity(if p.dark { 0.18 } else { 0.11 })))
            .child(Icon::new(IconName::ListChecks).size(px(14.)).text_color(p.accent))
            .child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child("Finish setting up Parcel"))
            .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.muted).child(format!("{done} of {of}")))
            .child(Icon::new(IconName::ChevronRight).size(px(13.)).text_color(p.faint))
            .on_click(cx.listener(|ws, _, _, cx| { ws.welcome_open = false; ws.setup_open = true; cx.notify(); })));

        let rise = |id: &'static str, delay: f32, el: AnyElement| div().w_full().child(el).with_animation(id,
            Animation::new(std::time::Duration::from_secs_f32(0.5 + delay)).with_easing(move |t| { let k = ((t * (0.5 + delay) - delay) / 0.5).clamp(0., 1.); 1. - (1. - k).powi(4) }),
            |d, t| d.opacity(t).relative().top(px(14. * (1. - t)))).into_any_element();
        let body = if self.start_page == 1 { self.render_dashboard(p, window, cx) }
            else if narrow { v_flex().gap_8().child(left).child(right).into_any_element() } else { h_flex().items_start().gap_12().child(left).child(right).into_any_element() };
        div().id("home-scroll").relative().size_full().overflow_y_scroll().overflow_x_hidden()
            .child(div().id("home-close").absolute().top(px(12.)).right(px(16.)).size(px(28.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .tip("Close").child(Icon::new(IconName::X).size(px(15.)).text_color(p.icon))
                .on_click(cx.listener(|ws, _, _, cx| { ws.welcome_open = false; cx.notify(); })))
            .child(v_flex().w_full().max_w(px(if self.start_page == 1 { 1100. } else { 860. })).mx_auto().px_8().pt(px(24.)).pb_10().gap_8()
                .child(self.page_tabs(p, window, cx))
                .children(strip.map(|s| rise("home-strip", 0., s.into_any_element())))
                .child(div().w_full().child(body).with_animation(ElementId::Name(format!("home-body-{}", self.start_page).into()),
                    Animation::new(std::time::Duration::from_millis(400)).with_easing(|t| 1. - (1. - t).powi(4)),
                    |d, t| d.opacity(t).relative().top(px(12. * (1. - t))))))
            .into_any_element()
    }

    pub(super) fn render_welcome(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        // `busy`: the click is being answered (a system dialog on its way): a spinner in the icon's place.
        // One filled button per row; the other action beside it is a ghost (text that gets a fill on hover).
        let button = |id: &'static str, icon: IconName, label: String, primary: bool, busy: bool| h_flex().id(id).h(px(26.)).px_2p5().gap_1p5().rounded(px(7.)).cursor_pointer()
            .when(primary, |d| d.bg(p.text).text_color(p.card).hover(|d| d.opacity(0.88)))
            .when(!primary, |d| d.text_color(p.muted).hover(|d| d.bg(p.hover).text_color(p.text)))
            .child(if busy { super::icons::spinner(13., if primary { p.card } else { p.icon }).into_any_element() } else { Icon::new(icon).size(px(13.)).into_any_element() })
            .child(div().text_size(px(ui - 0.5)).child(label));

        // 1. Projects
        let mut projects = v_flex().gap_2();
        let shown: Vec<&Project> = self.projects.iter().take(6).collect();
        if !shown.is_empty() {
            let mut chips = h_flex().flex_wrap().gap_1p5();
            for pr in &shown { chips = chips.child(div().px_2().py_0p5().rounded(px(6.)).bg(p.hover).text_size(px(ui - 1.5)).text_color(p.text).child(pr.name.clone())); }
            if self.projects.len() > shown.len() { chips = chips.child(div().px_2().py_0p5().text_size(px(ui - 1.5)).text_color(p.faint).child(format!("+{} more", self.projects.len() - shown.len()))); }
            projects = projects.child(chips);
        }
        if self.import_open { projects = projects.child(self.import_panel(cx.entity().downgrade(), p, cx)); }
        projects = projects.child(h_flex().gap_2()
            .child(button("welcome-import-projects", IconName::Download, if self.import_open { "Hide".into() } else { "Import from apps…".into() }, false, false).tip("VS Code, Cursor, JetBrains, Zed, SourceTree, Claude Code, Codex, Local, Herd, or a folder")
                .on_click(cx.listener(|ws, _, _, cx| { ws.import_open = !ws.import_open; if ws.import_open { ws.ensure_import_sources(cx); } cx.notify(); })))
            .child(button("welcome-open", IconName::FolderPlus, if self.projects.is_empty() { "Open folders…".into() } else { "Add more folders…".into() }, true, self.folder_prompt)
            .on_click(cx.listener(|ws, _, _, cx| ws.open_folders(cx)))));

        // 2. Servers
        let servers = self.globals.len() + self.projects.iter().map(|p| p.connections.len()).sum::<usize>();
        let servers_el = v_flex().gap_2()
            .when(servers > 0, |d| d.child(div().text_size(px(ui - 1.)).text_color(p.muted).child(format!("{servers} server{} set up so far.", if servers == 1 { "" } else { "s" }))))
            .child(h_flex().gap_2()
                .child(button("welcome-import", IconName::Download, "Import from another app…".into(), false, false).tip("FileZilla, Transmit, Cyberduck, WinSCP, VS Code SFTP")
                    .on_click(cx.listener(|ws, _, w, cx| ws.import_connections(w, cx))))
                .child(button("welcome-add-server", IconName::Plus, "Add a server".into(), true, false)
                    .on_click(cx.listener(|ws, _, w, cx| form::open(ws, None, None, w, cx)))));

        // 3. Appearance
        let mode = self.state.settings.theme_mode.clone();
        let chosen = match mode.as_str() { "light" => 0, "dark" => 1, _ => 2 };
        let this = cx.entity().downgrade();
        let appearance = metrics::segmented("welcome-theme", &["Light", "Dark", "System"], chosen, ui - 1., p, window, cx, move |i, w, cx| {
            let _ = this.update(cx, |ws, cx| ws.set_theme_mode(["light", "dark", "system"][i], w, cx));
        });

        // 4. AI agents: the ones found, as icons; nothing moves.
        let found: Vec<_> = self.cli_tools.iter().filter(|t| t.key != "ssh").cloned().collect();
        let bypass = self.state.settings.bypass_permissions;
        let agents = v_flex().gap_2()
            .child(if found.is_empty() {
                div().text_size(px(ui - 1.)).text_color(p.faint).child("None found yet. Install Claude Code, Codex or Antigravity and they appear in the tab bar's + menu.").into_any_element()
            } else {
                h_flex().flex_wrap().gap_2().children(found.iter().take(12).map(|t| div().id(SharedString::from(format!("welcome-agent-{}", t.key))).size(px(36.)).rounded(px(9.)).bg(p.hover).flex().items_center().justify_center()
                    .tip(t.name.clone()).child(cli_icons::tool_icon(&t.command, 20., p)))).into_any_element()
            })
            .child(h_flex().id("welcome-bypass").gap_2().cursor_pointer()
                .child(div().size(px(14.)).flex_shrink_0().rounded(px(4.)).border_1().border_color(p.border_strong)
                    .when(bypass, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(10.)).text_color(gpui::white()))))
                .child(div().text_size(px(ui - 1.)).text_color(p.text).child("Start agents without permission prompts"))
                .on_click(cx.listener(|ws, _, _, cx| ws.toggle_bypass_permissions(cx))));

        // One clear path: a checklist where each step says whether it's done, and the next one to do stands out.
        let servers_count = servers;
        let steps: [(bool, &str, &str, AnyElement); 4] = [
            (!self.projects.is_empty(), "Add your projects", "The folders you work in. Parcel finds their apps, servers, deploys and git.", projects.into_any_element()),
            (servers_count > 0, "Connect a server", "Optional: where your files go (SFTP, SSH, FTP, WebDAV). Projects with .vscode/sftp.json already have theirs.", servers_el.into_any_element()),
            (true, "Pick a look", "Light, dark, or the system's.", appearance),
            (!found.is_empty(), "Your coding agents", "Found on this computer and ready in new tabs.", agents.into_any_element()),
        ];
        let next = steps.iter().position(|s| !s.0);
        let mut list = v_flex().rounded(px(12.)).border_1().border_color(p.border).bg(p.card).overflow_hidden();
        for (i, (done, title, blurb, body)) in steps.into_iter().enumerate() {
            let current = next == Some(i);
            // The first and last rows take the card's corners themselves (clipping is square), so a highlighted
            // one follows the card's rounding.
            list = list.child(h_flex().items_start().gap_3().px_4().py_3p5().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .when(i == 0, |d| d.rounded_t(px(11.))).when(i + 1 == 4, |d| d.rounded_b(px(11.)))
                .when(current, |d| d.bg(p.accent.opacity(if p.dark { 0.08 } else { 0.05 })))
                .child(div().mt(px(1.)).size(px(22.)).flex_shrink_0().rounded_full().flex().items_center().justify_center()
                    .when(done, |d| d.bg(p.success).child(Icon::new(IconName::Check).size(px(12.)).text_color(gpui::white())))
                    .when(!done, |d| d.border_1().border_color(if current { p.accent } else { p.border_strong }).text_size(px(ui - 2.)).text_color(if current { p.accent } else { p.muted }).child((i + 1).to_string())))
                .child(v_flex().flex_1().min_w_0().gap_2()
                    .child(v_flex().gap_0p5()
                        .child(div().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title.to_string()))
                        .child(div().text_size(px(ui - 1.)).text_color(p.muted).child(blurb.to_string())))
                    .child(body)));
        }

        // Opening like a splash: the header rises in, then the checklist.
        let rise = |id: &'static str, delay: f32, el: AnyElement| div().w_full().child(el).with_animation(id,
            Animation::new(std::time::Duration::from_secs_f32(0.6 + delay)).with_easing(move |t| {
                let total = 0.6 + delay;
                let k = ((t * total - delay) / 0.6).clamp(0., 1.);
                1. - (1. - k).powi(4)
            }),
            |d, t| d.opacity(t).relative().top(px(20. * (1. - t)))).into_any_element();
        let ready = !self.projects.is_empty();
        let header = v_flex().items_center().gap_2()
            .child(super::view::logo(64.))
            .child(div().text_size(px(ui + 12.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Welcome to Parcel"))
            .child(div().text_size(px(ui)).text_color(p.muted).text_center().child("Your projects, servers, deploys and coding agents in one place. Three short steps and you're set."));
        div().id("welcome-scroll").relative().size_full().overflow_y_scroll().overflow_x_hidden().track_scroll(&self.welcome_scroll)
            .child(div().id("welcome-close").absolute().top(px(12.)).right(px(16.)).size(px(28.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .tip("Close").child(Icon::new(IconName::X).size(px(15.)).text_color(p.icon))
                .on_click(cx.listener(|ws, _, _, cx| ws.finish_welcome(cx))))
            .child(v_flex().w_full().max_w(px(600.)).mx_auto().px_6().pt(px(24.)).pb_10().gap_6()
                .child(self.page_tabs(p, window, cx))
                .child(rise("welcome-header", 0., header.into_any_element()))
                .child(rise("welcome-steps", 0.2, v_flex().gap_4()
                    .child(list)
                    // Ready once a project is in; until then it can still be skipped.
                    .child(h_flex().justify_center().gap_3()
                        // On hover it lifts a pixel and its shadow grows; the arrow stays put.
                        .when(ready, |d| { let t = self.hover_t("welcome-done", window); d.child(h_flex().id("welcome-done").h(px(34.)).px_4().gap_2().rounded(px(9.)).cursor_pointer()
                            .bg(p.text).text_color(p.card).relative().top(px(-1. * t))
                            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., (if p.dark { 0.35 } else { 0.14 }) * t), offset: point(px(0.), px(2. + 4. * t)), blur_radius: px(4. + 10. * t), spread_radius: px(-2.), inset: false }])
                            .child(div().text_size(px(ui)).font_weight(FontWeight::MEDIUM).child("Start using Parcel"))
                            .child(Icon::new(IconName::ArrowRight).size(px(14.)))
                            .on_hover(cx.listener(|ws, h: &bool, _, cx| ws.set_hover("welcome-done", *h, cx)))
                            .on_click(cx.listener(|ws, _, _, cx| ws.finish_welcome(cx)))) })
                        .when(!ready, |d| d.child(div().id("welcome-skip").px_2().py_1().rounded(px(6.)).cursor_pointer().text_size(px(ui - 1.)).text_color(p.muted).hover(|d| d.text_color(p.text).bg(p.hover))
                            .child("Skip for now").on_click(cx.listener(|ws, _, _, cx| ws.finish_welcome(cx))))))
                    .into_any_element())))
            .into_any_element()
    }
}
