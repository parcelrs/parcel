//! Compact Git workflow: one-step Commit & push, auto-upstream publish,
//! Staged / Uncommitted sections, per-file stage/unstage/discard, and PR links.
use super::*;
use super::view::Tipped as _;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{ActiveTheme as _, Sizable as _, h_flex, v_flex,
    input::{Textarea, TextareaState}};

impl Workspace {
    pub(super) fn render_git_toolbar(&self, p: &theme::Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(state) = &self.git_status else { return div().into_any_element(); };
        let Some(root) = self.current().map(|p| p.root.clone()) else { return div().into_any_element(); };
        let busy = self.git_busy;
        let ui = self.right_ui();
        let (fetch_root, pull_root, push_root, action_root, commit_only_root) = (root.clone(), root.clone(), root.clone(), root.clone(), root.clone());
        let icon_btn = |id: &'static str, tip: &'static str, icon: gpui_kit_assets::IconName, enabled: bool| div().id(id).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.))
            .tip(tip)
            .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(p.hover)))
            .child(gpui_component::Icon::new(icon).size(px(13.)).text_color(if enabled { p.icon } else { p.faint.opacity(0.45) }));
        let has_upstream = state.upstream.is_some();
        let has_remote = state.has_remote;
        let all: Vec<PathBuf> = self.changes.iter().map(|c| root.join(&c.path)).collect();
        let pr_url = state.pr_url.clone();

        let mut bar = v_flex().flex_shrink_0().px_1().pt_1().pb_1p5().gap_1p5()
            .child(h_flex().h(px(26.)).min_w_0().gap_0p5().pl_1()
                .child(gpui_component::Icon::new(gpui_kit_assets::IconName::GitBranch).size(px(12.)).text_color(p.faint))
                .child(div().flex_1().min_w_0().ml_1().truncate().text_size(px(ui - 1.)).text_color(p.muted).child(state.branch.clone().unwrap_or_else(|| "Detached HEAD".into())))
                .when(has_upstream && (state.ahead > 0 || state.behind > 0), |d| d.child(div().flex_shrink_0().mr_1().text_size(px(ui - 2.)).text_color(p.faint).child(format!("↑{} ↓{}", state.ahead, state.behind))))
                .when(busy, |d| d.child(div().mr_1().child(icons::spinner(12., p.icon))))
                .when_some(pr_url, |d, url| d.child(h_flex().id("git-pr").h(px(20.)).px_1p5().mr_0p5().gap_1().rounded(px(5.)).cursor_pointer().bg(p.hover).hover(|d| d.bg(p.hover_strong))
                    .tip("Create pull request")
                    .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.text).child("PR"))
                    .child(gpui_component::Icon::new(gpui_kit_assets::IconName::ArrowUpRight).size(px(11.)).text_color(p.icon))
                    .on_click(move |_, _, cx| cx.open_url(&url))))
                // Selects every changed file, or clears the selection when they are all selected already.
                .when(!all.is_empty() && self.can_upload(), |d| { let all_on = all.iter().all(|f| self.picked.contains(f));
                    d.child(icon_btn("git-pick-all", if all_on { "Clear selection" } else { "Select all for upload" }, gpui_kit_assets::IconName::ListChecks, true)
                        .when(all_on, |d| d.bg(p.hover_strong)).when(!all_on, |d| d.opacity(0.).group_hover("right-panel", |s| s.opacity(1.)))
                        .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| {
                            if all.iter().all(|f| ws.picked.contains(f)) { for f in &all { ws.picked.remove(f); } } else { ws.picked.extend(all.clone()); }
                            cx.notify();
                        }))) })
                .child(icon_btn("git-pull", if has_upstream { "Pull (fast-forward only)" } else { "Pull · no upstream branch" }, gpui_kit_assets::IconName::ArrowDown, !busy && has_upstream)
                    .when(!busy && has_upstream, |d| d.cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.run_git(pull_root.clone(), |root| crate::git::remote_action(root, crate::git::RemoteAction::Pull).map(|_| "Pull complete".into()), cx)))))
                .child(icon_btn("git-push", if has_upstream { "Push commits" } else if has_remote { "Publish branch to remote" } else { "Push · no remote configured" }, gpui_kit_assets::IconName::ArrowUp, !busy && has_remote)
                    .when(!busy && has_remote, |d| d.cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.run_git(push_root.clone(), |root| crate::git::remote_action(root, crate::git::RemoteAction::Push).map(|_| "Push complete".into()), cx)))))
                .child(icon_btn("git-fetch", "Fetch remote changes", gpui_kit_assets::IconName::RefreshCw, !busy && has_remote)
                    .when(!busy && has_remote, |d| d.cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.run_git(fetch_root.clone(), |root| crate::git::remote_action(root, crate::git::RemoteAction::Fetch).map(|_| "Fetch complete".into()), cx))))));

        // Committing lives in the bottom bar; this row only offers push / pull when there is nothing to commit.
        let _ = &commit_only_root;
        if self.changes.is_empty() && has_remote && (state.ahead > 0 || state.behind > 0 || !has_upstream) {
            let (label, icon, act) = if state.ahead > 0 && state.behind > 0 {
                (format!("Pull and push (↓{} ↑{})", state.behind, state.ahead), gpui_kit_assets::IconName::ArrowUpDown, crate::git::RemoteAction::PullAndPush)
            } else if state.ahead > 0 {
                (format!("Push {} commit{}", state.ahead, if state.ahead == 1 { "" } else { "s" }), gpui_kit_assets::IconName::ArrowUp, crate::git::RemoteAction::Push)
            } else if state.behind > 0 {
                (format!("Pull {} commit{}", state.behind, if state.behind == 1 { "" } else { "s" }), gpui_kit_assets::IconName::ArrowDown, crate::git::RemoteAction::Pull)
            } else {
                ("Publish branch".to_string(), gpui_kit_assets::IconName::ArrowUp, crate::git::RemoteAction::Push)
            };
            let done_msg = match act {
                crate::git::RemoteAction::PullAndPush => "Pulled and pushed",
                crate::git::RemoteAction::Pull => "Pull complete",
                _ => "Push complete",
            };
            bar = bar.child(h_flex().px_1()
                .child(h_flex().id("git-sync-action").flex_1().h(px(26.)).px_2p5().gap_1p5().justify_center().rounded(px(6.))
                    .bg(p.update_button).text_color(gpui::white())
                    .when(!busy, |d| d.cursor_pointer().hover(|d| d.bg(p.update_button_hover)))
                    .child(if busy { icons::spinner(12., gpui::white()).into_any_element() } else { gpui_component::Icon::new(icon).size(px(12.)).into_any_element() })
                    .child(div().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM).child(label))
                    .when(!busy, |d| d.cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.run_git(action_root.clone(), move |root| crate::git::remote_action(root, act).map(|_| done_msg.into()), cx))))));
        }

        bar.when(state.conflicts > 0, |d| d.child(div().px_1().text_size(px(ui - 1.)).text_color(p.danger).child(format!("{} merge conflicts need attention", state.conflicts))))
            .into_any_element()
    }

    pub(super) fn run_git(&mut self, root: PathBuf, operation: impl FnOnce(&Path) -> anyhow::Result<String> + Send + 'static, cx: &mut Context<Self>) {
        // Not silently ignored: a click during a push or a commit would otherwise do nothing and say nothing.
        if self.git_busy { toast("Git is still busy with the last action; try again in a moment", cx); return; }
        self.git_busy = true;
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let result = cx.background_spawn(async move { operation(&r) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.git_busy = false;
                if !ws.ship_agent { ws.ship_action = None; }
                match result { Ok(message) => toast(message, cx), Err(error) => toast(format!("Git: {error:#}"), cx) }
                if ws.current().is_some_and(|p| p.root == root) {
                    ws.tree.clear();
                    ws.load_tree(root.clone(), cx);
                    ws.refresh_git(cx);
                    // A push or pull changes what GitHub shows (checks start, a PR updates): look again soon.
                    ws.github_due(&root, cx);
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// True, with a word to the user, while another git job runs. A dialog's button asks this before it closes the
    /// panel, so what was typed (a message the agent wrote, a pull request's text) isn't lost to a "busy".
    pub(super) fn git_busy_now(weak: &WeakEntity<Workspace>, cx: &mut App) -> bool {
        weak.update(cx, |ws, cx| { if ws.git_busy { toast("Git is still busy with the last action; try again in a moment", cx); } ws.git_busy }).unwrap_or(false)
    }

    pub(super) fn git_stage_files(&mut self, root: PathBuf, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        let n = paths.len();
        self.run_git(root, move |r| { crate::git::stage(r, &paths)?; Ok(if n == 1 { "Staged 1 file".into() } else { format!("Staged {n} files") }) }, cx);
    }

    pub(super) fn git_unstage_files(&mut self, root: PathBuf, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        let n = paths.len();
        self.run_git(root, move |r| { crate::git::unstage(r, &paths)?; Ok(if n == 1 { "Unstaged 1 file".into() } else { format!("Unstaged {n} files") }) }, cx);
    }

    pub(super) fn git_discard_files(&mut self, root: PathBuf, paths: Vec<PathBuf>, label: String, window: &mut Window, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        if self.git_busy { toast("Git is still busy with the last action; try again in a moment", cx); return; }
        let n = paths.len();
        dialogs::confirm_here(
            self,
            format!("Discard changes in {label}?"),
            "Your uncommitted edits there are lost for good.".into(),
            "Discard",
            move |ws, _w, cx| {
                let paths = paths.clone();
                ws.run_git(root.clone(), move |r| { crate::git::discard(r, &paths)?; Ok(if n == 1 { "Discarded changes".into() } else { format!("Discarded {n} files") }) }, cx);
            },
            window,
            cx,
        );
    }

    pub(super) fn git_commit_dialog(&mut self, root: PathBuf, default_push: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.git_busy { toast("Git is still busy with the last action; try again in a moment", cx); return; }
        let Some(state) = self.git_status.clone() else { return };
        let has_remote = state.has_remote;
        let push_default = default_push && has_remote;
        // If files are already staged, commit those; otherwise automatically stage picked or all changed files.
        let (to_stage, count, note) = if state.staged > 0 {
            (vec![], state.staged, format!("{} staged file{} will be committed.", state.staged, if state.staged == 1 { "" } else { "s" }))
        } else {
            let picked_changes: Vec<PathBuf> = self.changes.iter().map(|c| root.join(&c.path)).filter(|p| self.picked.contains(p)).collect();
            let list = if !picked_changes.is_empty() { picked_changes } else { self.changes.iter().map(|c| root.join(&c.path)).collect() };
            let n = list.len();
            (list, n, format!("All {n} changed file{} will be staged and committed.", if n == 1 { "" } else { "s" }))
        };
        if count == 0 { return; }

        // Grows with the message; Enter adds a line, ⌘Enter commits.
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(2, 10).placeholder(if cfg!(target_os = "macos") { "Describe these changes · ⌘↩ to commit" } else { "Describe these changes · Ctrl+Enter to commit" }));
        let first = std::cell::Cell::new(true);
        let weak = cx.entity().downgrade();
        cx.subscribe_in(&input, window, {
            let (root, to_stage) = (root.clone(), to_stage.clone());
            move |ws, input, ev: &InputEvent, window, cx| {
                if matches!(ev, InputEvent::Change) { cx.notify(); }
                if matches!(ev, InputEvent::PressEnter { secondary: true, .. }) {
                    let message = input.read(cx).value().to_string();
                    if message.trim().is_empty() { return; }
                    if ws.git_busy { toast("Git is still busy with the last action; try again in a moment", cx); return; }
                    dialogs::close_panel(window, cx);
                    let stage_paths = to_stage.clone();
                    let op = ws.commit_op(stage_paths, &message, push_default); ws.run_git(root.clone(), op, cx);
                }
            }
        }).detach();
        // The configured agent drafts the message; typing first keeps what was typed.
        let status: std::rc::Rc<std::cell::RefCell<Option<(bool, String)>>> = Default::default();
        let agent = self.state.settings.commit_agent.clone();
        self.draft_commit_message(root.clone(), to_stage.clone(), input.clone(), status.clone(), None, window, cx);
        dialogs::open_panel(window, cx, move |dialog, window, cx| {
            if first.replace(false) { input.focus_handle(cx).focus(window, cx); }
            let p = theme::Palette::new(cx.theme());
            let state = status.borrow().clone();
            // What's in the box is the draft: the agent turns it into the message (or writes one when it's empty).
            let redo = { let (weak, input, status, root, stage) = (weak.clone(), input.clone(), status.clone(), root.clone(), to_stage.clone());
                move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                    let draft = Some(input.read(cx).value().to_string()).filter(|d| !d.trim().is_empty());
                    let _ = weak.update(cx, |ws, cx| ws.draft_commit_message(root.clone(), stage.clone(), input.clone(), status.clone(), draft, w, cx));
                } };
            let (input2, input3, weak2, weak3, root2, root3, stage2, stage3) = (
                input.clone(), input.clone(), weak.clone(), weak.clone(), root.clone(), root.clone(), to_stage.clone(), to_stage.clone(),
            );
            let empty = input.read(cx).value().trim().is_empty();
            dialog.title(if push_default { "Commit and push" } else { "Commit changes" }).size(px(420.))
                .child(v_flex().gap_2()
                    .child(div().text_size(px(metrics::small())).text_color(p.muted).child(note.clone()))
                    .child(Textarea::new(&input).small())
                    .when_some(state.clone(), |d, (busy, text)| d.child(h_flex().gap_2().text_size(px(metrics::small())).text_color(if busy { p.muted } else { p.danger })
                        .when(busy, |d| d.child(super::icons::spinner(12., p.muted))).child(text))))
                // Left-aligned with a spacer: when the buttons don't fit, the draft button shrinks instead of the row
                // spilling past the panel's left edge.
                .footer(h_flex().w_full().min_w_0().gap_2()
                    .when(agent != "off", |d| d.child(metrics::button("git-commit-draft").subtle().icon(gpui_kit_assets::IconName::Sparkles).label(format!("{} with {}", if empty { "Write" } else { "Polish" }, crate::ai::label(&agent)))
                        .disabled(state.as_ref().is_some_and(|(busy, _)| *busy)).on_click(redo.clone())))
                    .child(div().flex_1())
                    .when(has_remote && push_default, |d| d.child(metrics::button("git-commit-local").ghost().label("Commit only").disabled(empty).on_click(move |_, window, cx| {
                        let message = input3.read(cx).value().to_string();
                        if message.trim().is_empty() || Workspace::git_busy_now(&weak3, cx) { return; }
                        dialogs::close_panel(window, cx);
                        let stage_paths = stage3.clone();
                        let _ = weak3.update(cx, |ws, cx| { let op = ws.commit_op(stage_paths, &message, false); ws.run_git(root3.clone(), op, cx) });
                    })))
                    .child(metrics::button("git-commit-save").primary().label(if push_default { "Commit and push" } else { "Commit" }).disabled(empty).on_click(move |_, window, cx| {
                        let message = input2.read(cx).value().to_string();
                        if message.trim().is_empty() || Workspace::git_busy_now(&weak2, cx) { return; }
                        dialogs::close_panel(window, cx);
                        let stage_paths = stage2.clone();
                        let _ = weak2.update(cx, |ws, cx| { let op = ws.commit_op(stage_paths, &message, push_default); ws.run_git(root2.clone(), op, cx) });
                    })))
        });
    }
}

impl Workspace {
    /// Opens a pull request for the branch, from a side panel: the agent writes the title and description from
    /// the branch's commits and changed files, following the repository's template when it has one (see
    /// `ai::pr_prompt`); you edit them, then it's pushed and created with gh.
    pub(crate) fn pr_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let Some(branch) = self.git_status.as_ref().and_then(|s| s.branch.clone()) else { return };
        let base = self.base_branch().unwrap_or_else(|| "main".into());
        if branch == base { crate::ui::toast(format!("You're on {base}. Switch to a branch to open a pull request from it."), cx); return; }
        let title = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 3).placeholder("Title"));
        let body = cx.new(|cx| TextareaState::new(window, cx).auto_grow(6, 18).placeholder("What changed and why"));
        for i in [&title, &body] { cx.subscribe_in(i, window, |_, _, ev: &InputEvent, _, cx| if matches!(ev, InputEvent::Change) { cx.notify(); }).detach(); }
        let status: std::rc::Rc<std::cell::RefCell<Option<(bool, String)>>> = Default::default();
        let agent = self.state.settings.commit_agent.clone();
        self.draft_pr(root.clone(), base.clone(), title.clone(), body.clone(), status.clone(), false, window, cx);
        let weak = cx.entity().downgrade();
        let first = std::cell::Cell::new(true);
        dialogs::open_panel(window, cx, move |dialog, window, cx| {
            if first.replace(false) { title.focus_handle(cx).focus(window, cx); }
            let p = theme::Palette::new(cx.theme());
            let state = status.borrow().clone();
            let empty = title.read(cx).value().trim().is_empty();
            let busy = state.as_ref().is_some_and(|(b, _)| *b);
            let create = |draft: bool| { let (weak, root, base, title, body) = (weak.clone(), root.clone(), base.clone(), title.clone(), body.clone());
                move |_: &ClickEvent, w: &mut Window, cx: &mut App| {
                    let (t, b) = (title.read(cx).value().trim().to_string(), body.read(cx).value().to_string());
                    if t.is_empty() || Workspace::git_busy_now(&weak, cx) { return; }
                    dialogs::close_panel(w, cx);
                    let _ = weak.update(cx, |ws, cx| ws.create_pr(root.clone(), base.clone(), t, b, draft, cx));
                } };
            let redo = { let (weak, root, base, title, body, status) = (weak.clone(), root.clone(), base.clone(), title.clone(), body.clone(), status.clone());
                move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let _ = weak.update(cx, |ws, cx| ws.draft_pr(root.clone(), base.clone(), title.clone(), body.clone(), status.clone(), true, w, cx)); } };
            dialog.title("Pull request").size(px(480.))
                .child(v_flex().gap_2()
                    .child(div().text_size(px(metrics::small())).text_color(p.muted).child(format!("{branch} into {base}. It's pushed first when it needs to be.")))
                    .child(Textarea::new(&title).small())
                    .child(Textarea::new(&body).small())
                    .when_some(state.clone(), |d, (busy, text)| d.child(h_flex().gap_2().text_size(px(metrics::small())).text_color(if busy { p.muted } else { p.danger })
                        .when(busy, |d| d.child(super::icons::spinner(12., p.muted))).child(text))))
                .footer(h_flex().w_full().min_w_0().gap_2()
                    .when(agent != "off", |d| d.child(metrics::button("pr-draft").subtle().icon(gpui_kit_assets::IconName::Sparkles).label(format!("Write with {}", crate::ai::label(&agent))).disabled(busy).on_click(redo)))
                    .child(div().flex_1())
                    .child(metrics::button("pr-create-draft").ghost().label("Create as draft").disabled(empty).on_click(create(true)))
                    .child(metrics::button("pr-create").primary().label("Create pull request").disabled(empty).on_click(create(false))))
        });
    }

    /// Has the agent write the pull request's title and description (only into empty boxes, unless `replace`).
    fn draft_pr(&mut self, root: PathBuf, base: String, title: Entity<TextareaState>, body: Entity<TextareaState>, status: std::rc::Rc<std::cell::RefCell<Option<(bool, String)>>>, replace: bool, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.state.settings.commit_agent.clone();
        if agent == "off" { return; }
        *status.borrow_mut() = Some((true, format!("Writing the pull request with {}…", crate::ai::label(&agent))));
        window.refresh();
        cx.spawn_in(window, async move |_, cx| {
            let result = cx.background_spawn(async move {
                let (context, template) = crate::git::pr_context(&root, &base);
                crate::ai::pr_text(&agent, &root, &base, template.as_deref(), &context)
            }).await;
            let _ = cx.update(|window, cx| {
                match result {
                    Ok((t, b)) => {
                        *status.borrow_mut() = None;
                        let b = crate::git::strip_agent_credits(&b);
                        if replace || title.read(cx).value().trim().is_empty() { title.update(cx, |s, cx| s.set_value(t, window, cx)); }
                        if replace || body.read(cx).value().trim().is_empty() { body.update(cx, |s, cx| s.set_value(b, window, cx)); }
                    }
                    Err(e) => *status.borrow_mut() = Some((false, e)),
                }
                window.refresh();
            });
        }).detach();
    }

    /// Pushes and creates the pull request in the background; opens it when it's there.
    fn create_pr(&mut self, root: PathBuf, base: String, title: String, body: String, draft: bool, cx: &mut Context<Self>) {
        if self.git_busy { return; }
        self.git_busy = true;
        // "Creating" while the branch is pushed and the pull request opened.
        self.ship_action = Some("Creating"); self.ship_agent = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let result = cx.background_spawn(async move { crate::github::create_pr(&r, &base, &title, &body, draft) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.git_busy = false;
                if !ws.ship_agent { ws.ship_action = None; }
                match result {
                    Ok(url) => { crate::ui::toast(if draft { "Draft pull request opened" } else { "Pull request opened" }, cx); if url.starts_with("http") { cx.open_url(&url); } }
                    Err(e) => crate::ui::toast(format!("Pull request: {e}"), cx),
                }
                ws.refresh_git(cx);
                ws.github_due(&root, cx);
                ws.refresh_github(true, cx);
                cx.notify();
            });
        }).detach();
    }

    /// What an agent is asked when it commits for you, as in a terminal session: look at the changes, split
    /// unrelated work into focused commits in the chosen style, and push.
    fn agent_commit_prompt(&self, push: bool) -> String {
        let style = if self.state.settings.commit_style == "conventional" {
            "Use Conventional Commits (`type(scope): summary` or `type: summary`; types: feat, fix, chore, docs, refactor, test, perf, build, ci, style)."
        } else { "Write the messages in the style and language of this repository's recent commits." };
        let push_step = if push {
            "3. Push: if `git rev-parse --abbrev-ref --symbolic-full-name @{upstream}` fails, run `git push --set-upstream origin HEAD`; otherwise run `git push`."
        } else { "3. Stop after committing; don't push or contact the remote." };
        let credits = if self.state.settings.hide_agent_credits { " Add no co-author or tool attribution lines." } else { "" };
        format!("Commit the current work.\n1. Inspect the diff (`git status --short`, `git diff --stat`, `git diff --cached --stat`, then the relevant hunks) before choosing commit boundaries and messages. Don't review or change the code.\n2. Commit all uncommitted changes in meaningful commits: split unrelated changes and keep each commit focused, with concise imperative messages grounded in the diff. {style}{credits}\n{push_step}\nThen briefly list the commits you made{}.", if push { " and confirm the push" } else { "" })
    }

    pub(crate) fn agent_commit(&mut self, push: bool, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = self.agent_commit_prompt(push);
        self.agent_task(if push { "commit_push" } else { "commit" }, prompt, "commit", window, cx);
    }

    /// Asks an agent to get the branch's failing checks green.
    pub(crate) fn agent_fix_ci(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (name, url) = self.branch_checks().map(|c| (c.name.clone(), c.url.clone().unwrap_or_default())).unwrap_or_default();
        let prompt = format!("CI is failing on this branch ({name}{}). Find out why: `gh pr checks` or `gh run list --branch \"$(git branch --show-current)\"`, then `gh run view <id> --log-failed`. Fix the cause in the code (don't disable or skip the check), run what you can locally to confirm, then commit with a concise imperative message and push.", if url.is_empty() { String::new() } else { format!(", {url}") });
        self.agent_task("fix_ci", prompt, "fix CI", window, cx);
    }

    /// Asks an agent to work through the review on the branch's pull request (a reviewer asked for changes).
    pub(crate) fn agent_fix_comments(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = format!("A reviewer asked for changes on pull request #{number}. Read the review and its comments: `gh pr view {number} --comments` and `gh api repos/{{owner}}/{{repo}}/pulls/{number}/comments`. Address each point in the code (ask me when a comment is unclear or you disagree), run what you can locally to confirm, then commit with a concise imperative message and push.");
        self.agent_task("fix_comments", prompt, "fix the review comments", window, cx);
    }

    /// Asks an agent why GitHub blocks merging the branch's pull request, and to fix what it can.
    pub(crate) fn agent_investigate_merge(&mut self, number: u64, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = format!("GitHub reports that merging pull request #{number} is blocked. Find out why: `gh pr view {number} --json mergeStateStatus,mergeable,reviewDecision,statusCheckRollup` and the base branch's protection rules (`gh api repos/{{owner}}/{{repo}}/branches/<base>/protection`). Fix what can be fixed from this branch (failing required checks, an outdated branch, unsigned commits), commit and push; tell me plainly what needs a person (an approval, an admin setting).");
        self.agent_task("fix_merge_blocked", prompt, "investigate the merge blocker", window, cx);
    }

    /// Marks the branch's draft pull request ready for review.
    pub(crate) fn ready_pr(&mut self, number: u64, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        self.run_git(root.clone(), move |r| crate::github::ready_pr(r, number).map_err(|e| anyhow::anyhow!(e)), cx);
        self.github_due(&root, cx);
    }

    /// Asks an agent to resolve the merge conflicts in the working tree.
    pub(crate) fn agent_resolve(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let prompt = "This repository has merge conflicts. Run `git status` to find them, resolve each conflicted file keeping the intent of both sides (ask me if one side should win and it isn't clear), remove every conflict marker, build or test what you can, then stage the files and conclude the merge with `git commit --no-edit`. Don't push.".to_string();
        self.agent_task("resolve_conflicts", prompt, "resolve the conflicts", window, cx);
    }

    /// Asks an agent to open the branch's pull request: push, write title and description, `gh pr create`.
    pub(crate) fn agent_create_pr(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let base = self.base_branch().unwrap_or_else(|| "main".into());
        let prompt = format!("Open a pull request for this branch into {base}. Push it first (`git push --set-upstream origin HEAD` when it has no upstream). Write the title (imperative mood, under 70 characters) and a short markdown description from its commits since {base} and what they change; follow the repository's pull request template when it has one (.github/pull_request_template.md). Then run `gh pr create --base {base} --title <title> --body-file <file>` and print the pull request's address.");
        self.agent_task("create_pr", prompt, "open the pull request", window, cx);
    }

    /// A step's routing here: this project's own when its scope is "This project", else the global one, with the
    /// defaults filled in (`store::ActionRoute::resolved`).
    pub(crate) fn action_route(&self, action: &str) -> crate::store::ActionRoute {
        let project = self.route_scope_key().and_then(|k| self.state.project_action_routes.get(&k)).and_then(|m| m.get(action));
        project.or_else(|| self.state.settings.action_routes.get(action)).cloned().unwrap_or_default().resolved(action)
    }

    /// The key of the current project's own routing: its main folder (shared by all its worktrees).
    pub(crate) fn route_scope_key(&self) -> Option<String> {
        let pr = self.current()?;
        Some(pr.worktrees.iter().find(|w| w.main).map(|w| w.path.clone()).unwrap_or_else(|| pr.root.clone()).display().to_string())
    }

    /// Hands a ship step to an agent, routed as Settings › Actions says: by the
    /// step's click or ⌘-click mode, "Reuse tab (prepare)" puts the prompt in the agent already open in this
    /// project (it knows why the changes were made) to be sent with Return, "Reuse tab (submit)" sends it there,
    /// and "New tab (submit)" starts the step's agent and model in a new tab with it. With no agent open here,
    /// the reuse modes start a new tab too.
    pub(crate) fn agent_task(&mut self, action: &str, prompt: String, what: &str, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let cmd = std::mem::take(&mut self.agent_cmd);
        let route = self.action_route(action);
        let mode = match route.mode(cmd) { "dialog" => "prepare", m => m }.to_string();
        let running = if mode == "new" { None } else {
            self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Terminal { view, .. } => Some((t.id, view.clone())), _ => None })
                .filter(|(_, v)| { let r = v.read(cx); r.active_agent.is_some() && !r.busy && r.cwd.starts_with(&root) })
                .max_by_key(|(id, _)| Some(*id) == self.active_tab)
        };
        match running {
            Some((id, view)) if mode == "send" => {
                view.update(cx, |v, cx| v.send_prompt(&prompt, cx));
                self.activate_tab(id, cx);
                crate::ui::toast(format!("Asked the agent in this tab to {what}"), cx);
            }
            Some((id, view)) => {
                view.update(cx, |v, _| v.prepare_prompt(&prompt));
                self.activate_tab(id, cx);
                view.update(cx, |v, cx| v.focus(window, cx));
                // Not sent yet: the button doesn't claim the agent is at it until it is.
                if self.ship_agent { self.ship_agent = false; self.ship_action = None; }
                crate::ui::toast(format!("The prompt to {what} is ready in this tab: press Return to send it"), cx);
            }
            None => {
                // The step's agent, else the commit-message agent, else any agent here; with the step's model.
                let wanted = if route.agent.is_empty() { self.state.settings.commit_agent.clone() } else { route.agent.clone() };
                let tool = self.cli_tools.iter().find(|t| crate::resume::base(&t.command) == wanted || t.key == wanted).cloned()
                    .or_else(|| self.cli_tools.iter().find(|t| t.key != "ssh").cloned());
                match tool {
                    Some(mut tool) => {
                        if !route.model.is_empty() { tool.args.extend(["--model".to_string(), route.model.clone()]); }
                        self.ask_agent(root, prompt, tool, window, cx)
                    }
                    None => crate::ui::toast("No coding agent found on this computer.", cx),
                }
            }
        }
    }

    /// Merges the branch's pull request on GitHub (see `ShipSpecial`).
    pub(crate) fn merge_pr(&mut self, number: u64, method: &'static str, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        self.run_git(root.clone(), move |r| crate::github::merge_pr(r, number, method).map_err(|e| anyhow::anyhow!(e)), cx);
        self.github_due(&root, cx);
    }

    /// The message as it will be committed: without AI agent credits unless the user keeps them.
    pub(crate) fn commit_text(&self, message: &str) -> String {
        let mut m = if self.state.settings.hide_agent_credits { crate::git::strip_agent_credits(message) } else { message.to_string() };
        if self.state.settings.clean_hidden_chars { m = crate::hidden::clean(&m); }
        m
    }

    /// The commit as a background job: cleans invisible characters from the files it stages (when that
    /// option is on), then commits and optionally pushes.
    pub(crate) fn commit_op(&self, stage_paths: Vec<PathBuf>, message: &str, push: bool) -> impl FnOnce(&Path) -> anyhow::Result<String> + Send + 'static {
        let message = self.commit_text(message);
        let clean = self.state.settings.clean_hidden_chars;
        move |r: &Path| {
            if clean { for p in &stage_paths { let _ = crate::hidden::clean_file(p); } }
            crate::git::commit_and_push(r, &stage_paths, &message, push)
        }
    }

    /// Removes invisible characters from the given files now (Changes panel action).
    pub(crate) fn clean_hidden(&mut self, root: PathBuf, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        self.run_git(root, move |_| {
            let mut total = 0;
            for f in &files { total += crate::hidden::clean_file(f)?; }
            Ok(format!("Removed {total} hidden character{} from {} file{}", if total == 1 { "" } else { "s" }, files.len(), if files.len() == 1 { "" } else { "s" }))
        }, cx);
    }

    /// Asks the configured CLI agent for a commit message: from scratch (it lands only if the box is still
    /// empty), or from the user's `draft` (it replaces the draft). The agent gets the branch, the files, the
    /// diff, recent subjects and the chosen style (see `ai::commit_prompt`).
    pub(crate) fn draft_commit_message(&mut self, root: PathBuf, paths: Vec<PathBuf>, input: Entity<TextareaState>, status: std::rc::Rc<std::cell::RefCell<Option<(bool, String)>>>, draft: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let agent = self.state.settings.commit_agent.clone();
        if agent == "off" { return; }
        *status.borrow_mut() = Some((true, format!("{} with {}…", if draft.is_some() { "Polishing your message" } else { "Writing a message" }, crate::ai::label(&agent))));
        window.refresh();
        // The files being committed: the ones about to be staged, else those already staged.
        let files = self.changes.iter().filter(|c| if paths.is_empty() { c.staged } else { paths.contains(&root.join(&c.path)) })
            .map(|c| format!("{} {}", c.status, c.path)).collect::<Vec<_>>().join("\n");
        let mut context = crate::ai::MessageContext { branch: self.git_status.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default(), files, recent: String::new(), draft: draft.clone(), conventional: self.state.settings.commit_style == "conventional" };
        let replace = draft.is_some();
        cx.spawn_in(window, async move |_, cx| {
            let result = cx.background_spawn(async move {
                let diff = crate::git::diff_for_message(&root, &paths);
                context.recent = crate::git::recent_subjects(&root);
                crate::ai::commit_message(&agent, &root, &diff, &context)
            }).await;
            let _ = cx.update(|window, cx| {
                match result {
                    Ok(message) => {
                        *status.borrow_mut() = None;
                        if replace || input.read(cx).value().trim().is_empty() { let message = crate::git::strip_agent_credits(&message); input.update(cx, |s, cx| s.set_value(message, window, cx)); }
                    }
                    Err(error) => *status.borrow_mut() = Some((false, error)),
                }
                window.refresh();
            });
        }).detach();
    }
}
