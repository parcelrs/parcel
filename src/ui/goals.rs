//! The Goals page: each project's one open goal, how far it is, what it has cost and what waits for later, so
//! the finish line stays in sight. Goals live in each project's `.parcel/goal.md` (see `crate::goal`).
use super::*;
use super::theme::Palette;
use super::usage_view::money;
use super::view::{Tipped as _, chip, ghost_button, project_avatar, small_button};
use crate::goal::{self, Goal, Section};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex, input::{Input, InputEvent}, menu::{ContextMenuExt as _, PopupMenuItem}};
use gpui_kit_assets::IconName;

/// A project's goal as last read, with its recent commits (short hash, lowercased subject) to tell which
/// commit finished a step.
#[derive(Clone)]
pub(crate) struct GoalInfo { pub goal: Goal, pub commits: Vec<(String, String)> }

/// The draft agent's tab title; while one runs in a project, its goal isn't stamped with a start count yet.
const DRAFT_TITLE: &str = "Goal draft";

/// What the draft agent is asked to do. The goal's sentence and dates are the human's; the agent fills in the rest.
const DRAFT_TASK: &str = "Read this repository and the goal in .parcel/goal.md. Under '## Done when' write at most 3 observable checks that prove the goal is reached. Under '## Steps' write at most 7 steps, smallest first, only what the goal needs; put anything else under '## Later'. Keep the title, dates and budget lines as they are. Edit only .parcel/goal.md, then stop.";

/// `tool` with `prompt` as its first message, the way each CLI takes one and stays interactive.
pub(super) fn with_prompt(mut tool: crate::agents::CliTool, prompt: &str) -> crate::agents::CliTool {
    let bin = Path::new(&tool.command).file_name().and_then(|s| s.to_str()).unwrap_or(&tool.command).trim_end_matches(".exe").to_ascii_lowercase();
    match bin.as_str() {
        "qwen" | "copilot" | "agy" | "antigravity" => tool.args.extend(["-i".into(), prompt.into()]),
        "opencode" => tool.args.extend(["--prompt".into(), prompt.into()]),
        "kiro-cli" | "kiro" => {
            if !tool.args.iter().any(|a| a == "chat") { tool.args.insert(0, "chat".into()); }
            push_positional(&mut tool.args, prompt);
        }
        _ => push_positional(&mut tool.args, prompt),
    }
    tool
}

/// A prompt as the last argument. One that starts with "-" (a to-do written as a bullet) comes after "--", or
/// the CLI would read it as an option and refuse to start. The flags are all in by then (bypass first).
fn push_positional(args: &mut Vec<String>, prompt: &str) {
    if prompt.starts_with('-') { args.push("--".into()); }
    args.push(prompt.into());
}

/// The row's background with `top` laid over it, as one solid color (for hover actions fading into a row).
fn solid(base: Hsla, top: Hsla) -> Hsla { let mut c = base.blend(top); c.a = 1.; c }

/// "$60" for whole dollars, "$31.40" otherwise.
fn dollars(v: f64) -> String { let m = money(v); m.strip_suffix(".00").map(str::to_string).unwrap_or(m) }

fn plural(n: usize, one: &str, many: &str) -> String { format!("{n} {}", if n == 1 { one } else { many }) }

/// A thin track with a filled part.
fn bar(frac: f32, color: Hsla, h: f32, p: &Palette) -> Div {
    div().h(px(h)).w_full().rounded_full().bg(p.hover_strong).child(div().h_full().rounded_full().bg(color).w(relative(frac.clamp(0., 1.))))
}

/// A goal list's box, ticked or not.
fn tick(id: SharedString, on: bool, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div().id(id).size(px(14.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(4.)).border_1().cursor_pointer()
        .when(on, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(10.)).text_color(gpui::white())))
        .when(!on, |d| { let strong = p.text; d.border_color(p.border_strong).hover(move |d| d.border_color(strong)) })
        .on_click(on_click)
}

impl Workspace {
    fn open_goal_count(&self) -> usize { self.goals.values().filter(|g| g.goal.is_open()).count() }
    fn goal_limit(&self) -> usize { self.state.settings.max_open_goals.max(1) }

    /// Reads every project's goal file (and, for open goals, recent commits) in the background.
    pub(crate) fn load_goals(&mut self, cx: &mut Context<Self>) {
        self.load_notes(cx);
        self.goals_generation += 1;
        let generation = self.goals_generation;
        let roots: Vec<(String, PathBuf)> = self.projects.iter().map(|p| (p.key.clone(), p.root.clone())).collect();
        // The start count is written the first time steps are seen, but not into a file open in a tab (the tab
        // would go stale) nor while a draft agent is still writing the steps.
        let mut hold: HashSet<PathBuf> = self.tabs.iter().filter_map(|t| match &t.kind {
            TabKind::File(f) => match &f.origin { FileOrigin::Local(o) => Some(o.clone()), _ => None },
            TabKind::Terminal { view, title, .. } if title == DRAFT_TITLE && !view.read(cx).exited => Some(goal::path(&view.read(cx).cwd)),
            _ => None,
        }).collect();
        hold.retain(|p| goal::is_goal_file(p));
        cx.spawn(async move |this, cx| {
            let found: HashMap<String, GoalInfo> = cx.background_spawn(async move {
                roots.into_iter().filter_map(|(key, root)| {
                    let mut goal = goal::load(&root)?;
                    let path = goal::path(&root);
                    if goal.needs_start_count() && !hold.contains(&path) {
                        let n = goal.steps.len();
                        if let Ok(text) = std::fs::read_to_string(&path) {
                            if crate::local::write_atomic(&path, goal::set_steps_at_start(&text, n).as_bytes()).is_ok() { goal.steps_at_start = Some(n); }
                        }
                    }
                    let commits = if goal.is_open() && !goal.steps.is_empty() {
                        git::log(&root, 200).unwrap_or_default().into_iter().map(|c| (c.short, c.subject.to_lowercase())).collect()
                    } else { vec![] };
                    Some((key, GoalInfo { goal, commits }))
                }).collect()
            }).await;
            let _ = this.update(cx, |ws, cx| if ws.goals_generation == generation { ws.goals = found; cx.notify(); });
        }).detach();
    }

    /// The Goals page, as one tab reused like the project page.
    pub(crate) fn open_goals(&mut self, cx: &mut Context<Self>) {
        self.welcome_open = false;
        self.settings_page = None;
        match self.tabs.iter().find(|t| matches!(t.kind, TabKind::Goals)).map(|t| t.id) {
            Some(id) => self.active_tab = Some(id),
            None => {
                let id = self.next_id;
                self.next_id += 1;
                self.tabs.push(Tab { id, kind: TabKind::Goals });
                self.active_tab = Some(id);
            }
        }
        self.reveal_tab.set(true);
        self.load_goals(cx);
        cx.notify();
    }

    /// Opens a project's goal file in the editor, as source (it is meant to be edited).
    fn edit_goal_file(&mut self, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_local_file(goal::path(&root), window, cx);
        self.set_rich_view(false, cx);
    }

    /// Rewrites a project's goal file with `edit`, leaving the rest of it as it was. An open tab of the file
    /// follows; one with unsaved edits goes first, so neither overwrites the other.
    pub(super) fn edit_goal(&mut self, key: &str, edit: impl FnOnce(&str) -> Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.projects.iter().find(|p| p.key == key).map(|p| p.root.clone()) else { return };
        let path = goal::path(&root);
        let open = self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::File(f) if matches!(&f.origin, FileOrigin::Local(o) if o == &path) => Some((f.editor.clone(), f.save.dirty())),
            _ => None,
        });
        if open.as_ref().is_some_and(|(_, dirty)| *dirty) { crate::ui::toast("goal.md has unsaved edits in its tab. Save it first.", cx); return; }
        let text = match std::fs::read_to_string(&path) { Ok(t) => t, Err(e) => { crate::ui::toast(format!("Couldn't read the goal: {e}"), cx); return; } };
        let Some(new) = edit(&text) else { return };
        if let Err(e) = crate::local::write_atomic(&path, new.as_bytes()) { crate::ui::toast(format!("Couldn't save the goal: {e:#}"), cx); return; }
        if let Some(info) = self.goals.get_mut(key) { info.goal = goal::parse(&new); }
        // Setting the value emits no change, so the tab stays clean: it matches the file again.
        if let Some((editor, _)) = open { editor.update(cx, |e, cx| e.set_value(new, window, cx)); }
        cx.notify();
    }

    fn toggle_goal_item(&mut self, key: String, section: Section, index: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_goal(&key, |t| goal::toggle(t, section, index), window, cx);
    }

    /// Moves a step to Later, or pulls a Later idea into the steps.
    fn move_goal_item(&mut self, key: String, from: Section, index: usize, to: Section, window: &mut Window, cx: &mut Context<Self>) {
        self.edit_goal(&key, |t| goal::move_item(t, from, index, to), window, cx);
    }

    /// Agent CLIs that can draft a goal (not the SSH entry).
    fn draft_tools(&self) -> Vec<crate::agents::CliTool> { self.cli_tools.iter().filter(|t| t.key != "ssh").cloned().collect() }

    /// Starts `tool` in a terminal tab in the project, asked to fill the goal's checks and steps. The goals are
    /// read again when that agent exits (and whenever the Goals tab comes back).
    fn draft_goal(&mut self, key: String, tool: crate::agents::CliTool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.projects.iter().find(|p| p.key == key).map(|p| p.root.clone()) else { return };
        if !goal::path(&root).is_file() { return; }
        let (tool, env) = tool.with_bypass(self.state.settings.bypass_permissions);
        let tool = with_prompt(tool, DRAFT_TASK);
        let line = tool.line_for_shell(&self.state.settings.shell);
        let Some(view) = self.launch_terminal(root, DRAFT_TITLE.into(), Some(tool.command.clone()), Some(line), env, window, cx) else { return };
        let done = std::rc::Rc::new(std::cell::Cell::new(false));
        cx.observe(&view, move |ws, view, cx| if view.read(cx).exited && !done.replace(true) { ws.load_goals(cx); }).detach();
    }

    fn mark_reached(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let today = crate::usage::today();
        self.edit_goal(&key, |t| Some(goal::set_reached(t, Some(today.as_str()))), window, cx);
        if self.goal_open.as_ref() == Some(&key) { self.goal_open = None; }
        cx.notify();
    }

    /// The small box that asks for the goal's sentence; Enter sets it, leaving it empty puts it away.
    fn start_goal_input(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder("The finish line, in one sentence"));
        let k = key.clone();
        cx.subscribe_in(&input, window, move |ws, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::PressEnter { .. } => {
                let title = input.read(cx).value().trim().to_string();
                if !title.is_empty() { ws.create_goal(k.clone(), title, window, cx); }
            }
            InputEvent::Blur => if input.read(cx).value().trim().is_empty() && ws.goal_input.as_ref().is_some_and(|(x, _)| x == &k) { ws.goal_input = None; cx.notify(); },
            _ => {}
        }).detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        self.goal_input = Some((key, input));
        cx.notify();
    }

    /// Writes a new goal file (due in two weeks, a $50 budget) and opens it to fill in the checks and steps.
    /// A reached goal is kept beside it as `goal-<day reached>.md`.
    fn create_goal(&mut self, key: String, title: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.projects.iter().find(|p| p.key == key).map(|p| p.root.clone()) else { return };
        let path = goal::path(&root);
        let today = crate::usage::today();
        let previous = self.goals.get(&key).map(|g| (g.goal.is_open(), g.goal.reached.clone()));
        // An open goal already: that one is the goal.
        if previous.as_ref().is_some_and(|(open, _)| *open) { self.goal_input = None; self.edit_goal_file(root, window, cx); return; }
        let (open, limit) = (self.open_goal_count(), self.goal_limit());
        if open >= limit { crate::ui::toast(format!("{} already. Reach one first.", plural(open, "open goal", "open goals")), cx); return; }
        if let Some((_, reached)) = previous {
            let stamp = reached.unwrap_or_else(|| today.clone());
            let _ = std::fs::rename(&path, path.with_file_name(format!("goal-{stamp}.md")));
        }
        let due = goal::add_days(&today, 14).unwrap_or_else(|| today.clone());
        let text = goal::template(&title, &today, &due, 50.);
        let written = std::fs::create_dir_all(path.parent().unwrap_or(root.as_path())).map_err(anyhow::Error::from).and_then(|_| crate::local::write_atomic(&path, text.as_bytes()));
        if let Err(e) = written { crate::ui::toast(format!("Couldn't create the goal: {e:#}"), cx); return; }
        self.goals.insert(key.clone(), GoalInfo { goal: goal::parse(&text), commits: vec![] });
        self.goal_input = None;
        self.goal_open = Some(key);
        self.load_goals(cx);
        self.edit_goal_file(root, window, cx);
    }

    /// "Goals" at the top of the sidebar, in the project rows' style.
    pub(super) fn render_goals_row(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let active = self.settings_page.is_none() && matches!(self.active(), Some(Tab { kind: TabKind::Goals, .. }));
        let open = self.open_goal_count();
        h_flex().id("goals-row").flex_shrink_0().ml_1().mr_1().mt_1().pl(px(6.)).pr(px(6.)).h(px(30.)).gap_1p5().rounded(px(8.)).cursor_pointer()
            .when(active, |d| d.bg(p.row_active)).hover(|d| d.bg(p.row_hover))
            .child(div().size(px(22.)).flex_shrink_0().flex().items_center().justify_center()
                .child(Icon::new(IconName::Goal).size(px(15.)).text_color(if active { p.text } else { p.icon })))
            .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Goals"))
            .when(open > 0, |d| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(format!("{open} / {}", self.goal_limit()))))
            .tip("Goals (⌥⌘G)")
            .on_click(cx.listener(|ws, _, _, cx| ws.open_goals(cx)))
            .into_any_element()
    }

    pub(super) fn render_goals(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.).max(10.);
        let tiny = (ui - 2.).max(10.);
        let today = crate::usage::today();
        let acts = self.activities(cx);
        let (open_count, limit) = (self.open_goal_count(), self.goal_limit());
        let full = open_count >= limit;
        let of = |key: &str, state: u8| acts.iter().filter(|a| a.project.as_deref() == Some(key) && a.state == state).count();
        // Needs you first, then open goals by due day, then projects without a goal, then reached ones (stable,
        // so each group keeps the sidebar's order).
        let mut rows: Vec<&Project> = self.projects.iter().collect();
        rows.sort_by_cached_key(|pr| match self.goals.get(&pr.key).map(|g| &g.goal) {
            Some(g) if !g.is_open() => (3, String::new()),
            g if of(&pr.key, 1) > 0 => (0, g.and_then(|g| g.due.clone()).unwrap_or_else(|| "~".into())),
            Some(g) => (1, g.due.clone().unwrap_or_else(|| "~".into())),
            None => (2, String::new()),
        });
        let need_you = rows.iter().filter(|pr| self.goals.get(&pr.key).is_some_and(|g| g.goal.is_open()) && of(&pr.key, 1) > 0).count();
        let working: usize = acts.iter().filter(|a| a.state == 0).count();

        // Header: today at a glance, and how many goals are open of the limit.
        let fig = |value: String, label: String| h_flex().gap_1().child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(value)).child(label);
        let dot = || div().text_color(p.faint).child("·");
        let mut summary = h_flex().flex_1().min_w_0().flex_wrap().gap_x_2().text_size(px(ui)).text_color(p.muted)
            .child(fig(need_you.to_string(), if need_you == 1 { "goal needs you".into() } else { "goals need you".into() }))
            .child(dot()).child(fig(working.to_string(), if working == 1 { "agent working".into() } else { "agents working".into() }));
        if let Some(u) = &self.usage { summary = summary.child(dot()).child(fig(money(u.on_day(&today)), "spent today".into())); }
        let header = h_flex().gap_4().items_center()
            .child(div().flex_shrink_0().text_size(px(ui + 6.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Today"))
            .child(summary)
            .child(h_flex().flex_shrink_0().gap_2().text_size(px(ui)).text_color(p.muted)
                .child("Open goals")
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(format!("{open_count} / {limit}")))
                .child(div().w(px(110.)).child(bar(open_count as f32 / limit as f32, if full { p.text } else { p.text.opacity(0.6) }, 3., p))));

        // Room for the right-hand column only on a wide page.
        let side = |hidden: bool, w: Pixels| if hidden { px(16.) } else { w + px(8.) };
        let center = self.viewport_w.get() - side(self.state.layout.left_hidden, self.left_w()) - side(self.state.layout.right_hidden || self.settings_page.is_some(), self.right_w());
        let wide = f32::from(center).min(1200.) - 48. > 960.;

        let mut list = v_flex().rounded(px(12.)).border_1().border_color(p.border).overflow_hidden();
        for (i, pr) in rows.iter().enumerate() {
            let info = self.goals.get(&pr.key);
            let goal = info.map(|g| &g.goal);
            let reached = goal.is_some_and(|g| !g.is_open());
            let expanded = goal.is_some() && self.goal_open.as_ref() == Some(&pr.key);
            let (needs, busy) = (of(&pr.key, 1), of(&pr.key, 0));
            let avatar = div().size(px(28.)).flex_shrink_0().child(project_avatar(&pr.avatar, pr.app_icon.as_ref(), pr.logo.as_ref(), p));
            let branch = pr.branch.clone().unwrap_or_default();
            let set_button = |id: String, label: &str, cx: &mut Context<Self>| -> AnyElement {
                if full {
                    div().id(SharedString::from(id)).flex_shrink_0().h(px(22.)).px_2().flex().items_center().rounded(px(6.)).border_1().border_color(p.border)
                        .text_size(px(metrics::small())).text_color(p.text).opacity(0.45).child(label.to_string())
                        .tip(format!("{} already", plural(open_count, "open goal", "open goals"))).into_any_element()
                } else {
                    let key = pr.key.clone();
                    small_button(id, label, p).flex_shrink_0().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.start_goal_input(key.clone(), w, cx); })).into_any_element()
                }
            };
            let input = self.goal_input.as_ref().filter(|(k, _)| k == &pr.key).map(|(_, input)| {
                let (key, state) = (pr.key.clone(), input.clone());
                h_flex().gap_2().child(div().w(px(340.)).child(Input::new(input)))
                    .child(small_button(SharedString::from(format!("goal-create-{}", pr.key)), "Set", p).on_click(cx.listener(move |ws, _, w, cx| {
                        let title = state.read(cx).value().trim().to_string();
                        if !title.is_empty() { ws.create_goal(key.clone(), title, w, cx); }
                    })))
            });

            let Some(g) = goal else {
                // No goal: the project and a way to set one.
                list = list.child(h_flex().px_4().py_3().gap_4().when(i > 0, |d| d.border_t_1().border_color(p.border))
                    .child(avatar)
                    .child(v_flex().flex_1().min_w_0()
                        .child(div().text_size(px(ui)).text_color(p.muted).child("No goal"))
                        .child(div().truncate().text_size(px(small)).text_color(p.faint).child(if branch.is_empty() { pr.name.clone() } else { format!("{} · {branch}", pr.name) })))
                    .children(input)
                    .when(self.goal_input.as_ref().is_none_or(|(k, _)| k != &pr.key), |d| d.child(set_button(format!("goal-set-{}", pr.key), "Set goal", cx))));
                continue;
            };

            let steps_done = g.steps.iter().filter(|s| s.done).count();
            let checks_done = g.checks.iter().filter(|c| c.done).count();
            let spent = self.usage.as_ref().map(|u| match &g.started { Some(d) => u.since(&pr.root, d), None => u.for_root(&pr.root) });
            let left = g.due.as_deref().and_then(|d| goal::days_between(&today, d));
            let subtitle = match (&g.reached, &g.due) {
                (Some(r), _) => format!("{} · reached {}", pr.name, goal::short_day(r)),
                (None, Some(d)) => format!("{}{} · by {}", pr.name, if branch.is_empty() { String::new() } else { format!(" · {branch}") }, goal::short_day(d)),
                (None, None) => if branch.is_empty() { pr.name.clone() } else { format!("{} · {branch}", pr.name) },
            };

            // Progress: steps, checks and the days left.
            let progress = if reached {
                v_flex().w(px(200.)).flex_shrink_0().gap_1p5()
                    .child(h_flex().text_size(px(small)).child(div().flex_1().text_color(p.muted).child("Reached")).child(div().text_color(p.faint).child("quiet")))
                    .child(bar(1., p.success.opacity(0.6), 4., p))
            } else {
                let when = match left {
                    Some(n) if n < 0 => Some((plural((-n) as usize, "day late", "days late"), p.warning)),
                    Some(0) => Some(("due today".to_string(), p.warning)),
                    Some(n) => Some((plural(n as usize, "day", "days"), p.muted)),
                    None => None,
                };
                let grown = g.grown();
                let frac = if !g.steps.is_empty() { steps_done as f32 / g.steps.len() as f32 } else if !g.checks.is_empty() { checks_done as f32 / g.checks.len() as f32 } else { 0. };
                v_flex().w(px(200.)).flex_shrink_0().gap_1p5()
                    .child(h_flex().gap_2().text_size(px(small)).whitespace_nowrap()
                        .child(div().text_color(p.text).child(format!("{steps_done} of {} steps", g.steps.len())))
                        .when(grown > 0, |d| d.child(div().id(SharedString::from(format!("goal-grown-{}", pr.key))).flex_shrink_0().text_color(p.warning).child(format!("+{grown} since start"))
                            .tip("Steps added after the goal started. Move them to Later unless the goal needs them.")))
                        .child(div().min_w_0().truncate().text_color(p.muted).child(format!("{checks_done} of {} checks", g.checks.len())))
                        .when_some(when, |d, (t, c)| d.child(div().text_color(c).child(format!("· {t}")))))
                    .child(bar(frac, p.text, 4., p))
            };

            // Cost: spent since it started, against the budget.
            let over = matches!((spent, g.budget), (Some(s), Some(b)) if s > b);
            let cost = v_flex().w(px(130.)).flex_shrink_0().gap_1p5()
                .child(h_flex().gap_1().text_size(px(small)).whitespace_nowrap()
                    .child(div().text_color(if over { p.warning } else { p.text }).child(spent.map(money).unwrap_or_else(|| "—".into())))
                    .when_some(g.budget, |d, b| d.child(div().text_color(p.muted).child(format!("/ {}", dollars(b))))))
                .when_some(g.budget.filter(|b| *b > 0.), |d, b| d.child(bar((spent.unwrap_or(0.) / b) as f32, if over { p.warning } else { p.text.opacity(0.45) }, 3., p)));

            // What needs attention: someone waiting, agents at work, files a server is missing.
            let warn = |c: Div| c.bg(p.warning.opacity(0.14)).text_color(p.warning);
            let missing = (self.selected.as_ref() == Some(&pr.key)).then(|| pr.connections.iter().find_map(|c| {
                self.pending_uploads.get(&upload_key(c, &pr.root)).map(|u| u.files.len()).filter(|n| *n > 0).map(|n| format!("{} · {n} missing", c.name))
            })).flatten();
            let chips = v_flex().w(px(150.)).flex_shrink_0().items_start().gap_1()
                .when(needs > 0, |d| d.child(warn(chip(if needs == 1 { "needs you".into() } else { format!("{needs} need you") }, Some(p.warning), ui, p))))
                .when(busy > 0, |d| d.child(chip(format!("{busy} working"), Some(p.success), ui, p)))
                .when_some(missing.filter(|_| !reached), |d, m| d.child(chip(m, None, ui, p)))
                .when(reached, |d| d.child(chip("no next goal".into(), None, ui, p)));
            let aside = if reached { plural(g.later.len(), "idea waiting", "ideas waiting") } else if g.later.is_empty() { "—".into() } else { format!("{} not for this goal", g.later.len()) };
            let right = h_flex().w(px(150.)).flex_shrink_0().justify_end().gap_2()
                .child(div().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(aside));
            let right = if reached { right.child(set_button(format!("goal-next-{}", pr.key), "Next goal", cx)) } else { right };

            let key = pr.key.clone();
            let row = h_flex().id(SharedString::from(format!("goal-row-{}", pr.key))).px_4().py_3().gap_4().cursor_pointer()
                .when(i > 0, |d| d.border_t_1().border_color(p.border))
                .when(expanded, |d| d.bg(p.hover)).hover(|d| d.bg(p.hover))
                .when(reached, |d| d.opacity(0.6))
                .child(avatar)
                .child(v_flex().flex_1().min_w_0()
                    .child(div().truncate().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(if g.title.is_empty() { "Untitled goal".to_string() } else { g.title.clone() }))
                    .child(div().truncate().text_size(px(small)).text_color(p.muted).child(subtitle)))
                .child(progress)
                .child(cost)
                .child(chips)
                .when(wide || reached, |d| d.child(right))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    ws.goal_open = if ws.goal_open.as_ref() == Some(&key) { None } else { Some(key.clone()) };
                    cx.notify();
                }));
            list = list.child(row);
            if reached && input.is_some() {
                list = list.child(h_flex().px_4().pb_3().pl(px(16. + 28. + 16.)).children(input));
            } else if let Some(info) = info.filter(|_| expanded) {
                list = list.child(self.render_goal_detail(pr, info, &acts, spent, p, window, cx));
            }
        }
        if self.projects.is_empty() {
            list = list.child(h_flex().px_4().py_3().text_size(px(ui)).text_color(p.faint).child("Open a project to give it a goal."));
        }

        div().id("goals-scroll").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().child(v_flex().w_full().min_w_0().max_w(px(1200.)).mx_auto().p_6().gap_4()
            .child(header)
            .child(list)
            .child(div().text_size(px(tiny + 0.5)).text_color(p.faint).child("One open goal per project. A step gets in only if it moves the goal; everything else waits for the next one.")))
            .into_any_element()
    }

    /// An unfolded goal: its steps (with the commit that finished each, or the agent on it), and beside them
    /// the checks, the budget, what is not for this goal, and Mark reached / Edit goal.
    fn render_goal_detail(&self, pr: &Project, info: &GoalInfo, acts: &[Activity], spent: Option<f64>, p: &Palette, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.).max(10.);
        let g = &info.goal;
        let today = crate::usage::today();
        let label = |t: &str| div().text_size(px(small)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child(t.to_string());
        // Hover-only actions sit over the end of a row, fading into the unfolded goal's background.
        let ground = solid(p.card, p.hover);
        let hover_action = |group: &'static str, id: String, text: &str, tip: &str, on_click: Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>| {
            h_flex().absolute().top_0().bottom_0().right_0().pl(px(24.)).items_center()
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.35)))
                .opacity(0.).group_hover(group, |s| s.opacity(1.))
                .child(div().id(SharedString::from(id)).h(px(20.)).px_1p5().flex().items_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                    .text_size(px(metrics::small())).text_color(p.muted).child(text.to_string()).tip(tip.to_string())
                    .on_click(move |e, w, cx| on_click(e, w, cx)))
        };

        let mut steps = v_flex().flex_1().min_w_0().gap_0p5();
        if g.steps.is_empty() {
            steps = steps.child(div().py_1().text_size(px(small)).text_color(p.faint).child("No steps yet. List them under \"## Steps\" in goal.md."));
        }
        for (i, s) in g.steps.iter().enumerate() {
            let needle = s.text.to_lowercase();
            let key = pr.key.clone();
            let (title_color, end): (Hsla, AnyElement) = if s.done {
                let hash = info.commits.iter().find(|(_, subject)| subject.contains(&needle)).map(|(h, _)| h.clone()).unwrap_or_default();
                (p.faint, div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(hash).into_any_element())
            } else {
                let agent = acts.iter().filter(|a| a.project.as_deref() == Some(pr.key.as_str()) && a.title.to_lowercase().contains(&needle)).min_by_key(|a| match a.state { 1 => 0, 0 => 1, _ => 2 });
                match agent {
                    Some(a) => {
                        let (dot, state) = match a.state { 1 => (p.warning, "waiting for you"), 0 => (p.success, "working"), _ => (p.faint, "idle") };
                        let name = a.agent.clone().map(|n| { let mut c = n.chars(); c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default() }).unwrap_or_else(|| "Terminal".into());
                        let act = a.clone();
                        (p.text, h_flex().id(SharedString::from(format!("goal-agent-{}-{i}", pr.key))).flex_shrink_0().gap_1p5().px_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                            .text_size(px(small)).text_color(if a.state == 1 { p.warning } else { p.muted })
                            .child(div().size(px(6.)).rounded_full().bg(dot)).child(format!("{name} · {state}"))
                            .on_click(cx.listener(move |ws, _, w, cx| ws.open_activity(&act, w, cx))).into_any_element())
                    }
                    None => (p.text, div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child("not started").into_any_element()),
                }
            };
            let k2 = pr.key.clone();
            steps = steps.child(h_flex().group("goal-step").relative().h(px(30.)).gap_2p5()
                .child(tick(SharedString::from(format!("goal-step-{}-{i}", pr.key)), s.done, p, cx.listener(move |ws, _, w, cx| ws.toggle_goal_item(key.clone(), Section::Steps, i, w, cx))))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(title_color).when(s.done, |d| d.line_through()).child(s.text.clone()))
                .child(end)
                .when(!s.done && g.is_open(), |d| d.child(hover_action("goal-step", format!("goal-step-later-{}-{i}", pr.key), "Later", "Not for this goal: move it to Later",
                    Box::new(cx.listener(move |ws, _, w, cx| ws.move_goal_item(k2.clone(), Section::Steps, i, Section::Later, w, cx)))))));
        }

        let mut checks = v_flex().gap_1().child(label("Done when"));
        if g.checks.is_empty() { checks = checks.child(div().text_size(px(small)).text_color(p.faint).child("No checks yet.")); }
        for (i, c) in g.checks.iter().enumerate() {
            let key = pr.key.clone();
            checks = checks.child(h_flex().min_h(px(26.)).gap_2p5()
                .child(tick(SharedString::from(format!("goal-check-{}-{i}", pr.key)), c.done, p, cx.listener(move |ws, _, w, cx| ws.toggle_goal_item(key.clone(), Section::Checks, i, w, cx))))
                .child(div().flex_1().min_w_0().text_size(px(ui)).text_color(p.text).child(c.text.clone())));
        }
        // What it costs per day so far, from the day it started.
        let per_day = match (spent, g.started.as_deref().and_then(|d| goal::days_between(d, &today))) { (Some(s), Some(n)) => Some(s / (n + 1).max(1) as f64), _ => None };
        let budget = h_flex().gap_2().text_size(px(small))
            .child(div().flex_1().text_color(p.muted).child("Budget"))
            .child(div().font_weight(FontWeight::MEDIUM).text_color(p.text).child(match (spent, g.budget) {
                (Some(s), Some(b)) => format!("{} of {}", money(s), dollars(b)),
                (Some(s), None) => money(s),
                (None, Some(b)) => dollars(b),
                (None, None) => "—".into(),
            }))
            .when_some(per_day, |d, v| d.child(div().text_color(p.muted).child(format!("· {} / day", money(v)))));
        let later = g.later.iter().enumerate().fold(v_flex().gap_0p5().child(label("Not for this goal")), |d, (i, l)| {
            let key = pr.key.clone();
            d.child(h_flex().group("goal-later").relative().min_h(px(22.))
                .child(div().flex_1().min_w_0().text_size(px(small)).text_color(p.faint).child(l.clone()))
                .when(g.is_open(), |d| d.child(hover_action("goal-later", format!("goal-later-pull-{}-{i}", pr.key), "Pull in", "Move it to the steps",
                    Box::new(cx.listener(move |ws, _, w, cx| ws.move_goal_item(key.clone(), Section::Later, i, Section::Steps, w, cx)))))))
        })
            .when(g.later.is_empty(), |d| d.child(div().text_size(px(small)).text_color(p.faint).child("Nothing yet. Ideas go under \"## Later\".")));
        let (k1, root) = (pr.key.clone(), pr.root.clone());
        // An agent may fill in the checks and steps once the human has written the sentence.
        let tools = self.draft_tools();
        let draft = tools.first().cloned().filter(|_| g.is_open() && (g.steps.is_empty() || g.checks.len() < 2)).map(|first| {
            let others: Vec<crate::agents::CliTool> = tools[1..].to_vec();
            let (key, tool) = (pr.key.clone(), first.clone());
            let button = small_button(SharedString::from(format!("goal-draft-{}", pr.key)), &format!("Draft with {}", first.name), p)
                .tip(if others.is_empty() { "Fills in the checks and steps; the sentence and dates stay yours".to_string() } else { "Fills in the checks and steps. Right-click for another agent".to_string() })
                .on_click(cx.listener(move |ws, _, w, cx| ws.draft_goal(key.clone(), tool.clone(), w, cx)));
            if others.is_empty() { return button.into_any_element(); }
            let (this, key) = (cx.entity().downgrade(), pr.key.clone());
            button.context_menu(move |menu, _, _| others.iter().fold(menu, |menu, t| {
                let (this, key, tool) = (this.clone(), key.clone(), t.clone());
                menu.item(PopupMenuItem::new(format!("Draft with {}", t.name)).on_click(move |_, w, cx| { let _ = this.update(cx, |ws, cx| ws.draft_goal(key.clone(), tool.clone(), w, cx)); }))
            })).into_any_element()
        });
        let buttons = h_flex().gap_2().flex_wrap()
            .when(g.is_open(), |d| d.child(small_button(SharedString::from(format!("goal-reached-{}", pr.key)), "Mark reached", p).on_click(cx.listener(move |ws, _, w, cx| ws.mark_reached(k1.clone(), w, cx)))))
            .child(ghost_button(SharedString::from(format!("goal-edit-{}", pr.key)), "Edit goal", p).on_click(cx.listener(move |ws, _, w, cx| ws.edit_goal_file(root.clone(), w, cx))))
            .children(draft);

        h_flex().items_start().gap_8().pl(px(16. + 28. + 16.)).pr_4().pt_2().pb_4().bg(p.hover)
            .child(steps)
            .child(v_flex().w(px(300.)).flex_shrink_0().gap_4().child(checks).child(budget).child(later).child(buttons))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::with_prompt;
    use crate::agents::CliTool;

    fn tool(command: &str) -> CliTool { CliTool { key: command.into(), name: command.into(), command: command.into(), args: vec![] } }

    #[test]
    fn prompt_goes_where_each_agent_reads_it() {
        // Antigravity ignores a bare argument: it reads a prompt only after -i / -p or from stdin.
        assert_eq!(with_prompt(tool("/Users/x/.parcel/bin/agy"), "hi").args, ["-i", "hi"]);
        assert_eq!(with_prompt(tool("opencode"), "hi").args, ["--prompt", "hi"]);
        assert_eq!(with_prompt(tool("claude"), "hi").args, ["hi"]);
        assert_eq!(with_prompt(tool("codex"), "- fix the build").args, ["--", "- fix the build"]);
        assert_eq!(with_prompt(tool("kiro-cli"), "-x").args, ["chat", "--", "-x"]);
    }
}
