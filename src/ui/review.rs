//! Second opinion: what one agent just did, handed to another agent to review, and the review handed back.
//!
//! The person stays in charge of every hop. "Second opinion" on an agent's tab (it shows once the agent has
//! finished a turn) starts the reviewer, a different agent by default, in a tab beside it with what the agent
//! was asked, what it said and which files changed; the reviewer reads the diff and doesn't edit. When it is
//! done, "Send to Claude Code" (on either tab) gives the review to the first agent, at once or as soon as it
//! is free. Agents never write to each other on their own, so nothing can loop.
use super::*;
use super::theme::Palette;
use super::view::{Tipped as _, small_button};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

/// Where a second opinion is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReviewState {
    /// The reviewer was asked and hasn't said it is done.
    Asked,
    /// The review is there to hand back.
    Ready,
    /// Handed back while the first agent was working: it goes in when that turn ends.
    Queued,
    Sent,
}

/// One second opinion: the agent's tab, the reviewer's tab, where it stands.
pub(crate) struct Review {
    pub source: u64,
    pub reviewer: u64,
    pub state: ReviewState,
    /// The review's text while it waits for the first agent to be free (`Queued`).
    pub pending: Option<String>,
    /// The reviewer has been seen working since it was asked: an agent without hooks says it is done only by
    /// going quiet, which counts once it has worked.
    pub seen_busy: std::cell::Cell<bool>,
}

/// What a tab shows of a second opinion, worked out from the review and both terminals.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReviewShow { Working, Waiting, Ready, Queued, Sent }

/// How the review prompt is put together, from what was read in the background.
pub(crate) struct ReviewContext { pub asked: Option<String>, pub said: Option<String>, pub branch: Option<String>, pub changes: Vec<(char, String)> }

/// Cuts `text` to about `max` characters, keeping its lines, with a note when something was left out.
fn cut(text: &str, max: usize) -> String {
    let text = text.trim();
    if text.chars().count() <= max { return text.to_string(); }
    let mut out: String = text.chars().take(max).collect();
    if let Some(i) = out.rfind('\n').filter(|i| *i > max / 2) { out.truncate(i); }
    out.push_str("\n[…]");
    out
}

/// The prompt that asks `reviewer` for a second opinion on what `agent` did in terminal `term` (None: a reviewer
/// that can't reach Parcel to read it, such as Codex in its read-only sandbox, which shuts out local sockets).
pub(crate) fn review_prompt(agent: &str, term: Option<&str>, c: &ReviewContext) -> String {
    let mut s = format!("Second opinion: {agent} just worked in this repository{}. Review its work. Don't edit any files; this is a review only.\n",
        c.branch.as_deref().map(|b| format!(" (branch {b})")).unwrap_or_default());
    if let Some(asked) = c.asked.as_deref() { s.push_str(&format!("\nWhat it was asked:\n{}\n", cut(asked, 1200))); }
    if let Some(said) = c.said.as_deref() { s.push_str(&format!("\nWhat it said it did:\n{}\n", cut(said, 2400))); }
    if c.changes.is_empty() {
        s.push_str("\nGit shows no uncommitted changes; look at the latest commits (`git log -3 --stat`, `git show`).\n");
    } else {
        s.push_str("\nChanged files:\n");
        for (st, path) in c.changes.iter().take(40) { s.push_str(&format!("{st} {path}\n")); }
        if c.changes.len() > 40 { s.push_str(&format!("…and {} more\n", c.changes.len() - 40)); }
        s.push_str("\nRead them with `git diff` (and `git diff --staged`; new files whole).\n");
    }
    if let Some(term) = term { s.push_str(&format!("Its terminal, if you need more: `parcel read {term}`.\n")); }
    s.push_str("\nReply with the problems first, most serious first, each with file:line and why it matters: bugs, broken edge cases, security, and anything the request asked for that is missing. Skip style nits. If it looks right, say so in one line.");
    s
}

/// The prompt that gives `reviewer`'s review back to the agent that did the work.
pub(crate) fn handback_prompt(reviewer: &str, review: &str) -> String {
    format!("A second opinion from {reviewer} on your last change:\n\n{}\n\nCheck each point against the code. Fix the ones that hold up, and tell me which ones you disagree with and why.", cut(review, 20000))
}

impl Workspace {
    /// The terminal view of a tab, when it is a terminal.
    fn term_of(&self, tab: u64) -> Option<Entity<TerminalView>> {
        match self.tab(tab).map(|t| &t.kind) { Some(TabKind::Terminal { view, .. }) => Some(view.clone()), _ => None }
    }

    /// The agent a terminal tab runs (its own, or the one started in it), never ssh.
    pub(crate) fn tab_agent(&self, tab: u64, cx: &App) -> Option<String> {
        let Some(TabKind::Terminal { view, agent, .. }) = self.tab(tab).map(|t| &t.kind) else { return None };
        agent.clone().or_else(|| view.read(cx).active_agent.clone()).filter(|a| a != "ssh")
    }

    /// How a tab is called where a second opinion names it: the agent ("Claude Code").
    fn agent_label(&self, tab: u64, cx: &App) -> String {
        self.tab_agent(tab, cx).map(|a| super::notifications::agent_name(&a)).unwrap_or_else(|| "the agent".into())
    }

    /// Agents that can give a second opinion on `source`'s work: the installed ones, the one asked last first,
    /// then the others in the New menu's order, the reviewed agent itself last (a fresh session of it).
    pub(crate) fn reviewers_for(&self, source: u64, cx: &App) -> Vec<crate::agents::CliTool> {
        let own = self.tab_agent(source, cx).map(|a| crate::resume::base(&a).to_string());
        let mut tools: Vec<crate::agents::CliTool> = self.cli_tools.iter().filter(|t| t.key != "ssh").cloned().collect();
        let last = self.state.settings.review_agent.clone();
        tools.sort_by_key(|t| {
            let same = own.as_deref() == Some(crate::resume::base(&t.command).as_str());
            (same, !(t.key == last && !last.is_empty()), super::view::tool_rank_of(&t.command))
        });
        tools
    }

    /// The second opinion a tab takes part in, as the reviewed agent or as the reviewer (the newest one).
    pub(crate) fn review_of_tab(&self, tab: u64) -> Option<&Review> {
        self.reviews.iter().rev().find(|r| r.source == tab || r.reviewer == tab)
    }

    /// What a review shows now. A reviewer at work is working whatever the review says (a restored review whose
    /// agent picked up again, an agent asked again).
    pub(crate) fn review_show(&self, r: &Review, cx: &App) -> ReviewShow {
        let reviewer = self.term_of(r.reviewer).map(|v| { let v = v.read(cx); (v.busy, v.needs_attention, v.exited) });
        let Some((busy, waiting, exited)) = reviewer else { return ReviewShow::Sent };
        if busy { r.seen_busy.set(true); }
        match r.state {
            ReviewState::Sent => ReviewShow::Sent,
            ReviewState::Queued => ReviewShow::Queued,
            _ if waiting => ReviewShow::Waiting,
            _ if busy => ReviewShow::Working,
            ReviewState::Asked if !r.seen_busy.get() && !exited => ReviewShow::Working,
            _ => ReviewShow::Ready,
        }
    }

    /// Whether an agent's tab offers a second opinion now: an agent that has finished a turn, is free, and
    /// isn't already being reviewed.
    pub(crate) fn can_review(&self, tab: u64, cx: &App) -> bool {
        let Some(view) = self.term_of(tab) else { return false };
        if self.tab_agent(tab, cx).is_none() || self.reviewers_for(tab, cx).is_empty() { return false; }
        let v = view.read(cx);
        if !v.ready || v.exited || v.busy || v.needs_attention { return false; }
        if v.agent_session.is_none() && !self.turned.contains(&v.id) && !self.tab_talk.contains_key(&tab) { return false; }
        // Being a reviewer itself: its review is handed back, not reviewed again.
        if self.reviews.iter().any(|r| r.reviewer == tab && r.state != ReviewState::Sent) { return false; }
        !self.reviews.iter().any(|r| r.source == tab && r.state != ReviewState::Sent && self.term_of(r.reviewer).is_some())
    }

    /// Asks for a second opinion on `source`'s work: `tool` (None: the one asked last, else the first other
    /// agent). What the agent was asked and said, and the changed files, are read in the background; then the
    /// reviewer starts in a tab right after the agent's, or, when this agent already has a reviewer of that kind
    /// that is free, is asked there again. The person stays on the agent's tab, which shows the review coming.
    pub(crate) fn second_opinion(&mut self, source: u64, tool: Option<crate::agents::CliTool>, window: &mut Window, cx: &mut Context<Self>) {
        self.review_menu = None;
        let Some(view) = self.term_of(source) else { return };
        let Some(tool) = tool.or_else(|| self.reviewers_for(source, cx).into_iter().next()) else {
            crate::ui::toast("Install another coding agent (Codex, Antigravity…) to get a second opinion", cx);
            return;
        };
        if self.state.settings.review_agent != tool.key { self.state.settings.review_agent = tool.key.clone(); self.save_state(); }
        let (cwd, session, term_id, reader) = { let v = view.read(cx); (v.cwd.clone(), v.agent_session.clone(), v.id.clone(), v.reader()) };
        let agent = self.agent_label(source, cx);
        // A reviewer of this kind already linked to this agent and free: asked again there, with its context.
        let again = self.reviews.iter().rev()
            .filter(|r| r.source == source)
            .filter_map(|r| self.term_of(r.reviewer).map(|v| (r.reviewer, v)))
            .find(|(id, v)| { let v = v.read(cx); !v.exited && !v.busy && self.tab_agent(*id, cx).is_some_and(|a| crate::resume::base(&a) == crate::resume::base(&tool.command)) })
            .map(|(id, _)| id);
        cx.spawn_in(window, async move |this, cx| {
            let ctx = cx.background_spawn(async move {
                let asked = session.as_deref().and_then(crate::hooks::last_turn_prompt);
                // An agent whose conversation Parcel can't read: what its screen shows instead.
                let said = session.as_deref().and_then(crate::hooks::last_turn_reply)
                    .or_else(|| Some(reader(40).join("\n")).filter(|s| !s.trim().is_empty()));
                let git = cwd.join(".git").exists() || crate::git::branch(&cwd).is_some();
                let changes = if git { crate::git::changes(&cwd).unwrap_or_default().into_iter().map(|c| (c.status, c.path)).collect() } else { vec![] };
                let branch = if git { crate::git::branch(&cwd) } else { None };
                (cwd, ReviewContext { asked, said, branch, changes })
            }).await;
            let _ = this.update_in(cx, |ws, window, cx| {
                let (cwd, ctx) = ctx;
                let sandboxed = crate::resume::base(&tool.command) == "codex";
                let prompt = review_prompt(&agent, (!sandboxed).then_some(term_id.as_str()), &ctx);
                ws.start_review(source, tool, again, cwd, prompt, window, cx);
            });
        }).detach();
    }

    fn start_review(&mut self, source: u64, tool: crate::agents::CliTool, again: Option<u64>, cwd: PathBuf, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab(source).is_none() { return; }
        let reviewer = match again.and_then(|id| self.term_of(id).map(|v| (id, v))) {
            Some((id, view)) => { view.update(cx, |v, cx| v.send_prompt(&prompt, cx)); id }
            None => {
                // Codex can be held to reading: a sandbox that lets it run `git diff` and nothing that writes
                // (and, being given, keeps the permission bypass from replacing it).
                let mut tool = tool;
                if crate::resume::base(&tool.command) == "codex" { tool.args.extend(["--sandbox", "read-only", "--ask-for-approval", "never"].map(String::from)); }
                let (tool, env) = tool.with_bypass(self.state.settings.bypass_permissions);
                let tool = super::goals::with_prompt(tool, &prompt);
                let line = tool.line_for_shell(&self.state.settings.shell);
                let Some(view) = self.launch_terminal(cwd, "Second opinion".into(), Some(tool.command.clone()), Some(line), env, window, cx) else { return };
                let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view: v, .. } if *v == view)).map(|t| t.id) else { return };
                view.update(cx, |v, _| v.prompted = true);
                // Beside the agent it reviews, in the same project's row.
                if let (Some(from), Some(at)) = (self.tabs.iter().position(|t| t.id == id), self.tabs.iter().position(|t| t.id == source)) {
                    let tab = self.tabs.remove(from);
                    let at = if from < at { at } else { at + 1 };
                    self.tabs.insert(at.min(self.tabs.len()), tab);
                }
                // The read borrow ends before the write: in an `if let` it would live through the body and panic.
                let home = self.tab_homes.borrow().get(&source).cloned();
                if let Some(home) = home { self.tab_homes.borrow_mut().insert(id, home); }
                id
            }
        };
        self.reviews.retain(|r| !(r.reviewer == reviewer));
        self.reviews.push(Review { source, reviewer, state: ReviewState::Asked, pending: None, seen_busy: std::cell::Cell::new(again.is_some()) });
        // The person stays where they were: the agent's tab, which now shows the review coming.
        self.activate_tab(source, cx);
        self.sync_terminals(cx);
        cx.notify();
    }

    /// Gives the review of the second opinion `reviewer` gave back to the agent it reviewed: at once when that
    /// agent is free, else as soon as its turn ends. Read in the background from the reviewer's conversation
    /// (or its screen, for an agent whose conversation Parcel can't read).
    pub(crate) fn hand_back(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        let Some(r) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer) else { return };
        let source = r.source;
        let Some(view) = self.term_of(reviewer) else { return };
        if self.term_of(source).is_none_or(|v| v.read(cx).exited) {
            crate::ui::toast(format!("{}'s tab is closed", self.agent_label(source, cx)), cx);
            return;
        }
        let (session, reader) = { let v = view.read(cx); (v.agent_session.clone(), v.reader()) };
        let name = self.agent_label(reviewer, cx);
        cx.spawn(async move |this, cx| {
            let text = cx.background_spawn(async move {
                session.as_deref().and_then(crate::hooks::last_turn_reply).unwrap_or_else(|| reader(80).join("\n"))
            }).await;
            let _ = this.update(cx, |ws, cx| {
                let prompt = handback_prompt(&name, &text);
                let busy = ws.term_of(source).is_some_and(|v| { let v = v.read(cx); v.busy || v.needs_attention });
                let Some(r) = ws.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) else { return };
                if busy {
                    r.state = ReviewState::Queued;
                    r.pending = Some(prompt);
                } else {
                    r.state = ReviewState::Sent;
                    r.pending = None;
                    if let Some(v) = ws.term_of(source) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
                    ws.activate_tab(source, cx);
                }
                cx.notify();
            });
        }).detach();
    }

    /// Takes back a review waiting for its agent to be free (or one the person doesn't want to hand back).
    pub(crate) fn dismiss_review(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        if let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) {
            r.state = if r.state == ReviewState::Queued { ReviewState::Ready } else { ReviewState::Sent };
            r.pending = None;
        }
        cx.notify();
    }

    /// An agent finished a turn (its Stop hook): a reviewer's review is ready, and a review waiting for this
    /// agent goes in now.
    pub(crate) fn review_turn_ended(&mut self, terminal: &str, window: &Window, cx: &mut Context<Self>) {
        self.turned.insert(terminal.to_string());
        let Some(tab) = self.tab_of_terminal(terminal, cx) else { return };
        let mut ready = None;
        let mut send = None;
        for r in self.reviews.iter_mut() {
            if r.reviewer == tab && r.state == ReviewState::Asked { r.state = ReviewState::Ready; ready = Some((r.source, r.reviewer)); }
            if r.source == tab && r.state == ReviewState::Queued { r.state = ReviewState::Sent; send = r.pending.take(); }
        }
        if let (Some(prompt), Some(view)) = (send, self.term_of(tab)) {
            view.update(cx, |v, cx| v.send_prompt(&prompt, cx));
        }
        if let Some((source, reviewer)) = ready {
            let in_front = window.is_window_active() && (self.active_tab == Some(source) || self.active_tab == Some(reviewer)) && self.settings_page.is_none();
            if !in_front {
                let (who, whom) = (self.agent_label(reviewer, cx), self.agent_label(source, cx));
                let title = self.tab(source).map(|t| t.title()).unwrap_or_default();
                self.note(super::notifications::NoteKind::Done, Some(reviewer), title, format!("{who}'s second opinion on {whom}'s work is ready"), None, cx);
            }
        }
    }

    /// Forgets the second opinions a closed tab took part in.
    pub(crate) fn forget_reviews(&mut self, tab: u64) { self.reviews.retain(|r| r.source != tab && r.reviewer != tab); }

    /// Tells the hook server which terminals there are, for `parcel ls` and `parcel read`.
    pub(crate) fn sync_terminals(&self, cx: &App) {
        let tabs = self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Terminal { view, agent, .. } => Some((view, agent.clone(), Some(t.title()))), _ => None });
        let bottom = self.bottom_terms.iter().map(|v| (v, None, None));
        let list = tabs.chain(bottom).filter_map(|(view, agent, name)| {
            let v = view.read(cx);
            if v.exited { return None; }
            let agent = agent.or_else(|| v.active_agent.clone()).filter(|a| a != "ssh").map(|a| { let name = super::notifications::agent_name(&a); (crate::resume::base(&a).to_string(), name) });
            let title = v.title.as_deref().map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()).filter(|t| !t.is_empty())
                .or(name).unwrap_or_else(|| "Terminal".into());
            Some(crate::hooks::TermInfo {
                id: v.id.clone(), title, agent, cwd: v.cwd.clone(),
                state: if v.needs_attention { "waiting" } else if v.busy { "working" } else { "idle" },
                session: v.agent_session.clone(), screen: v.reader(),
            })
        }).collect();
        crate::hooks::set_terminals(list);
    }

    /// The second opinion's controls in the top-right corner of an agent's terminal, beside Terminal | Chat:
    /// "Second opinion" once the agent is free after a turn; while a review is under way, where it is; when
    /// it is ready, "Send to …" on both tabs. Nothing on a tab with nothing to say.
    pub(crate) fn render_review_corner(&self, tab: u64, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let review = self.review_of_tab(tab);
        let show = review.map(|r| (r, self.review_show(r, cx))).filter(|(_, s)| *s != ReviewShow::Sent);
        let Some((r, show)) = show else {
            if !self.can_review(tab, cx) { return None; }
            return Some(self.render_second_opinion_button(tab, p, window, cx));
        };
        let (source, reviewer) = (r.source, r.reviewer);
        let here_is_source = tab == source;
        let (who, whom) = (self.agent_label(reviewer, cx), self.agent_label(source, cx));
        let reviewer_cmd = self.tab_agent(reviewer, cx).unwrap_or_default();
        let this = cx.entity().downgrade();
        let go = move |target: u64, _: &mut Context<Self>| { let this = this.clone(); move |_: &ClickEvent, _: &mut Window, cx: &mut App| { cx.stop_propagation(); let _ = this.update(cx, |ws, cx| ws.activate_tab(target, cx)); } };
        // A quiet chip: an icon and a line, taking the person to the other tab.
        let chip = |id: &'static str, icon: AnyElement, text: String, tip: String, color: Hsla| h_flex().id(id).h(px(22.)).px_1p5().gap_1p5().rounded(px(6.)).cursor_pointer()
            .hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).tip(tip)
            .child(icon).child(div().text_size(px(small)).text_color(color).whitespace_nowrap().child(text));
        let other = if here_is_source { reviewer } else { source };
        let other_tip = if here_is_source { format!("Open {who}'s tab") } else { format!("Open {whom}'s tab") };
        let el = match show {
            ReviewShow::Working => {
                let text = if here_is_source { format!("{who} is reviewing") } else { format!("Reviewing {whom}'s work") };
                chip("review-working", super::icons::spinner(12., p.muted).into_any_element(), text, other_tip, p.muted).on_click(go(other, cx)).into_any_element()
            }
            ReviewShow::Waiting => {
                let dot = div().size(px(7.)).rounded_full().bg(p.warning).into_any_element();
                chip("review-waiting", dot, format!("{who} needs you"), format!("Open {who}'s tab"), p.warning).on_click(go(reviewer, cx)).into_any_element()
            }
            ReviewShow::Queued => h_flex().gap_0p5()
                .child(chip("review-queued", super::icons::spinner(12., p.muted).into_any_element(), format!("Goes to {whom} when it's free"), format!("{whom} is working; the review goes in when its turn ends"), p.muted).on_click(go(source, cx)))
                .child(super::view::tip_button("review-unqueue", IconName::X, "Don't send", p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.dismiss_review(reviewer, cx); })))
                .into_any_element(),
            ReviewShow::Ready => {
                let send = small_button("review-send", &format!("Send to {whom}"), p)
                    .gap_1().child(Icon::new(IconName::CornerDownLeft).size(px(11.)).text_color(p.muted))
                    .tip(format!("Give {who}'s review to {whom}, to check and fix what holds up"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.hand_back(reviewer, cx); }));
                h_flex().gap_1()
                    .when(here_is_source, |d| d.child(chip("review-ready", super::cli_icons::tool_icon(&reviewer_cmd, 13., p), format!("{who}'s review"), format!("Read it in {who}'s tab"), p.text).on_click(go(reviewer, cx))))
                    .child(send)
                    .child(super::view::tip_button("review-dismiss", IconName::X, "Dismiss", p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.dismiss_review(reviewer, cx); })))
                    .into_any_element()
            }
            ReviewShow::Sent => return None,
        };
        let key = format!("review-{show:?}-{here_is_source}");
        Some(super::view::swap_in(&key, el))
    }

    /// One click asks the usual reviewer; the chevron opens the list of agents.
    fn render_second_opinion_button(&self, tab: u64, p: &Palette, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let tools = self.reviewers_for(tab, cx);
        let Some(first) = tools.first().cloned() else { return div().into_any_element() };
        let whom = self.agent_label(tab, cx);
        let open = self.review_menu.is_some_and(|(t, _)| t == tab);
        let tool = first.clone();
        h_flex().group("second-opinion").flex_shrink_0().items_center()
            .child(h_flex().id("second-opinion").h(px(22.)).pl_1p5().pr_1().gap_1p5().rounded_l(px(6.)).cursor_pointer()
                .group_hover("second-opinion", |d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).when(open, |d| d.bg(p.control_hover))
                .tip(format!("Ask {} to review {whom}'s work", first.name.replace(" Legacy", "")))
                .child(super::cli_icons::tool_icon(&first.command, 13., p))
                .child(div().text_size(px(small)).text_color(p.muted).whitespace_nowrap().child("Second opinion"))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.second_opinion(tab, Some(tool.clone()), w, cx); })))
            .child(div().id("second-opinion-menu").h(px(22.)).w(px(16.)).flex().items_center().justify_center().rounded_r(px(6.)).cursor_pointer()
                .group_hover("second-opinion", |d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).when(open, |d| d.bg(p.control_hover))
                .tip("Choose the agent")
                .child(Icon::new(IconName::ChevronDown).size(px(10.)).text_color(p.faint))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_click(cx.listener(move |ws, ev: &ClickEvent, _, cx| { cx.stop_propagation(); ws.review_menu = if open { None } else { Some((tab, ev.position())) }; cx.notify(); })))
            .into_any_element()
    }

    /// The list of agents that can review, hanging from the chevron it was opened from.
    pub(crate) fn render_review_menu(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some((tab, at)) = self.review_menu else { return div().into_any_element() };
        let ui = self.ui_size();
        let whom = self.agent_label(tab, cx);
        let own = self.tab_agent(tab, cx).map(|a| crate::resume::base(&a).to_string());
        let tools = self.reviewers_for(tab, cx);
        let width = 248.;
        let right = (self.viewport_w.get() - at.x - px(14.)).max(px(8.));
        let mut menu = super::view::popup(p).id("review-menu").w(px(width)).right(right).top(at.y + px(14.))
            .max_h((self.viewport_h.get() - at.y - px(30.)).max(px(120.))).overflow_y_scroll()
            .child(v_flex().px_2().pt_1p5().pb_1().gap_0p5()
                .child(div().text_size(px(ui - 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Second opinion"))
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.muted).child(format!("Another agent reads what {whom} just did and the diff, without changing files. You decide what goes back."))));
        for (i, t) in tools.iter().enumerate() {
            let same = own.as_deref() == Some(crate::resume::base(&t.command).as_str());
            let tool = t.clone();
            let label = if same { format!("{} (new session)", t.name.replace(" Legacy", "")) } else { t.name.replace(" Legacy", "") };
            menu = menu.child(h_flex().id(ElementId::Name(format!("review-with-{}", t.key).into())).h(px(super::metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(super::cli_icons::tool_icon(&t.command, 14., p))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(label))
                .when(i == 0, |d| d.child(div().text_size(px((ui - 2.5).max(9.5))).text_color(p.faint).child("one click")))
                .on_click(cx.listener(move |ws, _, w, cx| ws.second_opinion(tab, Some(tool.clone()), w, cx))));
        }
        menu.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{ReviewContext, cut, handback_prompt, review_prompt};

    #[test]
    fn review_prompt_says_what_was_done_and_how_to_look() {
        let c = ReviewContext { asked: Some("Add CSV import".into()), said: Some("Added src/csv.rs; 3 tests pass.".into()), branch: Some("main".into()), changes: vec![('M', "src/main.rs".into()), ('A', "src/csv.rs".into())] };
        let s = review_prompt("Claude Code", Some("term-4"), &c);
        assert!(s.starts_with("Second opinion: Claude Code just worked in this repository (branch main)."));
        assert!(s.contains("Don't edit any files"));
        assert!(s.contains("What it was asked:\nAdd CSV import"));
        assert!(s.contains("M src/main.rs\nA src/csv.rs"));
        assert!(s.contains("`parcel read term-4`"));
    }

    #[test]
    fn review_prompt_without_changes_points_at_commits() {
        let c = ReviewContext { asked: None, said: None, branch: None, changes: vec![] };
        let s = review_prompt("Codex", None, &c);
        assert!(s.contains("git log -3 --stat"));
        assert!(!s.contains("What it was asked"));
        assert!(!s.contains("parcel read"));
    }

    #[test]
    fn long_text_is_cut_at_a_line() {
        let text = (0..200).map(|i| format!("line {i}")).collect::<Vec<_>>().join("\n");
        let out = cut(&text, 100);
        assert!(out.ends_with("\n[…]"));
        assert!(out.lines().all(|l| l.starts_with("line ") || l == "[…]"));
    }

    #[test]
    fn handback_names_the_reviewer() {
        let s = handback_prompt("Codex", "src/csv.rs:12 panics on an empty file");
        assert!(s.starts_with("A second opinion from Codex on your last change:\n\nsrc/csv.rs:12 panics"));
    }
}
