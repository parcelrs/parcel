//! An agent tab as a conversation: what the person asked and what the agent answered, read from the agent's
//! own session log (Claude Code, Codex), tool calls as quiet lines, its questions as cards whose choices answer
//! with a click, and a composer that types into the terminal underneath. The terminal stays the agent's
//! home; the chat is another way to look at it (⇧⌘J switches, per tab).
//!
//! Two entities, so typing never rebuilds the conversation: `ChatView` (the composer, its menus, attachments,
//! the lightbox) and `ChatLog` (the conversation), which `ChatView` embeds as a cached view. A keystroke
//! re-renders the composer only; the log re-renders when its log, its agent's state or its own controls change.
use super::*;
use super::theme::Palette;
use crate::transcript::ChatMsg;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{ActiveTheme as _, Icon, Sizable as _, h_flex, v_flex, input::{Escape, InputEvent, MoveDown, MoveUp, Textarea, TextareaState}};
use gpui_kit_assets::IconName;
use std::hash::{Hash as _, Hasher as _};
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use terminal::FileDrag;
use super::view::Tipped as _;

/// How close to the end counts as "at the bottom": new turns follow only from there.
const FOLLOW_SLACK: f32 = 40.;
/// Turns built at once; older ones come in steps of this many ("Show earlier messages").
const WINDOW: usize = 150;
/// Turns read from the log at first; a reveal past them reads more.
const FIRST_READ: usize = 200;
/// Prompts kept for ↑ / ↓ in the composer.
const HISTORY: usize = 50;

fn near_bottom(scroll: &ScrollHandle) -> bool { bottom_distance(scroll) <= FOLLOW_SLACK }

fn bottom_distance(scroll: &ScrollHandle) -> f32 {
    let max = f32::from(scroll.max_offset().y);
    let at = -f32::from(scroll.offset().y);
    (max - at).max(0.)
}

/// Agents whose session log `transcript` reads: only these get a chat; the others keep just their terminal.
pub(crate) fn chat_supported(agent: &str) -> bool { matches!(crate::resume::base(agent).as_str(), "claude" | "codex" | "agy" | "copilot" | "opencode") }

/// What the chat needs from the terminal underneath.
#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct AgentState {
    /// A turn is running and the agent isn't waiting on the person.
    working: bool,
    /// The agent's session is known (its log can be read).
    session: bool,
    exited: bool,
    /// The agent waits on the person in the terminal (a permission, an approval).
    waiting: bool,
}

impl AgentState {
    fn of(t: &TerminalView) -> Self { AgentState { working: t.busy || t.active_tool.is_some(), session: t.agent_session.is_some(), exited: t.exited, waiting: t.needs_attention } }
    fn busy(&self) -> bool { self.working && !self.exited && !self.waiting }
}

/// Claude Code's permission mode, read from its footer the way the phone reads it.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode { Bypass, AcceptEdits, Plan, Default }

impl Mode {
    fn label(self) -> &'static str { match self { Mode::Bypass => "Bypass", Mode::AcceptEdits => "Accept edits", Mode::Plan => "Plan", Mode::Default => "Default" } }
    fn icon(self) -> IconName { match self { Mode::Bypass => IconName::ShieldAlert, Mode::AcceptEdits => IconName::Forward, Mode::Plan => IconName::Pause, Mode::Default => IconName::CircleDashed } }
    fn color(self, p: &Palette) -> Hsla { match self { Mode::Bypass => p.danger, Mode::AcceptEdits => p.accent, Mode::Plan => p.success, Mode::Default => p.muted } }
}

/// The mode the screen's last lines show, if any (`agent` is the tool's base name).
fn screen_mode(lines: &[String], agent: &str) -> Option<Mode> {
    let tail = lines.iter().rev().filter(|l| !l.trim().is_empty()).take(12).cloned().collect::<Vec<_>>().join(" ").to_lowercase();
    if tail.contains("bypass permissions") { return Some(Mode::Bypass); }
    if tail.contains("accept edits") { return Some(Mode::AcceptEdits); }
    if tail.contains("plan mode") { return Some(Mode::Plan); }
    if agent.starts_with("claude") && (tail.contains("for shortcuts") || tail.contains("shift+tab")) { return Some(Mode::Default); }
    None
}

/// The models the tool can switch to: (what goes after /model, label). Claude's come from the installed CLI
/// with their versions ("Opus 5.5"); the others are the phone's lists.
fn models(agent: &str) -> Vec<(String, String)> {
    let fixed = |l: &[(&str, &str)]| l.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
    if agent.starts_with("codex") { return fixed(&[("gpt-5.1-codex-max", "GPT-5.1 Codex Max"), ("gpt-5.1-codex", "GPT-5.1 Codex"), ("gpt-5.1", "GPT-5.1")]); }
    if agent.starts_with("claude") {
        let mut v = crate::agents::claude_models();
        v.push(("opusplan".into(), "Opus plan, Sonnet work".into()));
        return v;
    }
    if agent.starts_with("agy") { return crate::agents::antigravity_models(); }
    vec![]
}

/// The tool's common slash commands: (command, what it does).
fn slash_commands(agent: &str) -> &'static [(&'static str, &'static str)] {
    if agent.starts_with("codex") {
        return &[("/model", "Choose the model"), ("/new", "Start a new chat"), ("/compact", "Summarize the conversation"), ("/review", "Review the current changes"),
            ("/diff", "Show the git diff"), ("/status", "Session settings and usage"), ("/init", "Write AGENTS.md"), ("/quit", "Quit Codex")];
    }
    &[("/clear", "Clear the conversation"), ("/compact", "Compact the conversation"), ("/model", "Choose the model"), ("/plan", "Plan before editing"),
        ("/review", "Review a pull request"), ("/init", "Write CLAUDE.md"), ("/cost", "Cost of the session"), ("/resume", "Resume a conversation"),
        ("/status", "Status"), ("/config", "Settings"), ("/memory", "Edit memory files"), ("/help", "Help"), ("/exit", "Quit Claude Code")]
}

/// Commands matching what is typed while the composer holds a lone "/word"; none once it is a whole command.
fn slash_matches(agent: &str, text: &str) -> Vec<(&'static str, &'static str)> {
    if !text.starts_with('/') || text.contains([' ', '\n']) { return vec![]; }
    let q = text.to_lowercase();
    let m: Vec<_> = slash_commands(agent).iter().copied().filter(|(c, _)| c.starts_with(q.as_str())).collect();
    if m.len() == 1 && m[0].0 == q { vec![] } else { m }
}

fn is_image(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"))
}

fn image_format(media_type: &str) -> ImageFormat {
    match media_type { "image/jpeg" | "image/jpg" => ImageFormat::Jpeg, "image/gif" => ImageFormat::Gif, "image/webp" => ImageFormat::Webp, _ => ImageFormat::Png }
}

/// "Worked for 1m 12s".
fn worked_label(d: Duration) -> String {
    let s = d.as_secs();
    if s < 60 { format!("Worked for {s}s") } else { format!("Worked for {}m {:02}s", s / 60, s % 60) }
}

fn tabular() -> FontFeatures { FontFeatures(Arc::new(vec![("tnum".into(), 1)])) }

/// The agent's own log for `session`, for "Open session log".
fn session_log(session: &str) -> Option<PathBuf> { crate::transcript::log_path(session) }

/// Where pasted pictures are kept until the agent has read them.
fn attachments_dir() -> Option<PathBuf> { dirs::home_dir().map(|h| h.join(".parcel").join("attachments")) }

// ───────────────────────────── The conversation ─────────────────────────────

/// One turn as shown: the message, its text as a shared string handed to the Markdown view unchanged frame
/// after frame (so it is never compared or parsed again), a key that stays the same while the turn does (ids
/// of its elements, its Markdown state, what is open), and its pictures decoded once.
struct Row {
    msg: ChatMsg,
    text: SharedString,
    key: u64,
    images: Vec<Arc<Image>>,
}

struct Pending {
    text: String,
    files: Vec<PathBuf>,
    /// The key of the newest turn shown when it was sent: its own turn comes after that one.
    after: Option<u64>,
    at: Instant,
}

fn question_key(m: &ChatMsg) -> String { format!("{}|{}", m.id.as_deref().unwrap_or(""), m.text) }

pub(crate) struct ChatLog {
    ws: WeakEntity<Workspace>,
    view: WeakEntity<ChatView>,
    tab: u64,
    term: Entity<TerminalView>,
    rows: Vec<Row>,
    /// The session the rows were read from; another one (after /clear, a resume) starts the conversation over.
    session: Option<String>,
    stamp: Option<SystemTime>,
    scroll: ScrollHandle,
    /// Sent from the composer but not in the log yet, shown as lighter bubbles until their turn arrives.
    pending: Vec<Pending>,
    /// Tool groups, thinking and subagent rows the person opened (by row key).
    open: HashSet<u64>,
    /// Choices clicked here, before the log records them (question key → 1-based option).
    picked: HashMap<String, usize>,
    agent: AgentState,
    /// When the agent's current turn started ("Working… 12s"), and how long the last one took ("Worked for").
    turn_start: Option<Instant>,
    worked: Option<Duration>,
    /// The first turn shown, while the person reads further up (so turns arriving below don't move it); None
    /// shows the last `WINDOW` turns.
    top: Option<u64>,
    /// How many turns the log is asked for; more once the person reaches the oldest read.
    read_max: usize,
    /// A reveal waits for the larger read: the key of the first turn shown when it was asked.
    reveal_after: Option<u64>,
    /// Distance from the bottom to restore once rows were added above (keeps what is on screen in place).
    anchor: Rc<Cell<Option<f32>>>,
    /// The view is scrolled away from the end (shows "↓ Latest").
    behind: bool,
}

impl ChatLog {
    fn rows_from(&self, msgs: Vec<ChatMsg>) -> Vec<Row> {
        let old: HashMap<u64, &Row> = self.rows.iter().map(|r| (r.key, r)).collect();
        let mut seen: HashMap<u64, u32> = HashMap::new();
        msgs.into_iter().map(|msg| {
            // A turn with an id is keyed by it alone, so a reply or thinking still streaming in keeps its key (its
            // Markdown state, whether it is open, the reading position pinned to it); only id-less turns go by text.
            let mut h = std::hash::DefaultHasher::new();
            msg.role.hash(&mut h);
            match &msg.id { Some(id) => id.hash(&mut h), None => msg.text.hash(&mut h) }
            let base = h.finish();
            // The same turn twice (two "Read foo.rs" lines, the questions of one call) still gets two keys.
            let n = seen.entry(base).or_insert(0); *n += 1;
            let key = base ^ (*n as u64).wrapping_mul(0x9e37_79b9_7f4a_7c15);
            let old = old.get(&key);
            let text = match old { Some(r) if r.msg.text == msg.text => r.text.clone(), _ => SharedString::from(msg.text.clone()) };
            let images = match old {
                Some(r) if r.msg.images == msg.images => r.images.clone(),
                _ => msg.images.iter().map(|i| Arc::new(Image::from_bytes(image_format(&i.media_type), i.data.clone()))).collect(),
            };
            Row { text, images, key, msg }
        }).collect()
    }

    /// The first row shown.
    fn start(&self) -> usize {
        self.top.and_then(|k| self.rows.iter().position(|r| r.key == k)).unwrap_or_else(|| self.rows.len().saturating_sub(WINDOW))
    }

    /// The log may hold turns older than those read.
    fn more_in_log(&self) -> bool { self.rows.len() >= self.read_max }

    fn has_earlier(&self) -> bool { self.start() > 0 || self.more_in_log() }

    /// Takes a fresh read of the log. Sent bubbles go once their turn is in it; the view follows the end only
    /// when the person was already there.
    /// `full`: the read was as large as `read_max` asks (not one started before "Show earlier" asked for more).
    fn apply(&mut self, msgs: Vec<ChatMsg>, full: bool) -> bool {
        if self.rows.len() == msgs.len() && self.rows.iter().zip(&msgs).all(|(r, m)| &r.msg == m) {
            // The larger read brought nothing older: the log has no more.
            if full { self.reveal_after = None; }
            return false;
        }
        let follow = self.rows.is_empty() || near_bottom(&self.scroll);
        // Reading further up: the first turn on screen stays first, whatever arrives below.
        if !follow && self.top.is_none() { self.top = self.rows.get(self.start()).map(|r| r.key); }
        let rows = self.rows_from(msgs);
        self.rows = rows;
        self.settle_pending();
        // The read holds the last `read_max` turns: while the view is pinned to a turn, it grows ahead of the turns
        // arriving below, so the pinned one never slides out of it (which would drop the view to the end).
        if let Some(i) = self.top.and_then(|k| self.rows.iter().position(|r| r.key == k)) {
            let needed = self.rows.len() - i;
            if needed + WINDOW / 3 > self.read_max { self.read_max = needed + WINDOW; self.stamp = None; }
        }
        if let Some(first) = self.reveal_after {
            match self.rows.iter().position(|r| r.key == first) {
                // Not yet the larger read (a read already under way when it was asked): wait for it.
                Some(0) if !full => {}
                Some(i) => {
                    self.reveal_after = None;
                    if i > 0 {
                        self.top = self.rows.get(i.saturating_sub(WINDOW)).map(|r| r.key);
                        self.anchor.set(Some(bottom_distance(&self.scroll)));
                        return true;
                    }
                }
                None => self.reveal_after = None,
            }
        }
        if follow { self.top = None; self.behind = false; self.scroll.scroll_to_bottom(); }
        true
    }

    /// Sent bubbles whose turn is in the log go: each takes the first user turn after the one that was newest
    /// when it was sent, whose text holds what was typed (attachments add their paths to it). A log that rewrote
    /// the text (a long paste, a picture) still has a new user turn; that one counts after a moment.
    fn settle_pending(&mut self) {
        let rows = &self.rows;
        let mut used: HashSet<usize> = HashSet::new();
        self.pending.retain(|p| {
            let from = match p.after {
                None => 0,
                Some(k) => match rows.iter().position(|r| r.key == k) {
                    Some(i) => i + 1,
                    // Its turn of reference is gone from the read: only time tells.
                    None => return p.at.elapsed() < Duration::from_secs(10),
                },
            };
            let new: Vec<usize> = (from..rows.len()).filter(|&i| rows[i].msg.role == "user" && !used.contains(&i)).collect();
            let hit = new.iter().copied().find(|&i| p.text.is_empty() || rows[i].msg.text.contains(p.text.as_str()))
                .or_else(|| new.first().copied().filter(|_| p.at.elapsed() > Duration::from_secs(10)));
            match hit { Some(i) => { used.insert(i); false } None => true }
        });
    }

    fn take_read(&mut self, session: String, stamp: Option<SystemTime>, max: usize, msgs: Option<Vec<ChatMsg>>, cx: &mut Context<Self>) {
        if self.session.as_ref() != Some(&session) {
            // Another conversation in the same tab (/clear, a resume): what was shown belongs to the old one.
            if self.session.replace(session).is_some() {
                self.rows.clear();
                self.open.clear();
                self.picked.clear();
                self.top = None;
                self.reveal_after = None;
                self.read_max = FIRST_READ;
                self.behind = false;
                for p in &mut self.pending { p.after = None; }
                cx.notify();
            }
        }
        // A read sized before "Show earlier" asked for more: the next tick reads again, larger.
        let full = max >= self.read_max;
        self.stamp = if full { stamp } else { None };
        // An unreadable or momentarily empty log keeps what is shown.
        let Some(msgs) = msgs else { return };
        if msgs.is_empty() && !self.rows.is_empty() { return; }
        if self.apply(msgs, full) { cx.notify(); }
    }

    fn set_agent(&mut self, s: AgentState, cx: &mut Context<Self>) {
        let (was, now) = (self.agent.busy(), s.busy());
        if now && !was { self.turn_start = Some(Instant::now()); self.worked = None; }
        if was && !now { self.worked = self.turn_start.take().map(|t| t.elapsed()).filter(|d| d.as_secs() >= 1); }
        self.agent = s;
        cx.notify();
    }

    fn push_pending(&mut self, text: String, files: Vec<PathBuf>, cx: &mut Context<Self>) {
        let after = self.rows.last().map(|r| r.key);
        self.pending.push(Pending { text, files, after, at: Instant::now() });
        self.worked = None;
        self.top = None;
        self.behind = false;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    /// 150 more turns above; past the oldest read, the log is read again with more.
    fn show_earlier(&mut self, cx: &mut Context<Self>) {
        let start = self.start();
        if start > 0 {
            self.top = self.rows.get(start.saturating_sub(WINDOW)).map(|r| r.key);
            self.anchor.set(Some(bottom_distance(&self.scroll)));
        } else if self.more_in_log() {
            self.reveal_after = self.rows.first().map(|r| r.key);
            self.read_max += WINDOW * 2;
            // Read again on the next tick even though the log itself hasn't changed.
            self.stamp = None;
        }
        cx.notify();
    }

    fn answer(&mut self, key: String, n: usize, cx: &mut Context<Self>) {
        if self.term.read(cx).exited { return; }
        self.term.update(cx, |t, _| { t.send_key(&n.to_string()); t.send_key("enter"); });
        self.picked.insert(key, n);
        self.top = None;
        self.behind = false;
        self.scroll.scroll_to_bottom();
        cx.notify();
    }

    fn toggle(&mut self, key: u64, cx: &mut Context<Self>) {
        if !self.open.remove(&key) { self.open.insert(key); }
        cx.notify();
    }

    fn show_terminal(&self, window: &mut Window, cx: &mut App) {
        let tab = self.tab;
        if let Some(ws) = self.ws.upgrade() { ws.update(cx, |ws, cx| ws.set_chat(tab, false, window, cx)); }
    }

    fn open_image(&self, image: Arc<Image>, window: &mut Window, cx: &mut App) {
        if let Some(v) = self.view.upgrade() { v.update(cx, |v, cx| { v.lightbox = Some(image); v.focus_input(window, cx); cx.notify(); }); }
    }

    /// Consecutive tool calls: one quiet line when alone, else "N tool calls" (with the latest) that opens.
    fn tools(&self, key: u64, tools: &[Row], size: f32, mono: &SharedString, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let open = self.open.contains(&key);
        let line = |t: &SharedString| h_flex().min_w_0().gap_1p5().child(Icon::new(IconName::Wrench).size(px(11.)).flex_shrink_0().text_color(p.faint))
            .child(div().flex_1().min_w_0().truncate().child(t.clone()));
        let col = v_flex().w_full().min_w_0().gap(px(3.)).font_family(mono.clone()).text_size(px(size)).text_color(p.faint);
        if tools.len() == 1 { return col.child(line(&tools[0].text)).into_any_element(); }
        let last = tools.last().map(|t| t.text.clone()).unwrap_or_default();
        let header = h_flex().id(ElementId::NamedInteger("chat-tools".into(), key)).min_w_0().gap_1p5().cursor_pointer().hover(|d| d.text_color(p.muted))
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).flex_shrink_0().text_color(p.faint))
            .child(div().flex_shrink_0().child(format!("{} tool calls", tools.len())))
            .when(!open, |d| d.child(div().flex_1().min_w_0().truncate().opacity(0.8).child(format!("· {last}"))))
            .on_click(cx.listener(move |log, _, _, cx| log.toggle(key, cx)));
        col.child(header).when(open, |d| d.child(v_flex().pl(px(17.)).gap(px(3.)).children(tools.iter().map(|t| line(&t.text))))).into_any_element()
    }

    /// The agent's reasoning: one faint line, closed; opened it shows the whole text.
    fn thinking(&self, row: &Row, size: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (key, open) = (row.key, self.open.contains(&row.key));
        let first = row.msg.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        v_flex().w_full().min_w_0().gap(px(3.)).text_size(px(size)).text_color(p.faint)
            .child(h_flex().id(ElementId::NamedInteger("chat-think".into(), key)).min_w_0().gap_1p5().cursor_pointer().hover(|d| d.text_color(p.muted))
                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).flex_shrink_0().text_color(p.faint))
                .child(Icon::new(IconName::Brain).size(px(11.)).flex_shrink_0().text_color(p.faint))
                .child(div().flex_shrink_0().child("Thinking"))
                .when(!open && !first.is_empty(), |d| d.child(div().flex_1().min_w_0().truncate().opacity(0.8).child(format!("· {first}"))))
                .on_click(cx.listener(move |log, _, _, cx| log.toggle(key, cx))))
            .when(open, |d| d.child(div().pl(px(17.)).line_height(px(size * 1.45)).child(row.text.clone())))
            .into_any_element()
    }

    /// A subagent the agent started: its task, and its result once it has one. Closed by default.
    fn subagent(&self, row: &Row, last: bool, ui: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let small = (ui - 1.5).max(11.);
        let (key, open) = (row.key, self.open.contains(&row.key));
        let task = row.msg.text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").to_string();
        let running = row.msg.answer.is_none() && last && self.agent.busy();
        v_flex().w_full().min_w_0().gap_1p5().px(px(10.)).py(px(7.)).rounded(px(9.)).border_1().border_color(p.border)
            .child(h_flex().id(ElementId::NamedInteger("chat-sub".into(), key)).min_w_0().gap_1p5().cursor_pointer().text_size(px(small)).text_color(p.muted)
                .hover(|d| d.text_color(p.text))
                .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).flex_shrink_0().text_color(p.faint))
                .child(Icon::new(IconName::Bot).size(px(12.)).flex_shrink_0().text_color(p.icon))
                .child(div().flex_shrink_0().text_color(p.text).child("Subagent"))
                .child(div().flex_1().min_w_0().truncate().child(format!("· {task}")))
                .when(running, |d| d.child(icons::spinner(11., p.muted)))
                .when(!running && row.msg.answer.is_some(), |d| d.child(Icon::new(IconName::Check).size(px(11.)).flex_shrink_0().text_color(p.success)))
                .on_click(cx.listener(move |log, _, _, cx| log.toggle(key, cx))))
            .when(open, |d| d
                .child(div().text_size(px(small)).line_height(px(small * 1.45)).text_color(p.muted).child(row.text.clone()))
                .when_some(row.msg.answer.clone(), |d, a| d
                    .child(div().text_size(px(small - 0.5)).text_color(p.faint).child("Result"))
                    .child(div().w_full().min_w_0().text_size(px(ui)).line_height(px(ui * 1.5)).text_color(p.text)
                        .child(markdown(format!("chat-sub-{key}"), SharedString::from(a))))))
            .into_any_element()
    }

    /// The agent's question as a card. Only the one it waits on takes clicks; an answered one is muted with its
    /// answer marked.
    fn question(&self, row: &Row, live: bool, ui: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let m = &row.msg;
        let small = (ui - 1.5).max(11.);
        let picked = self.picked.get(&question_key(m)).copied();
        let chosen = |n: usize, o: &str| picked == Some(n + 1) || m.answer.as_deref().is_some_and(|a| !o.is_empty() && a.contains(o));
        let done = !live && (m.answered || picked.is_some());
        let mut card = v_flex().gap_1p5().p(px(10.)).rounded(px(10.)).border_1().border_color(if live { p.warning } else { p.border }).bg(p.card)
            .when(done, |d| d.opacity(0.75))
            .child(h_flex().gap_1p5()
                .child(Icon::new(if done { IconName::Check } else { IconName::CircleQuestionMark }).size(px(12.)).text_color(if done { p.success } else { p.warning }))
                .child(div().text_size(px(small)).text_color(p.muted).child(if done { "The agent asked" } else { "The agent asks" })))
            .child(div().text_size(px(ui)).text_color(p.text).child(row.text.clone()));
        let any_chosen = m.options.iter().enumerate().any(|(n, o)| chosen(n, o));
        for (n, o) in m.options.iter().enumerate() {
            let on = chosen(n, o);
            let qkey = question_key(m);
            card = card.child(h_flex().id(ElementId::NamedInteger(format!("chat-opt-{}", row.key).into(), n as u64)).px_2().py(px(5.)).gap_2().rounded(px(7.)).border_1()
                .border_color(if on { p.accent } else { p.border })
                .when(on, |d| d.bg(p.accent.opacity(0.12)))
                .child(div().w(px(12.)).flex_shrink_0().text_size(px(small)).text_color(p.faint).child(format!("{}", n + 1)))
                .child(div().flex_1().min_w_0().text_size(px(ui)).text_color(if live || on { p.text } else { p.muted }).child(o.clone()))
                .when(on, |d| d.child(Icon::new(IconName::Check).size(px(12.)).text_color(p.accent)))
                .when(live, |d| d.cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .on_click(cx.listener(move |log, _, _, cx| log.answer(qkey.clone(), n + 1, cx)))));
        }
        // A typed answer (no choice matches it) shows under the card's choices.
        if let Some(a) = m.answer.as_ref().filter(|_| !any_chosen) {
            card = card.child(div().text_size(px(small)).text_color(p.muted).child(format!("Answered: {a}")));
        }
        if live { card = card.child(div().text_size(px(small - 0.5)).text_color(p.faint).child("Click a choice; a free answer goes through the terminal")); }
        card.into_any_element()
    }

    /// The person's message: plain text (its line breaks kept) on the right, in an accent-tinted bubble, its
    /// pictures above the text; Edit and Copy on hover.
    fn user_bubble(&self, row: &Row, ui: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = row.key;
        let group: SharedString = format!("chat-user-{key}").into();
        let raw = row.msg.text.clone();
        let edit = raw.clone();
        let view = self.view.clone();
        let thumbs = row.images.iter().enumerate().map(|(n, im)| {
            let im = im.clone();
            div().id(ElementId::NamedInteger(format!("chat-img-{key}").into(), n as u64)).cursor_pointer().rounded(px(8.)).overflow_hidden()
                .child(img(im.clone()).h(px(140.)).max_w(px(220.)).object_fit(ObjectFit::Contain))
                .on_click(cx.listener(move |log, _, window, cx| log.open_image(im.clone(), window, cx)))
        }).collect::<Vec<_>>();
        v_flex().w_full().items_end()
            .child(v_flex().relative().max_w(relative(0.72)).gap_1p5().items_end().group(group.clone())
                .when(!thumbs.is_empty(), |d| d.child(h_flex().flex_wrap().justify_end().gap_1p5().children(thumbs)))
                .when(!row.msg.text.trim().is_empty(), |d| d.child(div().px(px(10.)).py(px(6.)).rounded(px(12.)).bg(p.accent.opacity(0.16))
                    .text_size(px(ui)).line_height(px(ui * 1.45)).text_color(p.text).child(row.text.clone())))
                // Over the bubble's top edge, so the actions never take room from the text.
                .child(h_flex().absolute().top(px(-12.)).right(px(6.)).p(px(1.)).gap_0p5().rounded(px(6.)).bg(p.peek).border_1().border_color(p.card_border)
                    .opacity(0.).group_hover(group, |s| s.opacity(1.))
                    .child(super::view::hover_action(ElementId::NamedInteger("chat-edit".into(), key), IconName::Pencil, "Edit", p, move |_, window, cx| {
                        if let Some(v) = view.upgrade() { v.update(cx, |v, cx| v.set_text(&edit, window, cx)); }
                    }))
                    .child(super::view::hover_action(ElementId::NamedInteger("chat-ucopy".into(), key), IconName::Copy, "Copy", p, move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                        super::toast("Copied", cx);
                    }))))
            .into_any_element()
    }
}

/// Rendered Markdown under a stable id: its parse is kept between frames (keyed state) and the same shared
/// string comes back each frame, so an unchanged turn is never compared or parsed again.
fn markdown(id: String, text: SharedString) -> gpui_component::text::TextView {
    let mut style = gpui_component::text::TextViewStyle::default();
    style.paragraph_gap = rems(0.55);
    style.code_block = StyleRefinement::default().px(px(10.)).pb(px(10.));
    gpui_component::text::TextView::markdown(SharedString::from(id), text).style(style).selectable(true)
}

/// A message on its way: lighter, with "Sending…" under it.
fn pending_bubble(pend: &Pending, ui: f32, p: &Palette) -> AnyElement {
    v_flex().w_full().items_end().gap(px(2.))
        .when(!pend.files.is_empty(), |d| d.child(h_flex().max_w(relative(0.72)).flex_wrap().justify_end().gap_1p5().opacity(0.6)
            .children(pend.files.iter().map(|f| file_chip(f, p)))))
        .when(!pend.text.is_empty(), |d| d.child(div().max_w(relative(0.72)).px(px(10.)).py(px(6.)).rounded(px(12.)).bg(p.accent.opacity(0.08))
            .text_size(px(ui)).line_height(px(ui * 1.45)).text_color(p.text).opacity(0.6).child(pend.text.clone())))
        .child(div().text_size(px((ui - 2.5).max(10.))).text_color(p.faint).child("Sending…"))
        .into_any_element()
}

/// An attached file: a thumbnail for a picture, else its name.
fn file_chip(path: &Path, p: &Palette) -> Div {
    if is_image(path) {
        return div().size(px(44.)).flex_shrink_0().rounded(px(7.)).overflow_hidden().border_1().border_color(p.border)
            .child(img(path.to_path_buf()).size_full().object_fit(ObjectFit::Cover));
    }
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    h_flex().h(px(26.)).max_w(px(180.)).px_2().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card)
        .child(Icon::new(IconName::File).size(px(12.)).flex_shrink_0().text_color(p.icon))
        .child(div().min_w_0().truncate().text_size(px(metrics::small())).text_color(p.text).child(name))
}

/// The agent's reply as a document (no bubble): rendered Markdown, with Copy on hover.
fn assistant_block(row: &Row, ui: f32, p: &Palette) -> AnyElement {
    let key = row.key;
    let group: SharedString = format!("chat-msg-{key}").into();
    let raw = row.msg.text.clone();
    div().relative().w_full().min_w_0().group(group.clone()).text_size(px(ui)).line_height(px(ui * 1.5)).text_color(p.text)
        .child(markdown(format!("chat-md-{key}"), row.text.clone()))
        .child(div().absolute().top(px(-2.)).right_0().pl(px(18.)).opacity(0.).group_hover(group, |s| s.opacity(1.))
            .bg(linear_gradient(90., linear_color_stop(p.card.opacity(0.), 0.), linear_color_stop(p.card, 0.45)))
            .child(super::view::hover_action(ElementId::NamedInteger("chat-copy".into(), key), IconName::Copy, "Copy", p, move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(raw.clone()));
                super::toast("Copied", cx);
            })))
        .into_any_element()
}

impl Render for ChatLog {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let ui = metrics::body().clamp(12.5, 13.5);
        let small = (ui - 1.5).max(11.);
        let mono = self.term.read(cx).font.family.clone();
        let agent = self.agent;
        let rows = &self.rows;
        let answered = |m: &ChatMsg| m.answered || self.picked.contains_key(&question_key(m));
        // The question the agent waits on: the first open one of the last unanswered call, while nothing but tool
        // lines came after it (a reply or a new prompt means it was dismissed). An agent that exited waits on nothing.
        let live_q = if agent.exited { None } else { rows.iter().rposition(|r| r.msg.role == "question" && !answered(&r.msg)).and_then(|last| {
            let qid = rows[last].msg.id.clone();
            let mut first = last;
            while first > 0 && rows[first - 1].msg.role == "question" && rows[first - 1].msg.id == qid { first -= 1; }
            let first = (first..=last).find(|&i| !answered(&rows[i].msg))?;
            rows[last + 1..].iter().all(|r| matches!(r.msg.role.as_str(), "tool" | "thinking")).then_some(first)
        }) };
        let working = agent.busy();

        let start = self.start();
        let mut list = v_flex().w_full().max_w(px(860.)).mx_auto().gap(px(10.)).px_3().pt(px(16.)).pb_3();
        // Only the turns on screen are built; older ones a click away.
        if self.has_earlier() {
            list = list.child(h_flex().w_full().justify_center().child(h_flex().id("chat-earlier").h(px(24.)).px_2p5().gap_1().rounded_full()
                .border_1().border_color(p.border).cursor_pointer().hover(|d| d.bg(p.hover_strong)).text_size(px(small)).text_color(p.muted)
                .child(Icon::new(IconName::ChevronUp).size(px(11.)).text_color(p.icon)).child("Show earlier messages")
                .on_click(cx.listener(|log, _, _, cx| log.show_earlier(cx)))));
        }
        let mut i = start;
        while i < rows.len() {
            let r = &rows[i];
            if r.msg.role == "tool" {
                let from = i;
                while i < rows.len() && rows[i].msg.role == "tool" { i += 1; }
                list = list.child(self.tools(rows[from].key, &rows[from..i], small, &mono, &p, cx));
                continue;
            }
            let last = i + 1 == rows.len();
            list = list.child(match r.msg.role.as_str() {
                "user" => self.user_bubble(r, ui, &p, cx),
                "assistant" => assistant_block(r, ui, &p),
                "question" => self.question(r, live_q == Some(i), ui, &p, cx),
                "thinking" => self.thinking(r, small, &p, cx),
                "subagent" => self.subagent(r, last, ui, &p, cx),
                _ => div().into_any_element(),
            });
            i += 1;
        }
        for pend in &self.pending { list = list.child(pending_bubble(pend, ui, &p)); }
        if rows.is_empty() {
            // No session yet: the agent hasn't started its log; with one, the log has no turns yet.
            let starting = !agent.session && !agent.exited;
            list = list.child(h_flex().gap_2().pt(px(if self.pending.is_empty() { 24. } else { 4. })).text_size(px(small)).text_color(if starting { p.muted } else { p.faint })
                .when(self.pending.is_empty(), |d| d.w_full().justify_center())
                .when(starting, |d| d.child(icons::spinner(12., p.muted)))
                .child(if starting { "Waiting for the agent's first message…" } else { "Chat shows the conversation once the agent writes its log" }));
        }
        // Waiting in the terminal on something the chat can't answer (a permission, an approval): a card that
        // points there, in place of "Working…".
        if agent.waiting && !agent.exited && live_q.is_none() {
            list = list.child(v_flex().gap_1p5().p(px(10.)).rounded(px(10.)).border_1().border_color(p.warning).bg(p.card)
                .child(h_flex().gap_1p5()
                    .child(Icon::new(IconName::CircleQuestionMark).size(px(12.)).text_color(p.warning))
                    .child(div().text_size(px(ui)).text_color(p.text).child("The agent is waiting in the terminal")))
                .child(h_flex().gap_2().justify_between()
                    .child(div().flex_1().min_w_0().text_size(px(small)).text_color(p.muted).child("A permission or an approval it needs from you"))
                    .child(super::view::small_button("chat-waiting", "Show terminal", &p).flex_shrink_0()
                        .on_click(cx.listener(|log, _, window, cx| log.show_terminal(window, cx))))));
        }
        if working && live_q.is_none() {
            let secs = self.turn_start.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let label = match secs { 0 => "Working…".to_string(), s if s < 60 => format!("Working… {s}s"), s => format!("Working… {}:{:02}", s / 60, s % 60) };
            list = list.child(h_flex().gap_2().child(icons::spinner(12., p.muted)).child(div().text_size(px(small)).text_color(p.muted).font_features(tabular()).child(label)));
        } else if let Some(d) = self.worked.filter(|_| !working && self.pending.is_empty() && !agent.waiting) {
            list = list.child(div().text_size(px(small - 0.5)).text_color(p.faint).font_features(tabular()).child(worked_label(d)));
        }

        let (scroll, anchor) = (self.scroll.clone(), self.anchor.clone());
        let this = cx.entity().downgrade();
        v_flex().relative().size_full().min_h_0()
            .child(div().id("chat-scroll").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll)
                // "↓ Latest" follows the scroll position; it is read once the scroll has moved.
                .on_scroll_wheel(cx.listener(move |_, _, window, _| {
                    let this = this.clone();
                    window.on_next_frame(move |_, cx| { let _ = this.update(cx, |log, cx| { let b = !near_bottom(&log.scroll); if b != log.behind { log.behind = b; if !b { log.top = None; } cx.notify(); } }); });
                }))
                .child(list))
            // Rows added above the ones on screen: put the view back where it was, counted from the bottom (the
            // scroll's extent is known here, after the list was laid out).
            .child(canvas(move |_, window, _| {
                if let Some(d) = anchor.take() {
                    let max = f32::from(scroll.max_offset().y);
                    scroll.set_offset(point(scroll.offset().x, px(-(max - d).max(0.))));
                    window.request_animation_frame();
                }
            }, |_, _, _, _| {}).absolute().size_0())
            // Scrolled up: the newest turns are a click away instead of pulling the view down.
            .when(self.behind, |d| d.child(h_flex().id("chat-latest").absolute().bottom(px(10.)).right(px(14.)).h(px(24.)).px_2().gap_1()
                .rounded_full().bg(p.peek).border_1().border_color(p.card_border).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .text_size(px(small)).text_color(p.text)
                .child(Icon::new(IconName::ArrowDown).size(px(12.)).text_color(p.icon)).child("Latest")
                .on_click(cx.listener(|log, _, _, cx| { log.top = None; log.behind = false; log.scroll.scroll_to_bottom(); cx.notify(); }))))
    }
}

// ───────────────────────────── The chat (composer) ─────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum Menu { More, Model }

pub(crate) struct ChatView {
    /// When the log was last read, and whether the chat was on screen at the last check: one coming to the
    /// front is read at once, the one on screen every 700 ms, the others every few seconds in the background
    /// so their history is already there when they're opened.
    last_read: Option<Instant>,
    was_shown: bool,
    /// When the conversation was last looked for on disk, for an agent that doesn't report its id (tried again
    /// every few seconds until found: a new session writes its file with the first prompt).
    looked_up: Option<Instant>,
    ws: WeakEntity<Workspace>,
    tab: u64,
    term: Entity<TerminalView>,
    /// The tool's base name ("claude", "codex").
    agent: String,
    pub input: Entity<TextareaState>,
    log: Entity<ChatLog>,
    /// Files going with the next message.
    attachments: Vec<PathBuf>,
    /// Prompts sent from here, oldest first, and the one ↑ / ↓ put back in the composer.
    history: Vec<String>,
    recalled: Option<usize>,
    /// The last mode the screen showed: kept while the footer is hidden (a dialog, a long reply), so the chip
    /// never disappears under the person's hand.
    mode: Option<Mode>,
    mode_at: Instant,
    state: AgentState,
    menu: Option<Menu>,
    menu_closed: Instant,
    pub(super) lightbox: Option<Arc<Image>>,
    /// Files dragged over the chat (attached on release).
    drop_paths: Option<Vec<PathBuf>>,
    /// The rest of what is being typed, shown faintly and taken with Tab (see `crate::suggest`), and the whole
    /// text it completes, so it stays while the next letters follow it.
    ghost: Option<String>,
    ghost_full: Option<String>,
    /// What the empty field guesses (Tab takes it).
    guess: Option<String>,
    /// What the empty field says now.
    hint: SharedString,
    /// A misspelled last word and its correction (Tab takes it).
    spell: Option<(std::ops::Range<usize>, String)>,
    _subs: Vec<Subscription>,
}

impl ChatView {
    fn new(ws: WeakEntity<Workspace>, tab: u64, term: Entity<TerminalView>, agent: String, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 6).submit_on_enter(true).placeholder("Message the agent…"));
        let subs = vec![
            cx.subscribe_in(&input, window, |this: &mut ChatView, input, ev: &InputEvent, window, cx| match ev {
                // Enter and ⌘Enter send; Shift+Enter is a new line (the textarea inserts it).
                InputEvent::PressEnter { shift: false, .. } => this.send(window, cx),
                InputEvent::Change => {
                    // Typing over a recalled prompt makes it a new one.
                    if this.recalled.is_some_and(|i| this.history.get(i).is_none_or(|h| *h != input.read(cx).value().as_ref())) { this.recalled = None; }
                    cx.notify();
                }
                InputEvent::Focus | InputEvent::Blur => cx.notify(),
                _ => {}
            }),
            cx.observe(&term, |this: &mut ChatView, _, cx| this.sync_agent(cx)),
        ];
        let state = AgentState::of(term.read(cx));
        let view = cx.entity().downgrade();
        let log = cx.new(|_| ChatLog {
            ws: ws.clone(), view, tab, term: term.clone(), rows: vec![], session: None, stamp: None, scroll: ScrollHandle::new(), pending: vec![], open: HashSet::new(),
            picked: HashMap::new(), agent: state, turn_start: state.busy().then(Instant::now), worked: None, top: None, read_max: FIRST_READ,
            reveal_after: None, anchor: Rc::new(Cell::new(None)), behind: false,
        });
        let mode = screen_mode(&term.read(cx).screen_text(12), &agent);
        let me = ChatView { last_read: None, was_shown: false, looked_up: None, ws, tab, term, agent, input, log, attachments: vec![], history: vec![], recalled: None, ghost: None, ghost_full: None, guess: None, hint: SharedString::default(), spell: None, mode, mode_at: Instant::now(), state,
            menu: None, menu_closed: Instant::now().checked_sub(Duration::from_secs(1)).unwrap_or_else(Instant::now), lightbox: None, drop_paths: None, _subs: subs };
        Self::start_refresh(cx);
        me
    }

    pub(crate) fn focus_input(&self, window: &mut Window, cx: &mut App) { self.input.update(cx, |i, cx| i.focus(window, cx)); }

    /// Puts the spelling correction in place of the misspelled word.
    fn apply_spell(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((range, fix)) = self.spell.take() else { return };
        let value = self.input.read(cx).value().to_string();
        if range.end > value.len() || !value.is_char_boundary(range.start) || !value.is_char_boundary(range.end) { return; }
        let text = format!("{}{fix}{}", &value[..range.start], &value[range.end..]);
        self.set_text(&text, window, cx);
    }

    fn set_text(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.input.update(cx, |i, cx| { i.set_value(text.to_string(), window, cx); i.focus(window, cx); });
        cx.notify();
    }

    /// Follows the terminal: its working / waiting / exited state, and (a few times a second at most) the mode
    /// its footer shows.
    fn sync_agent(&mut self, cx: &mut Context<Self>) {
        if self.mode_at.elapsed() >= Duration::from_millis(250) { self.check_mode(cx); }
        let s = AgentState::of(self.term.read(cx));
        if s != self.state {
            self.state = s;
            self.log.update(cx, |l, cx| l.set_agent(s, cx));
            cx.notify();
        }
    }

    fn check_mode(&mut self, cx: &mut Context<Self>) {
        self.mode_at = Instant::now();
        if let Some(m) = screen_mode(&self.term.read(cx).screen_text(12), &self.agent) { if self.mode != Some(m) { self.mode = Some(m); cx.notify(); } }
    }

    /// Reads the log again every 700 ms while this chat is the one on screen, only when the log changed (or a
    /// larger read was asked). Ends with the view: when its tab closes or goes back to its terminal.
    fn start_refresh(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut first = true;
            loop {
                if !first { cx.background_executor().timer(Duration::from_millis(100)).await; }
                first = false;
                let Ok(job) = this.update(cx, |v, cx| v.tick(cx)) else { break };
                let Some((session, stamp, max)) = job else { continue };
                let read = cx.background_spawn(async move {
                    let now = crate::transcript::chat_changed(&session);
                    (now != stamp).then(|| { let msgs = crate::transcript::chat(&session, max); (session, now, msgs) })
                }).await;
                let Some((session, now, msgs)) = read else { continue };
                if this.update(cx, |v, cx| v.log.update(cx, |l, cx| l.take_read(session, now, max, msgs, cx))).is_err() { break; }
            }
        }).detach();
    }

    fn tick(&mut self, cx: &mut Context<Self>) -> Option<(String, Option<SystemTime>, usize)> {
        let ws = self.ws.upgrade()?;
        let (alive, shown) = { let w = ws.read(cx); (w.tab(self.tab).is_some(), w.active_tab == Some(self.tab)) };
        // A closed tab's chat goes with it.
        if !alive { let tab = self.tab; ws.update(cx, |w, _| { w.chat_tabs.remove(&tab); }); return None; }
        // The chat on screen every 700 ms, and at once when it comes to the front; the others now and then.
        let since = self.last_read.map(|t| t.elapsed());
        let just_shown = shown && !self.was_shown;
        self.was_shown = shown;
        let due = match since {
            None => true,
            Some(e) => just_shown || e >= Duration::from_millis(if shown { 700 } else { 5000 }),
        };
        if !due { return None; }
        self.last_read = Some(Instant::now());
        // An agent that never said which conversation it is (Codex started before Parcel's hooks): the newest one
        // in its folder, once.
        if self.term.read(cx).agent_session.is_none() && self.looked_up.is_none_or(|t| t.elapsed() >= Duration::from_secs(4)) {
            self.looked_up = Some(Instant::now());
            let (agent, cwd, since, term) = { let t = self.term.read(cx); (self.agent.clone(), t.cwd.clone(), t.agent_started, self.term.downgrade()) };
            cx.spawn(async move |_, cx| {
                let found = cx.background_spawn(async move { crate::resume::latest_in(&agent, &cwd, since) }).await;
                if let Some(id) = found { let _ = term.update(cx, |t, cx| { if t.agent_session.is_none() { t.agent_session = Some(id); cx.notify(); } }); }
            }).detach();
        }
        if !shown { let log = self.log.read(cx); return self.term.read(cx).agent_session.clone().map(|s| (s, log.stamp, log.read_max)); }
        self.check_mode(cx);
        self.sync_agent(cx);
        let log = self.log.read(cx);
        let job = self.term.read(cx).agent_session.clone().map(|s| (s, log.stamp, log.read_max));
        // "Working… 12s" counts up.
        if self.state.busy() { self.log.update(cx, |_, cx| cx.notify()); }
        job
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_string();
        if text.is_empty() && self.attachments.is_empty() { return; }
        if self.term.read(cx).exited { return; }
        let files = std::mem::take(&mut self.attachments);
        // The composer empties at once; the terminal gets the prompt over the next half second.
        self.input.update(cx, |i, cx| { i.set_value("", window, cx); i.focus(window, cx); });
        self.term.update(cx, |t, cx| { t.person_took_over(); t.send_prompt_with(&files, &text, cx) });
        if !text.is_empty() {
            if self.history.last() != Some(&text) { self.history.push(text.clone()); }
            if self.history.len() > HISTORY { self.history.remove(0); }
            // Kept across sessions and agents, so earlier prompts complete new ones.
            if !text.starts_with('/') {
                let t = text.clone();
                let _ = self.ws.update(cx, |ws, _| {
                    let h = &mut ws.state.prompt_history;
                    h.retain(|p| *p != t);
                    h.push(t);
                    if h.len() > 300 { h.remove(0); }
                    ws.save_state();
                });
            }
        }
        self.recalled = None;
        self.menu = None;
        // Slash commands don't come back as turns of the conversation, so they get no bubble.
        if !text.starts_with('/') || !files.is_empty() { self.log.update(cx, |l, cx| l.push_pending(text, files, cx)); }
        cx.notify();
    }

    /// A line typed into the agent as a prompt, without a bubble (a model switch, a slash command).
    fn command(&mut self, line: &str, cx: &mut Context<Self>) {
        if self.term.read(cx).exited { return; }
        self.term.update(cx, |t, cx| t.send_prompt(line, cx));
        self.menu = None;
        cx.notify();
    }

    fn key(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.term.read(cx).exited { return; }
        self.term.update(cx, |t, cx| { t.send_key(key); cx.notify(); });
    }

    /// ↑ / ↓ on an empty composer (or on a prompt they put there): the prompts sent before.
    fn recall(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let value = self.input.read(cx).value().to_string();
        let on_recalled = self.recalled.is_some_and(|i| self.history.get(i).is_some_and(|h| *h == value));
        if !(value.is_empty() || on_recalled) || self.history.is_empty() { return false; }
        let next = match (self.recalled.filter(|_| on_recalled), older) {
            (None, true) => Some(self.history.len() - 1),
            (None, false) => return false,
            (Some(i), true) => Some(i.saturating_sub(1)),
            (Some(i), false) => (i + 1 < self.history.len()).then_some(i + 1),
        };
        self.recalled = next;
        let text = next.map(|i| self.history[i].clone()).unwrap_or_default();
        self.input.update(cx, |i, cx| i.set_value(text, window, cx));
        cx.notify();
        true
    }

    fn attach(&mut self, paths: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        for p in paths { if !self.attachments.contains(&p) { self.attachments.push(p); } }
        self.focus_input(window, cx);
        cx.notify();
    }

    fn pick_files(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Attach".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update_in(cx, |v, window, cx| v.attach(paths, window, cx));
        }).detach();
        cx.notify();
    }

    /// ⌘V in the composer: copied files and pictures become attachments; text pastes as usual.
    fn paste(&mut self, item: &ClipboardItem, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let paths: Vec<PathBuf> = item.entries.iter().filter_map(|e| match e { ClipboardEntry::ExternalPaths(p) => Some(p.paths().iter().cloned()), _ => None }).flatten().collect();
        if !paths.is_empty() { self.attach(paths, window, cx); return true; }
        if item.text().is_some() { return false; }
        let Some(image) = item.entries.iter().find_map(|e| match e { ClipboardEntry::Image(i) => Some(i.clone()), _ => None }) else { return false };
        cx.spawn_in(window, async move |this, cx| {
            let saved = cx.background_spawn(async move {
                let dir = attachments_dir().ok_or_else(|| anyhow::anyhow!("no home folder"))?;
                std::fs::create_dir_all(&dir)?;
                // Pictures belong to sent prompts; the agent may read them again later, so a week is kept.
                for e in std::fs::read_dir(&dir)?.flatten() {
                    if e.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|a| a.as_secs() > 7 * 24 * 3600) { let _ = std::fs::remove_file(e.path()); }
                }
                let ms = SystemTime::now().duration_since(SystemTime::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                let mut n = 1;
                let path = loop {
                    let p = dir.join(format!("{ms}-{n}.{}", image.format.extension()));
                    if !p.exists() { break p; }
                    n += 1;
                };
                crate::local::write_atomic(&path, &image.bytes)?;
                Ok::<_, anyhow::Error>(path)
            }).await;
            let _ = this.update_in(cx, |v, window, cx| match saved {
                Ok(path) => v.attach(vec![path], window, cx),
                Err(e) => super::toast(format!("Could not attach the picture: {e:#}"), cx),
            });
        }).detach();
        true
    }

    fn open_log(&mut self, cx: &mut Context<Self>) {
        self.menu = None;
        let Some(session) = self.term.read(cx).agent_session.clone() else { super::toast("The agent has no session log yet", cx); return };
        cx.spawn(async move |_, cx| {
            let found = cx.background_spawn(async move { session_log(&session) }).await;
            let _ = cx.update(|cx| match found { Some(p) => Workspace::reveal(&p), None => super::toast("The session log was not found", cx) });
        }).detach();
        cx.notify();
    }

    fn toggle_menu(&mut self, m: Menu, cx: &mut Context<Self>) {
        // A click on the menu's own button closed it a moment ago (the click outside); it stays closed.
        if self.menu.is_none() && self.menu_closed.elapsed() < Duration::from_millis(200) { return; }
        self.menu = if self.menu == Some(m) { None } else { Some(m) };
        cx.notify();
    }

    fn close_menu(&mut self, cx: &mut Context<Self>) {
        if self.menu.take().is_some() { self.menu_closed = Instant::now(); cx.notify(); }
    }

    /// Esc: what is open in the chat closes first, then what is open over the window; an agent at work is
    /// interrupted; else, with nothing in the composer, the tab goes back to its terminal.
    fn escape(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.menu.is_some() { self.close_menu(cx); return; }
        if self.lightbox.take().is_some() { cx.notify(); return; }
        let Some(ws) = self.ws.upgrade() else { return };
        if ws.update(cx, |ws, cx| ws.close_overlay(window, cx)) { return; }
        if self.state.busy() { self.key("escape", cx); return; }
        // A draft stays: going back to the terminal closes the chat, and the composer with it.
        if !self.input.read(cx).value().trim().is_empty() || !self.attachments.is_empty() { return; }
        let tab = self.tab;
        ws.update(cx, |ws, cx| ws.set_chat(tab, false, window, cx));
    }

    fn show_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        let tab = self.tab;
        if let Some(ws) = self.ws.upgrade() { ws.update(cx, |ws, cx| ws.set_chat(tab, false, window, cx)); }
    }

    fn menu_card(&self, which: Menu, ui: f32, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let row = |id: ElementId, icon: IconName, label: &str, keys: &str, enabled: bool| {
            h_flex().id(id).h(px(26.)).px_2().gap_2().rounded(px(6.)).text_size(px(ui)).text_color(p.text)
                .child(Icon::new(icon).size(px(13.)).flex_shrink_0().text_color(p.icon))
                .child(div().flex_1().min_w_0().truncate().child(label.to_string()))
                .when(!keys.is_empty(), |d| d.child(div().flex_shrink_0().text_size(px(ui - 1.)).text_color(p.faint).child(super::view::shortcut_label(keys))))
                .when(!enabled, |d| d.opacity(0.4))
                .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(p.hover_strong)))
        };
        let card = super::view::popup(p).bottom(px(30.)).w(px(232.))
            .on_mouse_down_out(cx.listener(|v, _, _, cx| v.close_menu(cx)));
        match which {
            Menu::More => {
                let earlier = self.log.read(cx).has_earlier();
                card.right_0()
                    .child(row("chat-m-term".into(), IconName::SquareTerminal, "Show terminal", "⇧⌘J", true).on_click(cx.listener(|v, _, window, cx| v.show_terminal(window, cx))))
                    .child(row("chat-m-attach".into(), IconName::Paperclip, "Attach file…", "", true).on_click(cx.listener(|v, _, window, cx| v.pick_files(window, cx))))
                    .child(row("chat-m-earlier".into(), IconName::ChevronUp, "Show earlier messages", "", earlier)
                        .when(earlier, |d| d.on_click(cx.listener(|v, _, _, cx| { v.menu = None; v.log.update(cx, |l, cx| l.show_earlier(cx)); cx.notify(); }))))
                    .child(row("chat-m-clear".into(), IconName::Eraser, "Clear composer", "", true).on_click(cx.listener(|v, _, window, cx| {
                        v.menu = None; v.attachments.clear(); v.recalled = None; v.set_text("", window, cx);
                    })))
                    .child(row("chat-m-log".into(), IconName::FolderOpen, "Open session log", "", true).on_click(cx.listener(|v, _, _, cx| v.open_log(cx))))
                    .into_any_element()
            }
            Menu::Model => {
                let mut card = card.left_0();
                for (n, (id, label)) in models(&self.agent).iter().enumerate() {
                    let line = format!("/model {id}");
                    card = card.child(row(ElementId::NamedInteger("chat-model".into(), n as u64), IconName::Cpu, label, "", true)
                        .on_click(cx.listener(move |v, _, _, cx| v.command(&line, cx))));
                }
                card.child(div().h(px(1.)).mx_1().my_1().bg(p.border))
                    .child(row("chat-model-pick".into(), IconName::Ellipsis, "Open the model picker…", "", true).on_click(cx.listener(|v, _, _, cx| v.command("/model", cx))))
                    .into_any_element()
            }
        }
    }
}

/// Starts macOS dictation into the focused text field: the same as Edit ▸ Start Dictation.
#[cfg(target_os = "macos")]
fn start_dictation() {
    use objc2::runtime::AnyObject;
    use objc2::{class, msg_send, sel};
    // SAFETY: `sharedApplication` returns the process's NSApplication (or nil), and `sendAction:to:from:` with a
    // nil target goes to the first responder; both are called on the main thread, where gpui runs the UI.
    unsafe {
        let app: *mut AnyObject = msg_send![class!(NSApplication), sharedApplication];
        if app.is_null() { return; }
        let none: *mut AnyObject = std::ptr::null_mut();
        let _: bool = msg_send![app, sendAction: sel!(startDictation:), to: none, from: none];
    }
}

/// `rest` drawn right after the text of `input` while the caret stands at its end, cut where the field ends. Painted
/// after the field, so it sits by the letters of this very frame.
fn ghost_after(input: Entity<TextareaState>, rest: String, color: Hsla) -> impl IntoElement {
    // As large as the field's own letters (`small`).
    div().absolute().top_0().left_0().size_full().text_sm().child(canvas(|_, _, _| {}, move |b, _, window, cx| {
        let at = { let i = input.read(cx); let end = i.value().len(); if i.selected_range() != (end..end) { return; } i.range_to_bounds(&(end..end)) };
        let Some(at) = at else { return };
        let one: SharedString = format!("{}  ⇥", rest.split_whitespace().collect::<Vec<_>>().join(" ")).into();
        let one = if rest.starts_with(' ') { format!(" {one}").into() } else { one };
        let style = window.text_style();
        let run = TextRun { len: one.len(), font: style.font(), color, background_color: None, underline: None, strikethrough: None };
        let line = window.text_system().shape_line(one, style.font_size.to_pixels(window.rem_size()), &[run], None);
        let clip = Bounds::from_corners(at.origin, point(b.right() - px(8.), at.bottom()));
        window.with_content_mask(Some(ContentMask { bounds: clip }), |window| { let _ = line.paint(at.origin, at.size.height, TextAlign::Left, None, window, cx); });
    }).size_full())
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let ui = metrics::body().clamp(12.5, 13.5);
        let small = (ui - 1.5).max(11.);
        let value = self.input.read(cx).value();
        let can_send = !value.trim().is_empty() || !self.attachments.is_empty();
        let busy = self.state.busy();
        let exited = self.state.exited;
        let focused = self.input.read(cx).focus_handle(cx).is_focused(window);
        let mono = self.term.read(cx).font.family.clone();
        let commands = slash_matches(&self.agent, value.as_ref());
        let this = cx.entity().downgrade();
        // Suggestions: the rest of what is being typed (Tab takes it), or, with nothing typed and the agent
        // done, what one would likely say next. Earlier prompts, the conversation and the changed files feed them.
        let history: Vec<String> = self.ws.upgrade().map(|ws| ws.read(cx).state.prompt_history.clone()).unwrap_or_default();
        let (vocab, last_reply): (Vec<String>, String) = {
            let log = self.log.read(cx);
            let n = log.rows.len();
            let mut v: Vec<String> = log.rows[n.saturating_sub(40)..].iter().filter(|r| r.msg.role != "thinking").map(|r| r.msg.text.clone()).collect();
            if let Some(ws) = self.ws.upgrade() { v.extend(ws.read(cx).changes.iter().map(|c| c.path.clone())); }
            (v, log.rows.iter().rev().find(|r| r.msg.role == "assistant").map(|r| r.msg.text.clone()).unwrap_or_default())
        };
        // A suggestion stays while what is typed keeps following it; a new one is looked for only when it doesn't.
        let typed: &str = value.as_ref();
        let kept = self.ghost_full.as_ref().filter(|f| f.len() > typed.len() && f.to_lowercase().starts_with(&typed.to_lowercase()) && f.is_char_boundary(typed.len())).map(|f| f[typed.len()..].to_string());
        self.ghost = if !commands.is_empty() || typed.is_empty() { None } else { kept.or_else(|| crate::suggest::complete(typed, &history, &vocab)) };
        self.ghost_full = self.ghost.as_ref().map(|g| format!("{typed}{g}"));
        // A word just finished (a space after it) and misspelled: its correction, unless a completion shows.
        self.spell = if self.ghost.is_none() && commands.is_empty() { crate::suggest::spelling_fix(typed) } else { None };
        let next_steps: Vec<&'static str> = if value.is_empty() && self.attachments.is_empty() && !busy && !exited && !self.state.waiting {
            crate::suggest::next_steps(&last_reply, crate::suggest::prefers_turkish(&history))
        } else { vec![] };
        // With nothing typed the field itself says the likeliest of them, for Tab to take.
        self.guess = if next_steps.is_empty() { None } else {
            let said: Vec<String> = self.log.read(cx).rows.iter().rev().filter(|r| r.msg.role == "user").take(60).map(|r| r.msg.text.clone()).collect::<Vec<_>>().into_iter().rev().collect();
            crate::suggest::likely_next(&last_reply, &said, crate::suggest::prefers_turkish(&history))
        };
        let hint: SharedString = match &self.guess { Some(g) => format!("{g}   ⇥").into(), None => "Message the agent…".into() };
        if self.hint != hint { self.hint = hint.clone(); self.input.update(cx, |i, cx| i.set_placeholder(hint, window, cx)); }

        let log = AnyView::from(self.log.clone()).cached(StyleRefinement::default().flex_1().min_h_0().min_w_0().w_full());

        // The composer: one card holding the attachments, the text and a toolbar.
        let composer = if exited {
            // An agent that exited takes no messages: the composer gives way to a way back to its terminal.
            h_flex().flex_shrink_0().gap_2().justify_center().px_3().py(px(8.)).border_t_1().border_color(p.border)
                .child(div().text_size(px(small)).text_color(p.muted).child("The agent has exited"))
                .child(super::view::small_button("chat-exited", "Show terminal", &p).on_click(cx.listener(|v, _, window, cx| v.show_terminal(window, cx))))
                .into_any_element()
        } else {
            let chips = h_flex().flex_wrap().gap_1p5().px(px(10.)).pt(px(10.)).children(self.attachments.iter().enumerate().map(|(n, f)| {
                let group: SharedString = format!("chat-att-{n}").into();
                div().relative().group(group.clone()).child(file_chip(f, &p))
                    .child(div().absolute().top(px(-6.)).right(px(-6.)).rounded_full().bg(p.peek).opacity(0.).group_hover(group, |s| s.opacity(1.))
                        .child(super::view::hover_action(ElementId::NamedInteger("chat-att-x".into(), n as u64), IconName::X, "Remove", &p,
                            cx.listener(move |v, _, _, cx| { if n < v.attachments.len() { v.attachments.remove(n); } cx.notify(); }))))
            }));
            let mode = self.mode;
            let toolbar = h_flex().gap_1().px(px(6.)).pb(px(6.)).pt(px(2.)).items_center()
                .when_some(mode, |d, m| {
                    let c = m.color(&p);
                    d.child(h_flex().id("chat-mode").h(px(22.)).px(px(7.)).gap_1().rounded(px(6.)).bg(c.opacity(0.12)).text_color(c).text_size(px(small))
                        .cursor_pointer().hover(|d| d.bg(c.opacity(0.2))).active(|d| d.bg(c.opacity(0.28)))
                        .child(Icon::new(m.icon()).size(px(12.)).text_color(c)).child(m.label())
                        .tip("Next mode (⇧Tab)")
                        .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.key("shift-tab", cx);
                            // The footer redraws a moment later.
                            cx.spawn(async move |this, cx| {
                                cx.background_executor().timer(Duration::from_millis(300)).await;
                                let _ = this.update(cx, |v, cx| v.check_mode(cx));
                            }).detach();
                        })))
                })
                .when(!models(&self.agent).is_empty(), |d| d.child(div().relative()
                    .child(h_flex().id("chat-model-chip").h(px(22.)).px(px(7.)).gap_1().rounded(px(6.)).text_size(px(small)).text_color(p.muted)
                        .cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                        .when(self.menu == Some(Menu::Model), |d| d.bg(p.control_hover))
                        .child(Icon::new(IconName::Cpu).size(px(12.)).text_color(p.icon)).child("Model")
                        .child(Icon::new(IconName::ChevronDown).size(px(10.)).text_color(p.faint))
                        .tip("Switch model")
                        .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                        .on_click(cx.listener(|v, _, _, cx| v.toggle_menu(Menu::Model, cx))))
                    .when(self.menu == Some(Menu::Model), |d| d.child(deferred(self.menu_card(Menu::Model, ui, &p, cx)).with_priority(2)))))
                .when(cfg!(target_os = "macos"), |d| d.child(super::view::bar_button_tip("chat-mic", IconName::Mic, "Dictate", &p, cx.listener(|v, _, window, cx| {
                    v.focus_input(window, cx);
                    // Once the field has the keyboard.
                    #[cfg(target_os = "macos")]
                    window.on_next_frame(|_, _| start_dictation());
                }))))
                .child(super::view::bar_button_tip("chat-attach", IconName::Paperclip, "Attach files", &p, cx.listener(|v, _, window, cx| v.pick_files(window, cx))))
                .child(div().relative()
                    .child(super::view::bar_button_tip("chat-more", IconName::Ellipsis, "More", &p, cx.listener(|v, _, _, cx| v.toggle_menu(Menu::More, cx))))
                    .when(self.menu == Some(Menu::More), |d| d.child(deferred(self.menu_card(Menu::More, ui, &p, cx)).with_priority(2))))
                .child(div().flex_1())
                .map(|d| if busy && !can_send {
                    // Esc interrupts the agent; ⌥-click sends ⌃C for one that doesn't stop.
                    d.child(super::view::bar_button_tip("chat-stop", IconName::Square, "Stop (Esc) · ⌥-click: ⌃C", &p, cx.listener(|v, ev: &ClickEvent, _, cx| {
                        v.key(if ev.modifiers().alt { "ctrl-c" } else { "escape" }, cx);
                    })))
                } else {
                    d.child(super::view::bar_button_tip_enabled("chat-send", IconName::ArrowUp, "Send (↩)", &p, can_send, cx.listener(|v, _, window, cx| v.send(window, cx))))
                });
            v_flex().flex_shrink_0().px_3().pb_3().pt_1()
                .child(v_flex().id("chat-composer").relative().w_full().max_w(px(860.)).mx_auto().rounded(px(12.)).border_1()
                    .border_color(if focused { p.border_strong } else { p.card_border }).bg(p.peek)
                    .shadow(super::view::popup_shadow(&p))
                    // The whole card gives the keyboard to the text.
                    .cursor_text()
                    .on_mouse_down(MouseButton::Left, cx.listener(|v, _, window, cx| v.focus_input(window, cx)))
                    // Esc closes what is open, interrupts a working agent, else goes back to the terminal.
                    .on_action(cx.listener(|v, _: &Escape, window, cx| v.escape(window, cx)))
                    // Tab takes the suggested rest of the text.
                    .capture_key_down(cx.listener(|v, ev: &KeyDownEvent, window, cx| {
                        let m = &ev.keystroke.modifiers;
                        if ev.keystroke.key != "tab" || m.shift || m.control || m.alt || m.platform { return; }
                        if v.spell.is_some() { v.apply_spell(window, cx); cx.stop_propagation(); return; }
                        let Some(g) = v.ghost.take().or_else(|| v.guess.take()) else { return };
                        let text = format!("{}{g}", v.input.read(cx).value());
                        v.ghost_full = None;
                        v.set_text(&text, window, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|v, _: &MoveUp, window, cx| { if v.recall(true, window, cx) { cx.stop_propagation(); } }))
                    .capture_action(cx.listener(|v, _: &MoveDown, window, cx| { if v.recall(false, window, cx) { cx.stop_propagation(); } }))
                    // "/" at the start: the agent's commands, a click away.
                    .when(!commands.is_empty(), |d| d.child(super::view::popup(&p).left_0().bottom(relative(1.)).mb(px(6.)).max_h(px(260.)).w(px(300.))
                        .children(commands.iter().enumerate().map(|(n, (c, what))| {
                            let c = c.to_string();
                            h_flex().id(ElementId::NamedInteger("chat-slash".into(), n as u64)).h(px(26.)).px_2().gap_2().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                                .child(div().flex_shrink_0().font_family(mono.clone()).text_size(px(small)).text_color(p.text).child(c.clone()))
                                .child(div().flex_1().min_w_0().truncate().text_size(px(small)).text_color(p.muted).child(*what))
                                .on_click(cx.listener(move |v, _, window, cx| v.set_text(&format!("{c} "), window, cx)))
                        }))))
                    .when(!self.attachments.is_empty(), |d| d.child(chips))
                    // What would likely come next: one click sends it.
                    .when(!next_steps.is_empty(), |d| d.child(h_flex().flex_wrap().gap_1().px(px(8.)).pt(px(8.))
                        .children(next_steps.iter().enumerate().map(|(n, s)| { let s = s.to_string();
                            div().id(ElementId::NamedInteger("chat-next".into(), n as u64)).h(px(24.)).px_2().flex().items_center().rounded(px(12.)).border_1().border_color(p.border)
                                .text_size(px(small)).text_color(p.muted).cursor_pointer().hover(|d| d.bg(p.control_hover).text_color(p.text))
                                .tip("Send this")
                                .child(s.clone())
                                .on_click(cx.listener(move |v, _, window, cx| { v.set_text(&s, window, cx); v.send(window, cx); })) }))))
                    // A misspelled word: Tab (or a click) puts the correction in.
                    .when_some(self.spell.clone(), |d, (range, fix)| { let wrong = value[range.clone()].to_string(); d.child(h_flex().id("chat-spell").px(px(10.)).pt(px(7.)).gap_1p5().min_w_0().text_size(px(small)).cursor_pointer()
                        .child(div().flex_shrink_0().px_1().rounded(px(4.)).border_1().border_color(p.border).text_color(p.faint).child("Tab"))
                        .child(div().flex_shrink_0().text_color(p.faint).line_through().child(wrong))
                        .child(div().min_w_0().truncate().text_color(p.text).child(fix))
                        .on_click(cx.listener(|v, _, window, cx| v.apply_spell(window, cx)))) })
                    .child(div().relative().w_full().min_w_0().px(px(4.)).pt(px(4.)).text_size(px(ui)).cursor_text()
                        .child(Textarea::new(&self.input).small().appearance(false)
                            .on_paste(move |item, window, cx| this.upgrade().is_some_and(|v| v.update(cx, |v, cx| v.paste(item, window, cx)))))
                        // The rest of what is being typed, faintly after the caret: Tab takes it.
                        .children(self.ghost.clone().filter(|_| focused).map(|g| ghost_after(self.input.clone(), g, p.faint))))
                    .child(toolbar))
                .into_any_element()
        };

        let drop_target = cx.entity().downgrade();
        v_flex().relative().size_full().min_h_0().min_w_0().bg(p.card)
            .child(v_flex().flex_1().min_h_0().min_w_0().child(log))
            .child(composer)
            // Files dragged from Finder or the Files list attach on release. Not `on_drop`: gpui only drops on a
            // hovered element, and after typing a drag from another app never counts as hovering (see the
            // terminal), so the release is taken here.
            .on_drag_move(cx.listener(|v, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                let now = ev.bounds.contains(&ev.event.position).then(|| ev.drag(cx).paths().to_vec());
                if now.is_some() != v.drop_paths.is_some() { cx.notify(); }
                v.drop_paths = now;
            }))
            .on_drag_move(cx.listener(|v, ev: &DragMoveEvent<FileDrag>, _, cx| {
                let now = ev.bounds.contains(&ev.event.position).then(|| ev.drag(cx).paths.clone());
                if now.is_some() != v.drop_paths.is_some() { cx.notify(); }
                v.drop_paths = now;
            }))
            .child(canvas(|_, _, _| {}, move |b, _, window, _| {
                let this = drop_target.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture { return; }
                    let _ = this.update(cx, |v, cx| {
                        let Some(paths) = v.drop_paths.take() else { return };
                        cx.notify();
                        if !b.contains(&ev.position) || !cx.has_active_drag() { return; }
                        cx.stop_active_drag(window);
                        cx.stop_propagation();
                        v.attach(paths, window, cx);
                    });
                });
            }).absolute().inset_0())
            .when(self.drop_paths.is_some() && !exited, |d| d.child(div().absolute().inset_2().rounded(px(12.)).border_2().border_color(p.accent).bg(p.accent.opacity(0.06))
                .flex().items_center().justify_center().text_size(px(ui)).text_color(p.accent).child("Drop to attach")))
            // A picture from the conversation, large; a click or Esc closes it.
            .when_some(self.lightbox.clone(), |d, im| d.child(div().id("chat-lightbox").absolute().inset_0().bg(hsla(0., 0., 0., 0.78)).occlude()
                .flex().items_center().justify_center().p_6().cursor_pointer()
                .on_click(cx.listener(|v, _, _, cx| { v.lightbox = None; cx.notify(); }))
                .child(img(im).max_w_full().max_h_full().object_fit(ObjectFit::Contain))))
    }
}

impl Workspace {
    /// ⇧⌘J: the active agent tab between chat and terminal.
    pub(crate) fn toggle_chat(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab else { return };
        if !matches!(self.tab(id), Some(Tab { kind: TabKind::Terminal { agent: Some(a), .. }, .. }) if chat_supported(a)) { return; }
        let on = !self.chat_tabs.contains_key(&id);
        self.set_chat(id, on, window, cx);
    }

    /// Shows agent tab `id` as chat (focusing its composer when it is in front) or as its terminal (focusing that).
    pub(crate) fn set_chat(&mut self, id: u64, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Tab { kind: TabKind::Terminal { agent: Some(agent), view, .. }, .. }) = self.tab(id) else { return };
        if on && !chat_supported(agent) { return; }
        if on == self.chat_tabs.contains_key(&id) { return; }
        if on {
            let (view, agent) = (view.clone(), crate::resume::base(agent));
            let ws = cx.entity().downgrade();
            let chat = cx.new(|cx| ChatView::new(ws, id, view, agent, window, cx));
            if self.active_tab == Some(id) { let input = chat.read(cx).input.clone(); input.update(cx, |i, cx| i.focus(window, cx)); }
            self.chat_tabs.insert(id, chat);
        } else {
            self.chat_tabs.remove(&id);
            self.focus_terminal.set(true);
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui's own `test` attribute would shadow the standard one.
    use super::{Mode, screen_mode, slash_matches, worked_label};
    use std::time::Duration;

    #[test]
    fn mode_comes_from_the_footer() {
        let lines = |s: &[&str]| s.iter().map(|l| l.to_string()).collect::<Vec<_>>();
        assert_eq!(screen_mode(&lines(&["> ", "⏵⏵ bypass permissions on (shift+tab to cycle)"]), "claude"), Some(Mode::Bypass));
        assert_eq!(screen_mode(&lines(&["⏸ plan mode on"]), "claude"), Some(Mode::Plan));
        assert_eq!(screen_mode(&lines(&["? for shortcuts"]), "claude"), Some(Mode::Default));
        assert_eq!(screen_mode(&lines(&["? for shortcuts"]), "codex"), None);
        assert_eq!(screen_mode(&lines(&["Working"]), "claude"), None);
    }

    #[test]
    fn slash_picker_matches_a_lone_word() {
        assert!(slash_matches("claude", "/co").iter().any(|c| c.0 == "/compact"));
        assert!(slash_matches("claude", "/compact").is_empty());
        assert!(slash_matches("claude", "/compact now").is_empty());
        assert!(slash_matches("claude", "hello").is_empty());
        assert!(slash_matches("codex", "/d").iter().any(|c| c.0 == "/diff"));
    }

    #[test]
    fn worked_reads_minutes_and_seconds() {
        assert_eq!(worked_label(Duration::from_secs(12)), "Worked for 12s");
        assert_eq!(worked_label(Duration::from_secs(72)), "Worked for 1m 12s");
    }
}
