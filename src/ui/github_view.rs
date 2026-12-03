//! GitHub in Parcel's own places, read in the background with `gh` (see `crate::github`):
//! - History: the branch's CI line and the pull requests that concern you (yours, the branch's, asked of you);
//! - the ship card: the branch's pull request and its checks, or a link to open one; a deploy over failing
//!   checks says so;
//! - the bottom bar's dot turns red while the branch's checks fail; History's tab label shows ✕;
//! - the project's Notes page: its open issues, with Ask (an agent on it) and Pull in (into the goal);
//! - a notification when the branch's checks finish, your pull request is reviewed, or a review is asked of you.
use super::*;
use super::theme::Palette;
use super::view::Tipped as _;
use crate::github::{CheckState, Checks, Pr, Review, Snapshot};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex, menu::{ContextMenuExt as _, PopupMenuItem}};
use gpui_kit_assets::IconName;

/// How often a project's GitHub state is read again: sooner while checks run.
const FRESH_SECS: u64 = 120;
const RUNNING_SECS: u64 = 20;

impl Workspace {
    /// The current project's GitHub state, when it has been read.
    pub(crate) fn github_now(&self) -> Option<&Snapshot> {
        self.current().and_then(|p| self.github.get(&p.root)).filter(|s| s.error.is_none())
    }

    /// The current branch's checks (its pull request's, else its latest runs').
    pub(crate) fn branch_checks(&self) -> Option<&Checks> {
        let branch = self.git_status.as_ref()?.branch.as_deref()?;
        self.github_now()?.checks_for(branch)
    }

    /// The current branch's open pull request.
    pub(crate) fn branch_pr(&self) -> Option<&Pr> {
        let branch = self.git_status.as_ref()?.branch.as_deref()?;
        self.github_now()?.pr_for(branch)
    }

    /// Reads the current project's GitHub state in the background when it's due (or `force`). The UI never
    /// waits for it: what was read last stays on screen until the new answer arrives.
    pub(crate) fn refresh_github(&mut self, force: bool, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let Some(status) = self.git_status.as_ref().filter(|s| s.has_remote) else { return };
        if self.github_loading.contains(&root) { return; }
        let running = self.branch_checks().is_some_and(|c| c.state == CheckState::Pending);
        let ttl = if running { RUNNING_SECS } else { FRESH_SECS };
        let branch = status.branch.clone();
        // A checkout makes the last read stale at once.
        let moved = self.github.get(&root).is_some_and(|s| s.branch != branch);
        if !force && !moved && self.github_at.get(&root).is_some_and(|t| t.elapsed().as_secs() < ttl) { return; }
        self.github_loading.insert(root.clone());
        self.github_at.insert(root.clone(), std::time::Instant::now());
        cx.spawn(async move |this, cx| {
            let (r, b) = (root.clone(), branch.clone());
            let (snap, track) = cx.background_spawn(async move { let t = crate::git::branch_tracking(&r); (crate::github::snapshot(&r, b.as_deref()), t) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.github_loading.remove(&root);
                // Whether branches' upstreams are gone (merged and deleted on GitHub) shows in the ship button.
                if ws.current().map(|p| &p.root) == Some(&root) { ws.branch_track = track; }
                match snap {
                    Some(s) => { ws.announce_github(&root, branch.as_deref(), &s, cx); ws.github.insert(root, s); if ws.right_tab == RightTab::Tests { ws.refresh_ci(false, cx); } }
                    None => { ws.github.remove(&root); }
                }
                cx.notify();
            });
        }).detach();
    }

    /// After a push or pull: GitHub is read again on the next tick, and more often while checks start.
    pub(crate) fn github_due(&mut self, root: &Path, _cx: &mut Context<Self>) {
        self.github_at.remove(root);
    }

    /// Tells the user what changed since the last read: the branch's checks finished, their pull request was
    /// reviewed, a review was asked of them. Nothing on the first read of a project.
    fn announce_github(&mut self, root: &Path, branch: Option<&str>, new: &Snapshot, cx: &mut Context<Self>) {
        let Some(old) = self.github.get(root).filter(|o| o.error.is_none()) else { return };
        if new.error.is_some() { return; }
        let mut news: Vec<String> = vec![];
        // Checks are compared on the same branch only; a checkout isn't news.
        if let Some(branch) = branch.filter(|_| old.branch == new.branch) {
            let (was, now) = (old.checks_for(branch).map(|c| c.state), new.checks_for(branch));
            if was == Some(CheckState::Pending) {
                match now.map(|c| (c.state, c)) {
                    Some((CheckState::Passing, _)) => news.push(format!("Checks passed on {branch}")),
                    Some((CheckState::Failing, c)) => news.push(format!("Checks failed on {branch}: {}", c.name)),
                    Some((CheckState::Stopped, _)) => news.push(format!("Checks were cancelled on {branch}")),
                    _ => {}
                }
            }
        }
        for pr in new.prs.iter().filter(|p| p.mine) {
            let before = old.prs.iter().find(|o| o.number == pr.number).map(|o| o.review);
            if before.is_some_and(|b| b != pr.review) {
                match pr.review {
                    Review::Approved => news.push(format!("#{} approved", pr.number)),
                    Review::ChangesRequested => news.push(format!("Changes requested on #{}", pr.number)),
                    _ => {}
                }
            }
        }
        for pr in new.prs.iter().filter(|p| p.asks_me) {
            if !old.prs.iter().any(|o| o.number == pr.number && o.asks_me) { news.push(format!("Review requested: #{} {}", pr.number, pr.title)); }
        }
        if news.is_empty() { return; }
        let body = news.join(" · ");
        let title = self.projects.iter().find(|p| p.root == root).map(|p| p.name.clone()).unwrap_or_else(|| "GitHub".into());
        // In front, a toast; in the background, a notification (as Settings › Notifications says).
        if self.notes.active { crate::ui::toast(body.clone(), cx); }
        self.note(notifications::NoteKind::GitHub, None, title, body, None, cx);
    }

    /// History's GitHub block: the branch's CI and the pull requests that concern you.
    pub(super) fn render_github_history(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.right_ui();
        let small = (ui - 2.).max(10.);
        let root = self.current()?.root.clone();
        let snap = self.github.get(&root)?;
        if let Some(e) = &snap.error {
            return Some(div().id("gh-error").px_2().pt_1().pb_1().text_size(px(small)).text_color(p.faint).truncate().tip(e.clone()).child("GitHub isn't reachable with gh").into_any_element());
        }
        let branch = self.git_status.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
        let mut col = v_flex().w_full().gap(px(2.));
        if let Some(c) = snap.checks_for(&branch) {
            col = col.child(checks_row("gh-branch-checks", c, &format!("on {branch}"), ui, p, Some(show_tests(cx.entity().downgrade()))));
        }
        // Yours, the branch's, and those asked of you; the branch's first.
        let mut prs: Vec<&Pr> = snap.prs.iter().filter(|x| x.branch == branch || x.mine || x.asks_me).collect();
        prs.sort_by_key(|x| (x.branch != branch, !x.asks_me, x.number));
        let more = prs.len().saturating_sub(5);
        if !prs.is_empty() {
            col = col.child(h_flex().px_2().pt_2().pb_1().gap_1p5().text_size(px(small)).text_color(p.muted)
                .child(Icon::new(IconName::GitPullRequest).size(px(12.)).text_color(p.icon))
                .child(div().font_weight(FontWeight::MEDIUM).child("Pull requests")));
            for (i, pr) in prs.into_iter().take(5).enumerate() { col = col.child(pr_row(i, pr, &branch, ui, p)); }
            if more > 0 {
                let url = snap.prs.first().map(|x| x.url.rsplit_once("/pull/").map(|(repo, _)| format!("{repo}/pulls")).unwrap_or_default()).unwrap_or_default();
                col = col.child(div().id("gh-prs-more").mx_1().px_1().py_0p5().text_size(px(small)).text_color(p.muted).cursor_pointer().rounded(px(5.)).hover(|d| d.text_color(p.text).bg(p.hover))
                    .child(format!("{more} more on GitHub")).on_click(move |_, _, cx| cx.open_url(&url)));
            }
        }
        let _ = cx;
        Some(col.into_any_element())
    }

    /// The ship card's GitHub line: the branch's pull request (number, review, checks), else the branch's
    /// checks, else a link to open a pull request for a branch that isn't the default one.
    pub(super) fn render_github_ship_line(&self, p: &Palette, this: WeakEntity<Workspace>) -> Option<AnyElement> {
        let ui = self.right_ui();
        let small = (ui - 1.5).max(10.);
        let status = self.git_status.as_ref()?;
        if let Some(pr) = self.branch_pr() {
            let url = pr.url.clone();
            let color = review_color(pr, p);
            return Some(h_flex().id("ship-pr").min_w_0().h(px(22.)).px_1().gap_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .text_size(px(small)).text_color(p.muted).tip(format!("#{} {} · open on GitHub", pr.number, pr.title))
                .child(Icon::new(if pr.draft { IconName::GitPullRequestDraft } else { IconName::GitPullRequest }).size(px(12.)).text_color(color))
                .child(div().flex_shrink_0().text_color(p.text).child(format!("#{}", pr.number)))
                .child(div().min_w_0().truncate().child(pr.status()))
                .when_some(pr.checks.as_ref(), |d, c| d.child(div().flex_shrink_0().child(check_icon(c.state, 11., p))))
                .on_click(move |_, _, cx| cx.open_url(&url)).into_any_element());
        }
        if let Some(c) = self.branch_checks() {
            let branch = status.branch.clone().unwrap_or_default();
            return Some(checks_row("ship-checks", c, &format!("on {branch}"), ui, p, Some(show_tests(this.clone()))).into_any_element());
        }
        let base = self.base_branch();
        let branch = status.branch.clone()?;
        if base.as_deref() == Some(branch.as_str()) || status.upstream.is_none() { return None; }
        let url = status.pr_url.clone()?;
        Some(h_flex().id("ship-open-pr").h(px(22.)).px_1().gap_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover).text_color(p.text))
            .text_size(px(small)).text_color(p.muted).tip("Write and open a pull request for this branch")
            .child(Icon::new(IconName::GitPullRequestCreate).size(px(12.)).text_color(p.icon))
            .child(div().child("Create pull request…"))
            .on_click(move |_, w, cx| { let _ = &url; let _ = this.update(cx, |ws, cx| ws.pr_dialog(w, cx)); }).into_any_element())
    }

    /// The project's open GitHub issues on its Notes page: assigned to you first. Click opens it; Ask starts an
    /// agent on it, Pull in adds it to the goal's steps.
    pub(super) fn render_issues(&self, root: &Path, key: &str, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let snap = self.github.get(root).filter(|s| s.error.is_none())?;
        if snap.issues.is_empty() { return None; }
        let ui = self.ui_size();
        let small = (ui - 1.).max(10.);
        let tools: Vec<crate::agents::CliTool> = self.cli_tools.iter().filter(|t| t.key != "ssh").cloned().collect();
        let goal_open = self.goals.get(key).is_some_and(|g| g.goal.is_open());
        let ground = p.card;
        let mut list = v_flex().gap_0p5().child(h_flex().gap_2().items_baseline()
            .child(div().text_size(px(small)).font_weight(FontWeight::SEMIBOLD).text_color(p.muted).child("Issues on GitHub"))
            .child(div().text_size(px(small - 1.)).text_color(p.faint).child(format!("{} open", snap.issues.len()))));
        for (i, issue) in snap.issues.iter().take(15).enumerate() {
            let prompt = format!("Work on GitHub issue #{}: {}\n{}", issue.number, issue.title, issue.url);
            let step = format!("#{} {}", issue.number, issue.title);
            let url = issue.url.clone();
            let mut buttons: Vec<AnyElement> = vec![];
            if goal_open {
                let key = key.to_string();
                buttons.push(text_button(format!("issue-pull-{i}"), "Pull in", "Add it to the goal's steps", p)
                    .on_click(cx.listener(move |ws, _, w, cx| { let step = step.clone(); ws.edit_goal(&key, move |t| Some(crate::goal::add_item(t, crate::goal::Section::Steps, &step)), w, cx); }))
                    .into_any_element());
            }
            if let Some(first) = tools.first().cloned() {
                let others = tools[1..].to_vec();
                let r = root.to_path_buf();
                let ask = text_button(format!("issue-ask-{i}"), "Ask", if others.is_empty() { "Start an agent on this issue" } else { "Start an agent on this issue. Right-click for another agent" }, p)
                    .on_click(cx.listener({ let (prompt, r) = (prompt.clone(), r.clone()); move |ws, _, w, cx| ws.ask_agent(r.clone(), prompt.clone(), first.clone(), w, cx) }));
                if others.is_empty() { buttons.push(ask.into_any_element()); } else {
                    let this = cx.entity().downgrade();
                    buttons.push(div().child(ask).context_menu(move |menu, _, _| others.iter().fold(menu, |menu, tool| {
                        let (this, prompt, root, tool) = (this.clone(), prompt.clone(), r.clone(), tool.clone());
                        menu.item(PopupMenuItem::new(format!("Ask {}", tool.name)).on_click(move |_, w, cx| { let _ = this.update(cx, |ws, cx| ws.ask_agent(root.clone(), prompt.clone(), tool.clone(), w, cx)); }))
                    })).into_any_element());
                }
            }
            list = list.child(h_flex().id(("issue", i)).group("gh-issue").relative().min_h(px(30.)).gap_2p5().cursor_pointer()
                .tip(issue.url.clone())
                .child(Icon::new(IconName::CircleDot).size(px(13.)).text_color(if issue.mine { p.accent } else { p.success }))
                .child(div().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(format!("#{}", issue.number)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(issue.title.clone()))
                .when(issue.mine, |d| d.child(div().flex_shrink_0().text_size(px(small - 1.)).text_color(p.accent).child("assigned to you")))
                .children(issue.labels.first().map(|l| div().flex_shrink_0().px_1p5().rounded(px(4.)).bg(p.hover_strong).text_size(px(small - 1.)).text_color(p.muted).child(l.clone())))
                // Hover actions overlay the end of the row, fading into the page.
                .child(h_flex().absolute().top_0().bottom_0().right_0().pl(px(28.)).gap_0p5().items_center()
                    .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.3)))
                    .opacity(0.).group_hover("gh-issue", |s| s.opacity(1.))
                    .children(buttons))
                .on_click(move |_, _, cx| cx.open_url(&url)));
        }
        Some(list.into_any_element())
    }
}

/// A small text button for hover actions (Ask, Pull in), which never starts the row's own click.
fn text_button(id: String, text: &str, tip: &'static str, p: &Palette) -> Stateful<Div> {
    div().id(SharedString::from(id)).h(px(20.)).px_1p5().flex().items_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
        .text_size(px(metrics::small())).text_color(p.muted).child(text.to_string()).tip(tip)
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

pub(super) fn check_icon(state: CheckState, size: f32, p: &Palette) -> AnyElement {
    match state {
        CheckState::Pending => super::icons::spinner(size, p.warning).into_any_element(),
        CheckState::Passing => Icon::new(IconName::CircleCheck).size(px(size)).text_color(p.success).into_any_element(),
        CheckState::Failing => Icon::new(IconName::CircleX).size(px(size)).text_color(p.danger).into_any_element(),
        CheckState::Stopped => Icon::new(IconName::CircleMinus).size(px(size)).text_color(p.muted).into_any_element(),
    }
}

/// "✓ Checks passing on main · build" — opens the check's page.
/// With `go`, a click opens it (the Tests tab, where the jobs are); without, the check's page on GitHub.
type Go = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;
fn checks_row(id: &'static str, c: &Checks, place: &str, ui: f32, p: &Palette, go: Option<Go>) -> Stateful<Div> {
    let small = (ui - 1.5).max(10.);
    let url = if go.is_some() { None } else { c.url.clone() };
    let color = match c.state { CheckState::Failing => p.danger, _ => p.muted };
    h_flex().id(id).min_w_0().h(px(24.)).px_2().gap_1p5().rounded(px(6.)).text_size(px(small)).text_color(color)
        .child(check_icon(c.state, 12., p))
        .child(div().flex_shrink_0().child(format!("{} {place}", c.label())))
        .when(!c.name.is_empty() && c.state != CheckState::Passing, |d| d.child(div().min_w_0().truncate().text_color(p.faint).child(format!("· {}", c.name))))
        .when_some(url, |d, url| d.cursor_pointer().hover(|d| d.bg(p.hover)).tip("Open on GitHub").on_click(move |_, _, cx| cx.open_url(&url)))
        .when_some(go, |d, go| d.cursor_pointer().hover(|d| d.bg(p.hover)).tip("Show the jobs and what failed").on_click(go))
}

/// Opens the Tests tab of the right panel.
fn show_tests(this: WeakEntity<Workspace>) -> Go {
    Box::new(move |_, _, cx| { let _ = this.update(cx, |ws, cx| ws.set_right_tab(RightTab::Tests, cx)); })
}

fn review_color(pr: &Pr, p: &Palette) -> Hsla {
    if pr.draft { return p.faint; }
    match pr.review { Review::Approved => p.success, Review::ChangesRequested => p.danger, _ => p.accent }
}

fn pr_row(i: usize, pr: &Pr, branch: &str, ui: f32, p: &Palette) -> Stateful<Div> {
    let small = (ui - 2.).max(10.);
    let url = pr.url.clone();
    let here = pr.branch == branch;
    let who = if pr.asks_me { "review requested from you".to_string() } else if here { "this branch".to_string() } else { pr.branch.clone() };
    v_flex().id(("gh-pr", i)).flex_shrink_0().px_2().py_1p5().gap_0p5().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover)).tip("Open on GitHub")
        .child(h_flex().min_w_0().gap_1p5()
            .child(Icon::new(if pr.draft { IconName::GitPullRequestDraft } else { IconName::GitPullRequest }).size(px(12.)).text_color(review_color(pr, p)))
            .child(div().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(pr.title.clone())))
        .child(h_flex().min_w_0().gap_2().text_size(px(small)).text_color(p.faint)
            .child(div().flex_shrink_0().child(format!("#{}", pr.number)))
            .child(div().min_w_0().truncate().text_color(if pr.asks_me { p.accent } else { p.faint }).child(who))
            .when(!pr.status().is_empty(), |d| d.child(div().min_w_0().truncate().child(pr.status())))
            .when_some(pr.checks.as_ref(), |d, c| d.child(div().flex_shrink_0().child(check_icon(c.state, 10., p)))))
        .on_click(move |_, _, cx| cx.open_url(&url))
}
