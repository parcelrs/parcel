//! Second opinion: what one agent just did, handed to another agent to review, and the review handed back.
//!
//! The person starts it. "Second opinion" on an agent's tab (it shows once the agent has finished a turn)
//! starts the reviewer, a different agent by default, in a tab beside it with what the agent was asked, what it
//! said and which files changed; the reviewer reads the diff and doesn't edit, and ends with a verdict line.
//! From there the two go back and forth by themselves: the review goes to the agent, which fixes what holds up
//! and answers; the answer goes to the reviewer, which checks again. It stops when the reviewer has nothing
//! left (`VERDICT: OK`), and stops to ask the person when the rounds set in Settings are used up or the agent
//! changed nothing. An agent waiting for the person holds it; the person sending either agent a prompt of
//! their own, or Stop on the chip, ends it (a review that comes in after that waits for "Send to …").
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
    /// The reviewer is done and its reply is being read for the verdict.
    Reading,
    /// The review went back on its own: the agent is going through it, and its answer goes to the reviewer.
    Fixing,
    /// The agent is done with the review and its answer is being read, to go to the reviewer.
    Relaying,
    /// Stopped to ask the person: the rounds are used up, or the agent changed nothing.
    Undecided,
    Sent,
}

/// What a reviewer said of the work, from the line its reply ends with.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum Verdict { Ok, Issues(Option<u32>) }

/// The verdict line a reviewer's reply ends with (`VERDICT: OK`, `VERDICT: ISSUES 2`), the last one in `text`.
/// Forgiving about how an agent dresses it (`**VERDICT**: OK`, `VERDICT: OK — looks right`, `VERDICT: ISSUE 1`,
/// `VERDICT: ISSUES: 2`), strict about what follows the word, so the instruction in the prompt ("VERDICT: OK
/// when nothing needs to change", "VERDICT: ISSUES 2).") is never taken for one, wherever a screen wraps it.
pub(crate) fn verdict(text: &str) -> Option<Verdict> {
    let decoration = |c: char| c.is_whitespace() || matches!(c, '#' | '>' | '|' | '│' | '┃' | '•' | '●' | '⏺' | '-' | '.' | '!');
    // What may follow the verdict: nothing, or a separator before a remark.
    let ends = |rest: &str| { let rest = rest.trim_start(); rest.is_empty() || rest.starts_with(['—', '–', '-', ':', '.', ',', ';', '!']) };
    text.lines().rev().find_map(|line| {
        let line: String = line.chars().filter(|c| !matches!(c, '*' | '`' | '_')).collect();
        let line = line.trim_matches(decoration);
        let rest = line.get(..7).filter(|p| p.eq_ignore_ascii_case("verdict")).and_then(|_| line.get(7..))?;
        let rest = rest.trim_start().strip_prefix(':')?.trim_start().to_ascii_uppercase();
        let word: String = rest.chars().take_while(|c| c.is_ascii_alphabetic()).collect();
        let after = &rest[word.len()..];
        match word.as_str() {
            "OK" => ends(after).then_some(Verdict::Ok),
            "ISSUE" | "ISSUES" => {
                let after = after.trim_start();
                let after = after.strip_prefix(':').unwrap_or(after).trim_start();
                let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
                if !ends(&after[digits.len()..]) { return None; }
                match digits.parse::<u32>() { Ok(0) => Some(Verdict::Ok), Ok(n) => Some(Verdict::Issues(Some(n))), Err(_) => Some(Verdict::Issues(None)) }
            }
            _ => None,
        }
    })
}

/// What follows the last prompt Parcel gave an agent, on a screen that may still show earlier ones.
pub(crate) fn after_last_prompt<'a>(screen: &'a str, heads: &[&str]) -> &'a str {
    heads.iter().filter_map(|m| screen.rfind(m)).max().map_or(screen, |i| &screen[i..])
}

/// `text` without its verdict lines: a review or answer quoted in a prompt, so an agent's screen showing that
/// prompt never offers an old verdict for a new one.
fn without_verdicts(text: &str) -> String { text.lines().filter(|l| verdict(l).is_none()).collect::<Vec<_>>().join("\n") }

const REVIEW_HEAD: &str = "Second opinion: ";
const RECHECK_HEAD: &str = " went through your review and answered:";
const HANDBACK_HEAD: &str = "A second opinion from ";
/// Where the prompts each side of a review gets start.
const REVIEWER_HEADS: &[&str] = &[REVIEW_HEAD, RECHECK_HEAD];
const SOURCE_HEADS: &[&str] = &[HANDBACK_HEAD];

/// The first problem a review names, in a line short enough for a notification.
fn gist(text: &str) -> Option<String> {
    let line = text.lines().map(|l| l.trim().trim_start_matches(|c: char| matches!(c, '*' | '#' | '>' | '-' | '•' | '●' | '⏺' | '│') || c.is_whitespace()))
        .find(|l| l.chars().count() > 12 && verdict(l).is_none())?;
    let line = line.replace("**", "").replace('`', "");
    Some(if line.chars().count() > 140 { format!("{}…", line.chars().take(139).collect::<String>().trim_end()) } else { line })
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
    /// The review goes back and forth by itself (until it ends, or the person takes over).
    pub auto: bool,
    /// The review the reviewer is on (1: the first), and how many it may make before asking the person.
    pub round: u32,
    pub rounds: u32,
    /// When the last message went in on its own: a prompt the person sends after it takes over.
    pub since: std::time::Instant,
    /// The work as it was when the review went back (`git::work_stamp`): unchanged after the agent's turn,
    /// the agent fixed nothing.
    pub stamp: Option<u64>,
    /// How many problems the reviewer still saw, when it said.
    pub open: Option<u32>,
    /// Stopped because the agent changed nothing (its answer, in `pending`, goes to the reviewer next);
    /// otherwise the review, in `pending`, goes to the agent next.
    pub stalled: bool,
}

impl Review {
    pub fn new(source: u64, reviewer: u64, state: ReviewState, auto: bool, rounds: usize, seen_busy: bool) -> Self {
        Self { source, reviewer, state, pending: None, seen_busy: std::cell::Cell::new(seen_busy), auto, round: 1, rounds: rounds.max(1) as u32,
            since: std::time::Instant::now(), stamp: None, open: None, stalled: false }
    }
}

/// What a tab shows of a second opinion, worked out from the review and both terminals.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum ReviewShow { Working, Waiting, SourceWaiting, Ready, Queued, Fixing, Undecided, Sent }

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
    let mut s = format!("{REVIEW_HEAD}{agent} just worked in this repository{}. Review its work. Don't edit any files; this is a review only.\n",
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
    s.push_str("\nReply with the problems first, most serious first, each with file:line and why it matters: bugs, broken edge cases, security, and anything the request asked for that is missing. Skip style nits. If it looks right, say so in one line.\n\n");
    s.push_str(VERDICT_ASK);
    s
}

/// How a reviewer is asked to end its reply, for Parcel to know whether the back-and-forth goes on.
const VERDICT_ASK: &str = "End your reply with a line of its own, nothing else on it: VERDICT: OK when nothing needs to change, or VERDICT: ISSUES and the number of problems that still need fixing (for example VERDICT: ISSUES 2).";

/// The prompt that gives `agent`'s answer to a review back to the reviewer, to check again.
pub(crate) fn recheck_prompt(agent: &str, answer: &str) -> String {
    format!("{agent}{RECHECK_HEAD}\n\n{}\n\nCheck what it changed (`git diff`) and its reasons. Don't edit any files. List only the problems that still need fixing, most serious first, with file:line; leave out the ones it fixed and the ones it rightly disagreed with.\n\n{VERDICT_ASK}", cut(&without_verdicts(answer), 20000))
}

/// The prompt that gives `reviewer`'s review back to the agent that did the work.
pub(crate) fn handback_prompt(reviewer: &str, review: &str) -> String {
    format!("{HANDBACK_HEAD}{reviewer} on your last change:\n\n{}\n\nCheck each point against the code. Fix the ones that hold up, and tell me which ones you disagree with and why.", cut(&without_verdicts(review), 20000))
}

/// "2 problems", "a problem", "problems" (when the reviewer didn't count them).
fn problems(n: Option<u32>) -> String {
    match n { Some(1) => "a problem".into(), Some(n) => format!("{n} problems"), None => "problems".into() }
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
        let (source_waiting, source_gone) = self.term_of(r.source).map(|v| { let v = v.read(cx); (v.needs_attention, v.exited) }).unwrap_or((false, true));
        if busy { r.seen_busy.set(true); }
        match r.state {
            ReviewState::Sent => ReviewShow::Sent,
            ReviewState::Queued | ReviewState::Fixing | ReviewState::Relaying if source_gone => ReviewShow::Sent,
            ReviewState::Queued => ReviewShow::Queued,
            ReviewState::Fixing | ReviewState::Relaying if source_waiting => ReviewShow::SourceWaiting,
            ReviewState::Fixing | ReviewState::Relaying => ReviewShow::Fixing,
            ReviewState::Undecided => ReviewShow::Undecided,
            ReviewState::Reading => ReviewShow::Working,
            _ if waiting => ReviewShow::Waiting,
            _ if busy => ReviewShow::Working,
            // A reviewer whose terminal ended before it said anything has nothing to hand back.
            ReviewState::Asked if exited => ReviewShow::Sent,
            ReviewState::Asked if !r.seen_busy.get() => ReviewShow::Working,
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
        self.reviews.push(Review::new(source, reviewer, ReviewState::Asked, true, self.state.settings.review_rounds, again.is_some()));
        // The person stays where they were: the agent's tab, which now shows the review coming.
        self.activate_tab(source, cx);
        self.sync_terminals(cx);
        cx.notify();
    }

    /// What a terminal's agent said in its last turn, read in the background from its conversation, or from its
    /// screen for an agent whose conversation Parcel can't read: there, only what follows the last prompt Parcel
    /// gave it, so an earlier round's reply (and its verdict) still on the screen isn't read again.
    fn read_turn(&self, tab: u64, heads: &'static [&'static str], cx: &App) -> Option<impl std::future::Future<Output = String> + 'static> {
        let view = self.term_of(tab)?;
        let (session, reader) = { let v = view.read(cx); (v.agent_session.clone(), v.reader()) };
        Some(cx.background_spawn(async move {
            session.as_deref().and_then(crate::hooks::last_turn_reply).unwrap_or_else(|| after_last_prompt(&reader(80).join("\n"), heads).to_string())
        }))
    }

    fn cwd_of(&self, tab: u64, cx: &App) -> Option<PathBuf> { self.term_of(tab).map(|v| v.read(cx).cwd.clone()) }

    /// A tab whose terminal is still running.
    fn live(&self, tab: u64, cx: &App) -> bool { self.term_of(tab).is_some_and(|v| !v.read(cx).exited) }

    /// A tab whose agent can take a prompt now: running, not at work, not waiting for the person.
    fn free(&self, tab: u64, cx: &App) -> bool { self.term_of(tab).is_some_and(|v| { let v = v.read(cx); !v.exited && !v.busy && !v.needs_attention }) }

    /// Ends a back-and-forth because a tab is gone, saying so.
    fn review_gone(&mut self, reviewer: u64, gone: u64, cx: &mut Context<Self>) {
        let name = self.agent_label(gone, cx);
        if let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) { r.state = ReviewState::Sent; r.auto = false; r.pending = None; }
        crate::ui::toast(format!("{name}'s tab is closed; the second opinion stopped"), cx);
        cx.notify();
    }

    /// Gives the review of the second opinion `reviewer` gave back to the agent it reviewed (the person's "Send
    /// to …"): at once when that agent is free, else as soon as its turn ends.
    pub(crate) fn hand_back(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        let Some(source) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer).map(|r| r.source) else { return };
        if !self.live(source, cx) {
            crate::ui::toast(format!("{}'s tab is closed", self.agent_label(source, cx)), cx);
            return;
        }
        let Some(read) = self.read_turn(reviewer, REVIEWER_HEADS, cx) else { return };
        cx.spawn(async move |this, cx| {
            let text = read.await;
            let _ = this.update(cx, |ws, cx| ws.give_back(reviewer, &text, cx));
        }).detach();
    }

    /// Puts a review in front of the agent it is about, or queues it while that agent works.
    fn give_back(&mut self, reviewer: u64, text: &str, cx: &mut Context<Self>) {
        let prompt = handback_prompt(&self.agent_label(reviewer, cx), text);
        let Some(source) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer).map(|r| r.source) else { return };
        if !self.live(source, cx) { return self.review_gone(reviewer, source, cx); }
        let free = self.free(source, cx);
        let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) else { return };
        r.stalled = false;
        if !free {
            r.state = ReviewState::Queued;
            r.pending = Some(prompt);
        } else if r.auto {
            self.deliver(reviewer, prompt, cx);
        } else {
            r.state = ReviewState::Sent;
            r.pending = None;
            if let Some(v) = self.term_of(source) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
            // The person who handed it over follows it.
            self.activate_tab(source, cx);
        }
        cx.notify();
    }

    /// Sends a review that goes back on its own to the agent it is about, once the work as it is now has been
    /// stamped: the agent changing nothing in its turn then stops the back-and-forth.
    fn deliver(&mut self, reviewer: u64, prompt: String, cx: &mut Context<Self>) {
        let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) else { return };
        let source = r.source;
        r.state = ReviewState::Fixing;
        r.pending = None;
        let cwd = self.cwd_of(source, cx);
        cx.spawn(async move |this, cx| {
            let stamp = cx.background_spawn(async move { cwd.and_then(|c| crate::git::work_stamp(&c)) }).await;
            let _ = this.update(cx, |ws, cx| {
                if !ws.live(source, cx) { return ws.review_gone(reviewer, source, cx); }
                let Some(i) = ws.reviews.iter().rposition(|r| r.reviewer == reviewer && r.state == ReviewState::Fixing && r.auto) else { return };
                // The person spoke to an agent while the work was stamped: theirs, not the review, goes first.
                if ws.person_took_over(&ws.reviews[i], cx) { let r = &mut ws.reviews[i]; r.state = ReviewState::Sent; r.auto = false; return cx.notify(); }
                let free = ws.free(source, cx);
                let r = &mut ws.reviews[i];
                if !free { r.state = ReviewState::Queued; r.pending = Some(prompt); return cx.notify(); }
                r.stamp = stamp;
                r.since = std::time::Instant::now();
                if let Some(v) = ws.term_of(source) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
                cx.notify();
            });
        }).detach();
    }

    /// Takes back a review waiting for its agent to be free (or one the person doesn't want to hand back), and
    /// ends the back-and-forth ("Finish").
    pub(crate) fn dismiss_review(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        if let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) {
            r.state = if r.state == ReviewState::Queued && !r.auto { ReviewState::Ready } else { ReviewState::Sent };
            r.pending = None;
            r.auto = false;
        }
        cx.notify();
    }

    /// Stops the back-and-forth where it is: a reviewer at work still finishes, and its review waits for
    /// "Send to …"; an agent going through a review keeps at it, and its answer stays with it.
    pub(crate) fn stop_review_loop(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        if let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer) {
            r.auto = false;
            match r.state {
                ReviewState::Fixing | ReviewState::Relaying | ReviewState::Undecided => { r.state = ReviewState::Sent; r.pending = None; }
                ReviewState::Queued | ReviewState::Reading => { r.state = ReviewState::Ready; r.pending = None; }
                _ => {}
            }
        }
        cx.notify();
    }

    /// An agent's turn was cut short (Esc, ^C) or the agent quit: a back-and-forth it was in ends there. A
    /// reviewer stopped half-way leaves what it said for the person to hand back or not.
    pub(crate) fn review_cut_short(&mut self, terminal: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_of_terminal(terminal, cx) else { return };
        for r in self.reviews.iter_mut().filter(|r| r.auto) {
            if r.source == tab && matches!(r.state, ReviewState::Fixing | ReviewState::Relaying | ReviewState::Queued) { r.state = ReviewState::Sent; r.auto = false; r.pending = None; }
            if r.reviewer == tab && r.state == ReviewState::Asked { r.state = ReviewState::Ready; r.auto = false; }
        }
        cx.notify();
    }

    /// An agent that reports its turns through hooks went quiet with no Stop: Claude Code and Codex send none
    /// for a turn the person stopped (Esc, ^C). A back-and-forth the person took over that way ends there.
    pub(crate) fn review_went_quiet(&mut self, terminal: &str, cx: &mut Context<Self>) {
        let Some(tab) = self.tab_of_terminal(terminal, cx) else { return };
        let stopped: Vec<usize> = self.reviews.iter().enumerate()
            .filter(|(_, r)| r.auto && ((r.source == tab && r.state == ReviewState::Fixing) || (r.reviewer == tab && r.state == ReviewState::Asked)))
            .filter(|(_, r)| self.person_took_over(r, cx)).map(|(i, _)| i).collect();
        for i in stopped {
            let r = &mut self.reviews[i];
            r.auto = false;
            r.state = if r.state == ReviewState::Asked { ReviewState::Ready } else { ReviewState::Sent };
        }
        cx.notify();
    }

    /// The person's "One more round" when the back-and-forth stopped to ask: what was going to go next goes.
    pub(crate) fn review_one_more(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        let Some(r) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer && r.state == ReviewState::Undecided) else { return };
        let (source, stalled) = (r.source, r.stalled);
        // The agent's answer goes to the reviewer (one more review), or the review back to the agent.
        let to = if stalled { reviewer } else { source };
        if !self.live(to, cx) { return self.review_gone(reviewer, to, cx); }
        let free = self.free(to, cx);
        if stalled && !free {
            crate::ui::toast(format!("{} is busy; try again when it's free", self.agent_label(reviewer, cx)), cx);
            return;
        }
        let Some(r) = self.reviews.iter_mut().rev().find(|r| r.reviewer == reviewer && r.state == ReviewState::Undecided) else { return };
        let Some(prompt) = r.pending.take() else { return };
        r.auto = true;
        r.since = std::time::Instant::now();
        if stalled {
            r.round += 1;
            r.rounds = r.rounds.max(r.round);
            r.state = ReviewState::Asked;
            r.seen_busy.set(false);
            if let Some(v) = self.term_of(reviewer) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
        } else {
            // The reviewer may look once more after the agent's turn.
            r.rounds = r.rounds.max(r.round + 1);
            if free { self.deliver(reviewer, prompt, cx); } else { r.state = ReviewState::Queued; r.pending = Some(prompt); }
        }
        cx.notify();
    }

    /// Whether the person has spoken to either agent of a review themselves since the last automatic prompt.
    fn person_took_over(&self, r: &Review, cx: &App) -> bool {
        [r.source, r.reviewer].iter().any(|t| self.term_of(*t).is_some_and(|v| v.read(cx).typed_at.is_some_and(|at| at > r.since)))
    }

    /// Tells the person how a back-and-forth ended: a notification, and a toast when they are looking at it.
    fn review_ended(&mut self, reviewer: u64, body: String, cx: &mut Context<Self>) {
        let Some(source) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer).map(|r| r.source) else { return };
        let title = self.tab(source).map(|t| t.title()).unwrap_or_default();
        if self.active_tab == Some(source) || self.active_tab == Some(reviewer) { crate::ui::toast(body.clone(), cx); }
        self.review_phone_alert(source, title.clone(), body.clone(), cx);
        self.note(super::notifications::NoteKind::Done, Some(source), title, body, None, cx);
    }

    /// An agent finished a turn (its Stop hook, or its screen going quiet): the reviewer's review is read for its
    /// verdict and goes back to the agent, the agent's answer goes to the reviewer, and a review waiting for this
    /// agent goes in now.
    pub(crate) fn review_turn_ended(&mut self, terminal: &str, window: &Window, cx: &mut Context<Self>) {
        self.turned.insert(terminal.to_string());
        let Some(tab) = self.tab_of_terminal(terminal, cx) else { return };
        // The agent went through a review that went back on its own: its answer goes to the reviewer (once; the
        // state keeps a second turn end from reading it again).
        if let Some(i) = self.reviews.iter().rposition(|r| r.source == tab && r.state == ReviewState::Fixing) {
            if self.reviews[i].auto && !self.person_took_over(&self.reviews[i], cx) {
                self.reviews[i].state = ReviewState::Relaying;
                self.answer_review(self.reviews[i].reviewer, cx);
            } else {
                let r = &mut self.reviews[i]; r.state = ReviewState::Sent; r.auto = false;
            }
        }
        // A review waiting for this agent goes in now.
        let queued: Vec<(u64, bool, Option<String>)> = self.reviews.iter_mut().filter(|r| r.source == tab && r.state == ReviewState::Queued)
            .map(|r| { if !r.auto { r.state = ReviewState::Sent; } (r.reviewer, r.auto, r.pending.take()) }).collect();
        for (reviewer, auto, prompt) in queued {
            let Some(prompt) = prompt else { continue };
            if auto { self.deliver(reviewer, prompt, cx); } else if let Some(v) = self.term_of(tab) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
        }
        // The reviewer is done.
        let Some(i) = self.reviews.iter().rposition(|r| r.reviewer == tab && r.state == ReviewState::Asked) else { return };
        if self.reviews[i].auto && !self.person_took_over(&self.reviews[i], cx) {
            self.reviews[i].state = ReviewState::Reading;
            let reviewer = self.reviews[i].reviewer;
            self.read_verdict(reviewer, cx);
            return;
        }
        let _ = window;
        self.review_waits(i, None, cx);
    }

    /// A review that waits for the person's "Send to …", with a notification when they aren't looking.
    fn review_waits(&mut self, i: usize, why: Option<&str>, cx: &mut Context<Self>) {
        let (source, reviewer) = (self.reviews[i].source, self.reviews[i].reviewer);
        self.reviews[i].state = ReviewState::Ready;
        self.reviews[i].auto = false;
        let in_front = self.notes.active && (self.active_tab == Some(source) || self.active_tab == Some(reviewer)) && self.settings_page.is_none();
        let (who, whom) = (self.agent_label(reviewer, cx), self.agent_label(source, cx));
        if let Some(why) = why.filter(|_| in_front) { crate::ui::toast(format!("{who}'s review is ready; {why}"), cx); }
        if let Some(why) = why {
            let title = self.tab(source).map(|t| t.title()).unwrap_or_default();
            self.review_phone_alert(reviewer, title, format!("{who}'s second opinion on {whom}'s work is ready; {why}"), cx);
        }
        if !in_front {
            let title = self.tab(source).map(|t| t.title()).unwrap_or_default();
            let body = match why { Some(why) => format!("{who}'s second opinion on {whom}'s work is ready; {why}"), None => format!("{who}'s second opinion on {whom}'s work is ready") };
            self.note(super::notifications::NoteKind::Done, Some(reviewer), title, body, None, cx);
        }
        cx.notify();
    }

    /// Reads what the reviewer said: nothing left ends it, problems go back to the agent, with the rounds used
    /// up it stops to ask the person, and a reply without a verdict (a sign-in screen, an error, a question
    /// the agent asked on its screen) waits for the person instead of going anywhere.
    fn read_verdict(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        let Some(source) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer).map(|r| r.source) else { return };
        let Some(read) = self.read_turn(reviewer, REVIEWER_HEADS, cx) else { return };
        cx.spawn(async move |this, cx| {
            let text = read.await;
            let _ = this.update(cx, |ws, cx| {
                let Some(i) = ws.reviews.iter().rposition(|r| r.reviewer == reviewer && r.state == ReviewState::Reading) else { return };
                let found = verdict(&text);
                if !ws.reviews[i].auto || ws.person_took_over(&ws.reviews[i], cx) || found.is_none() {
                    let why = found.is_none().then_some("it didn't end with a verdict, so it waits for you");
                    return ws.review_waits(i, why, cx);
                }
                let (who, whom) = (ws.agent_label(reviewer, cx), ws.agent_label(source, cx));
                let r = &mut ws.reviews[i];
                r.open = match found { Some(Verdict::Issues(n)) => n, _ => Some(0) };
                let round = r.round;
                if found == Some(Verdict::Ok) {
                    r.state = ReviewState::Sent;
                    r.auto = false;
                    let body = if round == 1 { format!("{who} reviewed {whom}'s work and found nothing to fix") } else { format!("{who} and {whom} agreed after {round} rounds") };
                    ws.review_ended(reviewer, body, cx);
                } else if round >= r.rounds {
                    r.state = ReviewState::Undecided;
                    r.stalled = false;
                    r.pending = Some(handback_prompt(&who, &text));
                    let left = problems(r.open);
                    let body = format!("After {round} {} {who} still sees {left} in {whom}'s work. Your call{}", if round == 1 { "round" } else { "rounds" }, gist(&text).map(|g| format!(": {g}")).unwrap_or_else(|| ".".into()));
                    ws.review_ended(reviewer, body, cx);
                } else {
                    ws.give_back(reviewer, &text, cx);
                }
                cx.notify();
            });
        }).detach();
    }

    /// The agent answered a review that went back on its own: the answer goes to the reviewer for another look,
    /// unless the agent changed nothing or the reviewer can't take it now, which stops to ask the person.
    fn answer_review(&mut self, reviewer: u64, cx: &mut Context<Self>) {
        let Some(source) = self.reviews.iter().rev().find(|r| r.reviewer == reviewer).map(|r| r.source) else { return };
        let Some(read) = self.read_turn(source, SOURCE_HEADS, cx) else { return };
        let cwd = self.cwd_of(source, cx);
        cx.spawn(async move |this, cx| {
            let text = read.await;
            let stamp = cx.background_spawn(async move { cwd.and_then(|c| crate::git::work_stamp(&c)) }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(i) = ws.reviews.iter().rposition(|r| r.reviewer == reviewer && r.state == ReviewState::Relaying) else { return };
                if !ws.reviews[i].auto || ws.person_took_over(&ws.reviews[i], cx) { let r = &mut ws.reviews[i]; r.state = ReviewState::Sent; r.auto = false; return cx.notify(); }
                if !ws.live(reviewer, cx) { return ws.review_gone(reviewer, reviewer, cx); }
                let (who, whom) = (ws.agent_label(reviewer, cx), ws.agent_label(source, cx));
                let prompt = recheck_prompt(&whom, &text);
                let free = ws.free(reviewer, cx);
                let r = &mut ws.reviews[i];
                let unchanged = stamp.is_some() && stamp == r.stamp;
                if unchanged || !free {
                    r.state = ReviewState::Undecided;
                    r.stalled = true;
                    r.pending = Some(prompt);
                    let body = if unchanged {
                        format!("{whom} changed nothing and {who} still sees {}. Your call{}", problems(r.open), gist(&text).map(|g| format!(" ({whom}: {g})")).unwrap_or_else(|| ".".into()))
                    } else { format!("{whom} answered the review; {who} is busy, so its answer waits for you") };
                    ws.review_ended(reviewer, body, cx);
                } else {
                    r.round += 1;
                    r.state = ReviewState::Asked;
                    r.seen_busy.set(false);
                    r.since = std::time::Instant::now();
                    if let Some(v) = ws.term_of(reviewer) { v.update(cx, |v, cx| v.send_prompt(&prompt, cx)); }
                }
                cx.notify();
            });
        }).detach();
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
        let line = self.review_line(r, show, here_is_source, cx);
        let stop = r.auto.then(|| super::view::tip_button("review-stop", IconName::X, "Stop the back-and-forth", p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.stop_review_loop(reviewer, cx); })).into_any_element());
        let el = match show {
            ReviewShow::Working => {
                h_flex().gap_0p5()
                    .child(chip("review-working", super::icons::spinner(12., p.muted).into_any_element(), line, other_tip, p.muted).on_click(go(other, cx)))
                    .children(stop)
                    .into_any_element()
            }
            ReviewShow::SourceWaiting => {
                let dot = div().size(px(7.)).rounded_full().bg(p.warning).into_any_element();
                h_flex().gap_0p5()
                    .child(chip("review-source-waiting", dot, line, format!("Open {whom}'s tab; the back-and-forth goes on once it's answered"), p.warning).on_click(go(source, cx)))
                    .children(stop)
                    .into_any_element()
            }
            ReviewShow::Fixing => {
                let tip = if here_is_source { format!("Its answer goes to {who} when it's done") } else { format!("Open {whom}'s tab") };
                h_flex().gap_0p5()
                    .child(chip("review-fixing", super::icons::spinner(12., p.muted).into_any_element(), line, tip, p.muted).on_click(go(source, cx)))
                    .children(stop)
                    .into_any_element()
            }
            ReviewShow::Undecided => {
                let next = if r.stalled { format!("Give {whom}'s answer to {who} for one more look") } else { format!("Give {who}'s review to {whom} once more, and let {who} check again") };
                h_flex().gap_1()
                    .child(chip("review-undecided", div().size(px(7.)).rounded_full().bg(p.warning).into_any_element(), line, format!("Read {who}'s last review"), p.text).on_click(go(reviewer, cx)))
                    .child(small_button("review-more", "One more round", p).tip(next)
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.review_one_more(reviewer, cx); })))
                    .child(small_button("review-finish", "Finish", p).tip("End the second opinion here")
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.dismiss_review(reviewer, cx); })))
                    .into_any_element()
            }
            ReviewShow::Waiting => {
                let dot = div().size(px(7.)).rounded_full().bg(p.warning).into_any_element();
                chip("review-waiting", dot, line, format!("Open {who}'s tab"), p.warning).on_click(go(reviewer, cx)).into_any_element()
            }
            ReviewShow::Queued => h_flex().gap_0p5()
                .child(chip("review-queued", super::icons::spinner(12., p.muted).into_any_element(), line, format!("{whom} is working; the review goes in when its turn ends"), p.muted).on_click(go(source, cx)))
                .child(super::view::tip_button("review-unqueue", IconName::X, "Don't send", p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.dismiss_review(reviewer, cx); })))
                .into_any_element(),
            ReviewShow::Ready => {
                let send = small_button("review-send", &format!("Send to {whom}"), p)
                    .gap_1().child(Icon::new(IconName::CornerDownLeft).size(px(11.)).text_color(p.muted))
                    .tip(format!("Give {who}'s review to {whom}, to check and fix what holds up"))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.hand_back(reviewer, cx); }));
                h_flex().gap_1()
                    .when(here_is_source, |d| d.child(chip("review-ready", super::cli_icons::tool_icon(&reviewer_cmd, 13., p), line, format!("Read it in {who}'s tab"), p.text).on_click(go(reviewer, cx))))
                    .child(send)
                    .child(super::view::tip_button("review-dismiss", IconName::X, "Dismiss", p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.dismiss_review(reviewer, cx); })))
                    .into_any_element()
            }
            ReviewShow::Sent => return None,
        };
        let key = format!("review-{show:?}-{here_is_source}");
        Some(super::view::swap_in(&key, el))
    }

    /// The line a second opinion shows on one of its tabs, on the Mac's chip and on the phone alike.
    fn review_line(&self, r: &Review, show: ReviewShow, here_is_source: bool, cx: &App) -> String {
        let (who, whom) = (self.agent_label(r.reviewer, cx), self.agent_label(r.source, cx));
        // Where a back-and-forth is: "Round 2/3 · ".
        let round = if r.auto && r.rounds > 1 { format!("Round {}/{} · ", r.round, r.rounds) } else { String::new() };
        match show {
            ReviewShow::Working if !here_is_source => format!("{round}Reviewing {whom}'s work"),
            ReviewShow::Working if r.round > 1 => format!("{round}{who} is checking again"),
            ReviewShow::Working => format!("{round}{who} is reviewing"),
            ReviewShow::SourceWaiting => format!("{round}{whom} needs you"),
            ReviewShow::Fixing if here_is_source => format!("{round}Going through {who}'s review"),
            ReviewShow::Fixing => format!("{round}{whom} is going through the review"),
            ReviewShow::Undecided if r.stalled => format!("{whom} changed nothing"),
            ReviewShow::Undecided => format!("No agreement after {} {}", r.round, if r.round == 1 { "round" } else { "rounds" }),
            ReviewShow::Waiting => format!("{who} needs you"),
            ReviewShow::Queued => format!("Goes to {whom} when it's free"),
            ReviewShow::Ready => format!("{who}'s review is ready"),
            ReviewShow::Sent => String::new(),
        }
    }

    /// A second opinion as the phone shows it on an agent (see `companion::ReviewInfo`): the one this tab is in,
    /// or the offer of one when the agent can be reviewed now.
    pub(crate) fn review_for_phone(&self, tab: u64, cx: &App) -> Option<crate::companion::ReviewInfo> {
        let term_id = |t: u64| self.term_of(t).map(|v| v.read(cx).id.clone());
        let found = self.review_of_tab(tab).map(|r| (r, self.review_show(r, cx))).filter(|(_, s)| *s != ReviewShow::Sent);
        let Some((r, show)) = found else {
            if !self.can_review(tab, cx) { return None; }
            let first = self.reviewers_for(tab, cx).into_iter().next()?;
            return Some(crate::companion::ReviewInfo { text: format!("Second opinion from {}", first.name.replace(" Legacy", "")), tone: "offer", actions: vec!["start"], other: None });
        };
        let here_is_source = tab == r.source;
        let stop = if r.auto { vec!["stop"] } else { vec![] };
        let (tone, actions) = match show {
            ReviewShow::Working | ReviewShow::Fixing => ("working", stop),
            ReviewShow::Waiting | ReviewShow::SourceWaiting => ("waiting", stop),
            ReviewShow::Queued => ("working", vec!["dismiss"]),
            ReviewShow::Ready => ("ready", vec!["send", "dismiss"]),
            ReviewShow::Undecided => ("undecided", vec!["more", "finish"]),
            ReviewShow::Sent => return None,
        };
        Some(crate::companion::ReviewInfo { text: self.review_line(r, show, here_is_source, cx), tone, actions, other: term_id(if here_is_source { r.reviewer } else { r.source }) })
    }

    /// What the phone asked of the second opinion on an agent's tab.
    pub(crate) fn review_from_phone(&mut self, tab: u64, action: &str, window: &mut Window, cx: &mut Context<Self>) {
        if action == "start" {
            if self.can_review(tab, cx) { self.second_opinion(tab, None, window, cx); }
            return;
        }
        let Some(reviewer) = self.review_of_tab(tab).map(|r| r.reviewer) else { return };
        match action {
            "stop" => self.stop_review_loop(reviewer, cx),
            "send" => self.hand_back(reviewer, cx),
            "dismiss" | "finish" => self.dismiss_review(reviewer, cx),
            "more" => self.review_one_more(reviewer, cx),
            _ => {}
        }
    }

    /// A push to the phone about a second opinion on `tab`'s agent (its end, or a stop that needs the person),
    /// whatever the Mac's notification settings: the phone is how the person hears of it away from the Mac.
    fn review_phone_alert(&self, tab: u64, title: String, body: String, cx: &App) {
        let Some(tx) = self.companion_tx.as_ref().filter(|_| self.companion_online) else { return };
        let Some(agent) = self.term_of(tab).map(|v| v.read(cx).id.clone()) else { return };
        let waiting = self.companion_last.0.as_ref().map(|s| s.agents.iter().filter(|a| a.state == 1).count()).unwrap_or(0);
        let _ = tx.unbounded_send(crate::companion::Up::Alert { waiting, title, body, agent });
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
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.muted).child(format!("Another agent reads what {whom} just did and the diff, without changing files. The review goes back to {whom} and its answer to the reviewer until they agree, up to {} rounds (Settings › Terminal).", self.state.settings.review_rounds))));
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
    use super::{ReviewContext, Verdict, cut, gist, handback_prompt, recheck_prompt, review_prompt, verdict};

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

    #[test]
    fn verdict_is_read_from_its_own_line_only() {
        assert_eq!(verdict("All good.\n\nVERDICT: OK"), Some(Verdict::Ok));
        assert_eq!(verdict("1. src/a.rs:3 panics\n2. b\n**VERDICT: ISSUES 2**\n"), Some(Verdict::Issues(Some(2))));
        assert_eq!(verdict("⏺ Verdict: issues\n│ > "), Some(Verdict::Issues(None)));
        assert_eq!(verdict("`VERDICT: ISSUES 0`"), Some(Verdict::Ok));
        assert_eq!(verdict("**VERDICT**: OK"), Some(Verdict::Ok));
        assert_eq!(verdict("VERDICT: OK — looks right"), Some(Verdict::Ok));
        assert_eq!(verdict("VERDICT: ISSUE 1"), Some(Verdict::Issues(Some(1))));
        assert_eq!(verdict("VERDICT: ISSUES: 2"), Some(Verdict::Issues(Some(2))));
        // The prompt's instruction, wherever a screen wraps it.
        assert_eq!(verdict("VERDICT: OK when nothing needs to change, or"), None);
        assert_eq!(verdict("VERDICT: ISSUES and the number of problems"), None);
        assert_eq!(verdict("VERDICT: ISSUES 2)."), None);
        // The instruction in the prompt, still on an agent's screen, is not a verdict.
        let prompt = review_prompt("Claude Code", None, &ReviewContext { asked: None, said: None, branch: None, changes: vec![] });
        assert_eq!(verdict(&prompt), None);
        assert_eq!(verdict(&recheck_prompt("Codex", "Fixed both.")), None);
        // The reply's verdict counts, after the prompt the screen still shows.
        assert_eq!(verdict(&format!("{prompt}\n\nNothing to fix.\nVERDICT: OK\n>")), Some(Verdict::Ok));
    }

    #[test]
    fn recheck_names_the_agent_and_asks_for_a_verdict() {
        let s = recheck_prompt("Claude Code", "Fixed 1; 2 is intended because the cache is per user.");
        assert!(s.starts_with("Claude Code went through your review and answered:\n\nFixed 1;"));
        assert!(s.contains("Don't edit any files"));
        assert!(s.contains("VERDICT: ISSUES"));
    }

    #[test]
    fn gist_is_the_first_real_line() {
        assert_eq!(gist("## Problems\n1. **src/a.rs:3** panics on an empty file\nVERDICT: ISSUES 1").as_deref(), Some("1. src/a.rs:3 panics on an empty file"));
        assert_eq!(gist("VERDICT: OK"), None);
    }

    #[test]
    fn a_screen_is_read_from_the_last_prompt_and_quotes_carry_no_verdict() {
        use super::{REVIEWER_HEADS, after_last_prompt};
        let first = "VERDICT: ISSUES 2";
        let screen = format!("{}\n1. a\n{first}\n{}\nworking on it", review_prompt("Codex", None, &ReviewContext { asked: None, said: None, branch: None, changes: vec![] }), recheck_prompt("Claude Code", "Fixed a.\nVERDICT: ISSUES 1"));
        let tail = after_last_prompt(&screen, REVIEWER_HEADS);
        assert!(tail.starts_with(" went through your review"));
        assert_eq!(verdict(tail), None);
        assert!(!handback_prompt("Codex", "1. a\nVERDICT: ISSUES 1").contains("VERDICT: ISSUES 1"));
    }
}
