//! Embedded terminal (alacritty_terminal + PTY), opened from the bottom of the window.
use alacritty_terminal::event::{Event as TermEvent, EventListener, Notify, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg, Notifier};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty;
use alacritty_terminal::vte::ansi::{Color as AnsiColor, NamedColor, Rgb};
use gpui::*;
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, atomic::{AtomicBool, AtomicU64, Ordering}};
use std::time::Instant;

static NEXT_TERMINAL_ID: AtomicU64 = AtomicU64::new(1);

#[derive(Clone)]
struct Listener {
    tx: futures::channel::mpsc::UnboundedSender<TermEvent>,
    wake_pending: Arc<AtomicBool>,
}
impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        // A busy TUI can issue thousands of Wakeups between frames. One queued wakeup is enough.
        if matches!(event, TermEvent::Wakeup) && self.wake_pending.swap(true, Ordering::AcqRel) { return; }
        let _ = self.tx.unbounded_send(event);
    }
}

struct PtyLifetime { sender: EventLoopSender, _process_id: Option<u32> }
impl Drop for PtyLifetime { fn drop(&mut self) { let _ = self.sender.send(Msg::Shutdown); } }

pub struct TerminalReady;

/// An agent's screen went quiet after it was working: its turn ended, as far as the screen can tell. For agents
/// that report no turn end through hooks, the only sign there is.
pub struct TurnQuiet;

#[derive(Clone, Copy)]
struct Size { cols: usize, rows: usize }
impl Dimensions for Size {
    fn total_lines(&self) -> usize { self.rows }
    fn screen_lines(&self) -> usize { self.rows }
    fn columns(&self) -> usize { self.cols }
}

pub struct Spawned { id: String, term: Arc<FairMutex<Term<Listener>>>, listener: Listener, pty: Option<Pty>, held: Option<Launch>, rx: futures::channel::mpsc::UnboundedReceiver<TermEvent>, size: Size, cwd: PathBuf, wake_pending: Arc<AtomicBool> }

/// The running process: where its input goes, and what ends it when the view goes.
struct Pty { notifier: Notifier, lifetime: PtyLifetime }

/// How a held terminal's process starts (see `TerminalView::held_with`).
struct Launch { program: String, args: Vec<String>, env: std::collections::HashMap<String, String> }

fn start_pty(launch: &Launch, cwd: &std::path::Path, term: &Arc<FairMutex<Term<Listener>>>, listener: &Listener, size: Size) -> anyhow::Result<Pty> {
    let options = tty::Options {
        shell: Some(tty::Shell::new(launch.program.clone(), launch.args.clone())),
        working_directory: Some(cwd.to_path_buf()),
        drain_on_exit: true,
        env: launch.env.clone(),
        #[cfg(target_os = "windows")]
        escape_args: true,
    };
    let pty = tty::new(&options, WindowSize { num_lines: size.rows as u16, num_cols: size.cols as u16, cell_width: 8, cell_height: 16 }, 0)?;
    #[cfg(unix)] let process_id = Some(pty.child().id());
    #[cfg(not(unix))] let process_id = None;
    let event_loop = EventLoop::new(term.clone(), listener.clone(), pty, true, false)?;
    let notifier = Notifier(event_loop.channel());
    let lifetime = PtyLifetime { sender: event_loop.channel(), _process_id: process_id };
    event_loop.spawn();
    Ok(Pty { notifier, lifetime })
}

pub struct TerminalView {
    pub id: String,
    term: Arc<FairMutex<Term<Listener>>>,
    listener: Listener,
    /// The running process; None while the terminal is held (see `held_with`).
    pty: Option<Pty>,
    held: Option<Launch>,
    /// Typed into a held terminal, sent once its process runs.
    queued: Vec<u8>,
    /// When the process was started (the loading state gives up some seconds after).
    started: Option<Instant>,
    focus: FocusHandle,
    size: Size,
    bounds: Rc<Cell<Bounds<Pixels>>>,
    pub cwd: PathBuf,
    pub exited: bool,
    pub font: Font,
    pub font_size: Pixels,
    pub dark: bool,
    /// False until the process has drawn something; agent tabs show a loading state until then.
    pub ready: bool,
    /// Runs a coding agent (not a shell or ssh): busy is also worked out from its screen, since not every agent
    /// reports through hooks.
    pub agent: bool,
    /// When the program last drew something; an agent that has been quiet a few seconds is not working.
    pub last_output: Instant,
    /// True while a shell command (`preexec`) or CLI agent turn is actively running.
    pub busy: bool,
    /// Started with a prompt on its command line: working from the moment it comes up, not waiting at its prompt.
    pub prompted: bool,
    /// When the person last sent this agent a prompt of their own (Return at its prompt or queued while it
    /// works, the chat's composer, the phone) or stopped its turn (Esc, ^C), not an answer to a question it
    /// asked: a second opinion going back and forth by itself stops for them.
    pub typed_at: Option<Instant>,
    /// True when an agent hook signals it is waiting for user approval or input. Looking at the tab clears it
    /// (the badge, the tab's colour and the notification are for what is not seen yet).
    pub needs_attention: bool,
    /// The agent is waiting for the person (an approval, a question, its prompt) until they answer or it goes on by
    /// itself. Unlike `needs_attention`, looking at the tab doesn't end it: the lists of waiting sessions keep it.
    pub awaiting: bool,
    /// The tab came back waiting, as it was when Parcel closed: the agent starting up again doesn't end the wait.
    pub keep_waiting: bool,
    /// What the agent asks while `needs_attention` is set (its question, the approval it needs), for notifications.
    pub ask: Option<String>,
    /// Active command line reported by the shell or agent wrapper.
    pub active_command: Option<String>,
    /// Active CLI agent (`claude`, `codex`, `agy`…) running in this terminal.
    pub active_agent: Option<String>,
    /// The agent's conversation id, from its hooks; reopening the tab resumes it.
    pub agent_session: Option<String>,
    /// When the agent running here started (its wrapper said so): a conversation older than that isn't its own.
    pub agent_started: Option<std::time::SystemTime>,
    /// A text selection is being dragged: where the pointer is (window coordinates), followed even outside the
    /// view, so dragging past the top or bottom edge scrolls and keeps extending the selection.
    selecting: Option<gpui::Point<Pixels>>,
    autoscroll: bool,
    cell_px: Cell<(f32, f32)>,
    /// Text the input method is still composing (a dead key's accent, a CJK reading). While there is some, the
    /// platform sends every key to the input method first, so Return or Esc finish or cancel the composition
    /// instead of reaching the program, and nothing is typed twice.
    marked: String,
    /// When the prompt being typed (`send_prompt_with`'s timed steps) is through: a next one starts after it,
    /// so two prompts sent close together never interleave into one.
    typing_until: Instant,
    /// A size waiting to settle before the terminal is resized (cols, rows, since).
    pending_size: Option<(usize, usize, std::time::Instant)>,
    /// The first real size has been applied (later changes wait to settle).
    sized: bool,
    /// Active tool reported by an agent hook (e.g. `Bash`, `Edit`).
    pub active_tool: Option<String>,
    /// Exit status of the most recent interactive shell command or agent run.
    pub last_command_exit: Option<i32>,
    /// Card color, so the terminal blends into its rounded container.
    pub background: Option<Hsla>,
    scroll_remainder: f32,
    pub title: Option<String>,
    pub exit_code: Option<i32>,
    /// Remote SSH terminals cannot consume local clipboard image paths.
    pub local_files: bool,
    cell_pixels: (u16, u16),
    /// Files being dragged over the terminal from another app, typed on release (see `render`).
    drop_paths: Option<Vec<PathBuf>>,
}

impl EventEmitter<TerminalReady> for TerminalView {}
impl EventEmitter<TurnQuiet> for TerminalView {}

impl TerminalView {
    /// Process id of the shell (or command) running in this terminal.
    pub fn pid(&self) -> Option<u32> { self.pty.as_ref().and_then(|p| p.lifetime._process_id) }

    /// Starts the shell and its PTY reader. Call `TerminalView::new` inside `cx.new` with the result.
    /// Starts `command` (an agent CLI) directly as the terminal's process, or the user's shell when None.
    /// The login shell only loads the environment (PATH etc.); there is no prompt or login banner.
    pub fn spawn(cwd: &std::path::Path, shell: &str, command: Option<&str>) -> anyhow::Result<Spawned> { Self::spawn_with(cwd, shell, command, Default::default()) }

    pub fn spawn_with(cwd: &std::path::Path, shell: &str, command: Option<&str>, extra_env: std::collections::HashMap<String, String>) -> anyhow::Result<Spawned> {
        let mut s = Self::held_with(cwd, shell, command, extra_env);
        let launch = s.held.take().expect("a held terminal has its launch");
        s.pty = Some(start_pty(&launch, &s.cwd, &s.term, &s.listener, s.size)?);
        Ok(s)
    }

    /// A terminal whose process is not started yet: its tab can show (in its loading state) while it waits its
    /// turn, see `start`. Reopening many agents at once would otherwise have them all load their conversations
    /// together, and the one in front would come up last.
    pub fn held_with(cwd: &std::path::Path, shell: &str, command: Option<&str>, extra_env: std::collections::HashMap<String, String>) -> Spawned {
        let id = format!("term-{}", NEXT_TERMINAL_ID.fetch_add(1, Ordering::Relaxed));
        let size = Size { cols: 100, rows: 24 };
        let (tx, rx) = futures::channel::mpsc::unbounded();
        let wake_pending = Arc::new(AtomicBool::new(false));
        let listener = Listener { tx, wake_pending: wake_pending.clone() };
        let term = Arc::new(FairMutex::new(Term::new(Config::default(), &size, listener.clone())));
        let (program, args) = crate::agents::shell_invocation(shell, command);
        let mut env = std::collections::HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "Parcel".into());
        env.extend(crate::hooks::terminal_env(&id, cwd, &program));
        if let Some(path) = augmented_path() { env.insert("PATH".into(), path); }
        env.extend(extra_env);
        Spawned { id, term, listener, pty: None, held: Some(Launch { program, args, env }), rx, size, cwd: cwd.to_path_buf(), wake_pending }
    }

    /// Whether the process is still waiting its turn (see `held_with`).
    pub fn held(&self) -> bool { self.held.is_some() }

    /// Started a moment ago and not up yet: still loading (one that takes long stops counting after a while).
    pub fn starting(&self) -> bool {
        !self.ready && !self.exited && self.started.is_some_and(|t| t.elapsed() < std::time::Duration::from_secs(8))
    }

    /// Starts a held terminal's process at the size it has now (nothing when it already runs). What was typed
    /// into it meanwhile goes in once it runs.
    pub fn start(&mut self) {
        let Some(launch) = self.held.take() else { return };
        self.started = Some(Instant::now());
        match start_pty(&launch, &self.cwd, &self.term, &self.listener, self.size) {
            Ok(pty) => {
                let queued = std::mem::take(&mut self.queued);
                if !queued.is_empty() { pty.notifier.notify(queued); }
                self.pty = Some(pty);
            }
            Err(e) => {
                let mut parser: alacritty_terminal::vte::ansi::Processor = Default::default();
                parser.advance(&mut *self.term.lock(), format!("Could not start: {e}\r\n").as_bytes());
                self.exited = true; self.ready = true;
            }
        }
    }

    pub fn new(s: Spawned, font: Font, font_size: Pixels, cx: &mut Context<Self>) -> Self {
        let Spawned { id, term, listener, pty, held, mut rx, size, cwd, wake_pending } = s;
        let started = pty.is_some().then(Instant::now);
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(event) = rx.next().await {
                let mut events = vec![event];
                while events.len() < 256 { match rx.try_recv() { Ok(event) => events.push(event), Err(_) => break } }
                let had_wakeup = events.iter().any(|e| matches!(e, TermEvent::Wakeup));
                if had_wakeup { wake_pending.store(false, Ordering::Release); }
                let alive = this.update(cx, |view, cx| {
                    let was_ready = view.ready;
                    for event in events { match event {
                        TermEvent::Wakeup => {
                            view.last_output = Instant::now();
                            // Ready once a full screen is up: the alternate screen, or text on three lines or more. A
                            // login shell's own line or two (an instant prompt, a version manager's note) printed
                            // before the agent execs would otherwise end the loading state on an empty tab.
                            if !view.ready {
                                let term = view.term.lock();
                                let alt = term.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
                                let mut lines: Vec<i32> = vec![];
                                for c in term.renderable_content().display_iter.filter(|c| !matches!(c.c, ' ' | '\0' | '\t')) {
                                    let l = c.point.line.0;
                                    if !lines.contains(&l) { lines.push(l); if lines.len() >= 3 { break; } }
                                }
                                view.ready = alt || lines.len() >= 3;
                            }
                        }
                        TermEvent::Title(title) => view.title = Some(title),
                        TermEvent::ResetTitle => view.title = None,
                        TermEvent::PtyWrite(text) => view.write(text.into_bytes()),
                        TermEvent::ColorRequest(index, format) => {
                            let custom = view.term.lock().renderable_content().colors[index];
                            let color = custom.unwrap_or_else(|| match index {
                                256 => named(NamedColor::Foreground, view.dark),
                                257 => named(NamedColor::Background, view.dark),
                                258 => named(NamedColor::Cursor, view.dark),
                                _ if index < 256 => indexed(index as u8, view.dark),
                                _ => named(NamedColor::Foreground, view.dark),
                            });
                            view.write(format(color).into_bytes());
                        }
                        TermEvent::TextAreaSizeRequest(format) => view.write(format(WindowSize { num_cols: view.size.cols as u16, num_lines: view.size.rows as u16, cell_width: view.cell_pixels.0, cell_height: view.cell_pixels.1 }).into_bytes()),
                        TermEvent::ClipboardStore(_, text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
                        TermEvent::ChildExit(status) => { view.exit_code = status.code(); view.exited = true; view.ready = true; view.busy = false; view.needs_attention = false; view.awaiting = false; view.ask = None; view.active_command = None; view.active_agent = None; view.active_tool = None; }
                        TermEvent::Exit => { view.exited = true; view.ready = true; view.busy = false; view.needs_attention = false; view.awaiting = false; view.ask = None; view.active_command = None; view.active_agent = None; view.active_tool = None; }
                        _ => {}
                    }}
                    if view.ready != was_ready { cx.emit(TerminalReady); }
                    cx.notify();
                });
                if alive.is_err() { break; }
                if had_wakeup { cx.background_executor().timer(std::time::Duration::from_millis(16)).await; }
            }
        }).detach();
        // An agent that stops drawing is idle: every agent's working indicator animates, so a quiet screen for a
        // few seconds means a prompt is up, even when no hook said so (Codex, OpenCode, or a missed Stop).
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
                let alive = this.update(cx, |v, cx| {
                    // Nothing drawn ten seconds after it started: the loading state gives way to whatever is there.
                    if !v.ready && v.started.is_some_and(|t| t.elapsed() >= std::time::Duration::from_secs(10)) { v.ready = true; cx.emit(TerminalReady); cx.notify(); }
                    if v.agent && v.busy && !v.exited && v.last_output.elapsed() >= std::time::Duration::from_secs(4) {
                        v.busy = false; v.active_tool = None; cx.emit(TurnQuiet); cx.notify();
                    }
                });
                if alive.is_err() { break; }
            }
        }).detach();
        Self { id, term, listener, pty, held, queued: vec![], started, focus: cx.focus_handle(), size, bounds: Rc::new(Cell::new(Bounds::default())), cwd, exited: false, font, font_size, dark: false, background: None, ready: false, agent: false, last_output: Instant::now(), busy: false, prompted: false, typed_at: None, needs_attention: false, awaiting: false, keep_waiting: false, ask: None, active_command: None, active_agent: None, agent_session: None, agent_started: None, pending_size: None, sized: false, active_tool: None, last_command_exit: None, scroll_remainder: 0., title: None, exit_code: None, local_files: true, cell_pixels: (8, 16), drop_paths: None, selecting: None, autoscroll: false, cell_px: Cell::new((8., 16.)), marked: String::new(), typing_until: Instant::now() }
    }

    pub fn focus(&mut self, window: &mut Window, cx: &mut App) { self.needs_attention = false; self.ask = None; self.focus.focus(window, cx); }

    /// Sends input to the process. Typed into a held terminal, it starts it: the person wants it now.
    fn write(&mut self, bytes: impl Into<Vec<u8>>) {
        match &self.pty {
            Some(pty) => pty.notifier.notify(bytes.into()),
            None => { self.queued.extend(bytes.into()); self.start(); }
        }
    }

    /// Types `text` into the program running here as one paste (bracketed when it asks for that) and presses
    /// Return: a prompt sent to the agent in this tab.
    /// A prompt or answer went to an agent: it is working until its screen says otherwise (or a hook does).
    fn started_turn(&mut self) {
        if self.agent && !self.needs_attention { self.busy = true; self.last_output = Instant::now(); }
    }

    /// The agent came up: at its prompt, or, when it was started with a prompt, already at work on it.
    pub fn agent_came_up(&mut self) {
        self.busy = std::mem::take(&mut self.prompted);
        if self.busy { self.last_output = Instant::now(); }
    }

    pub fn send_prompt(&mut self, text: &str, cx: &mut Context<Self>) { self.send_prompt_with(&[], text, cx); }

    /// The person spoke to this agent themselves (see `typed_at`).
    pub fn person_took_over(&mut self) { self.typed_at = Some(Instant::now()); }

    /// `send_prompt` with files, the way a person would attach them in the agent's own input: each picture is
    /// pasted as its path on its own (Claude Code and Codex turn that into an attached "[Image #N]"), other files
    /// go in front of the text as `@path` references, and the text follows once the pictures have settled.
    /// Return goes in its own write a moment after the text: an agent that reads a paste and a CR in one read
    /// takes the CR as part of the paste and leaves the prompt unsent.
    pub fn send_prompt_with(&mut self, files: &[PathBuf], text: &str, cx: &mut Context<Self>) {
        if self.exited { return; }
        // Not started yet (a tab brought back held): it starts now, and the prompt waits for it to draw its screen,
        // or it would be typed ahead into a program that is still loading.
        let booting = self.held();
        if booting { self.start(); }
        self.started_turn();
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        let (images, others): (Vec<&PathBuf>, Vec<&PathBuf>) = files.iter().partition(|p| is_image_path(p));
        let mut body = others.iter().map(|p| file_reference(&p.to_string_lossy())).collect::<Vec<_>>().join(" ");
        if !text.is_empty() { if !body.is_empty() { body.push(' '); } body.push_str(text); }
        // (wait before, bytes)
        let mut steps: Vec<(u64, Vec<u8>)> = vec![];
        for (n, p) in images.iter().enumerate() {
            steps.push((0, paste_bytes(&path_arg(&p.to_string_lossy()), bracketed)));
            // A space keeps the next picture or the text apart from this one.
            if n + 1 < images.len() || !body.is_empty() { steps.push((0, b" ".to_vec())); }
        }
        if !body.is_empty() { steps.push((if images.is_empty() { 0 } else { 300 }, paste_bytes(&body, bracketed))); }
        // The Return waits for the paste to land: a long text pasted into Claude Code or Codex is still being taken
        // in after 150 ms, and a Return then lands inside it, leaving the prompt typed but never sent.
        let settle = (body.chars().count() as u64 / 8).min(900);
        steps.push(((if images.is_empty() && others.is_empty() { 150 } else { 500 }) + settle, b"\r".to_vec()));
        // Still typing the previous prompt: this one waits until its Return is in.
        let now = Instant::now();
        let lead = self.typing_until.saturating_duration_since(now).as_millis() as u64;
        if lead > 0 { steps[0].0 += lead + 50; }
        self.typing_until = now + std::time::Duration::from_millis(steps.iter().map(|s| s.0).sum::<u64>());
        self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        cx.spawn(async move |this, cx| {
            if booting {
                for _ in 0..100 {
                    cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                    if this.read_with(cx, |v, _| v.ready || v.exited).unwrap_or(true) { break; }
                }
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            }
            for (wait, bytes) in steps {
                if wait > 0 { cx.background_executor().timer(std::time::Duration::from_millis(wait)).await; }
                let sent = this.update(cx, |v, _| { if v.exited { return false; } v.write(bytes); true });
                if !matches!(sent, Ok(true)) { break; }
            }
            let _ = this.update(cx, |v, cx| { v.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom); cx.notify(); });
        }).detach();
    }

    /// One key by name, from the phone: "enter", "escape", "up", "down", "tab", "shift-tab", "ctrl-c", "backspace",
    /// or a single character.
    pub fn send_key(&mut self, key: &str) {
        if self.exited { return; }
        // Stopping the agent's turn from the chat or the phone is the person taking over, as at the keyboard.
        if self.agent && self.busy && !self.needs_attention && matches!(key, "escape" | "ctrl-c") { self.person_took_over(); }
        if key == "enter" { self.started_turn(); }
        let mode = *self.term.lock().mode();
        let (name, shift, control) = match key { "shift-tab" => ("tab", true, false), "ctrl-c" => ("c", false, true), k => (k, false, false) };
        let text = (name.chars().count() == 1).then_some(name);
        if let Some(seq) = key_bytes(name, text, shift, false, control, mode) { self.write(seq); }
        self.needs_attention = false; self.awaiting = false; self.ask = None;
        self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
    }

    /// Puts a prompt in the agent's input without sending it, for the user to read and send with Return
    /// ("Reuse tab (prepare)").
    pub fn prepare_prompt(&mut self, text: &str) {
        if self.exited { return; }
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(paste_bytes(text, bracketed));
        self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
    }

    fn cell_size(&self, window: &mut Window) -> (Pixels, Pixels) {
        let id = window.text_system().resolve_font(&self.font);
        let w = window.text_system().advance(id, self.font_size, 'm').map(|s| s.width).unwrap_or(self.font_size * 0.6);
        (w, (self.font_size * 1.2).round())
    }

    /// Follows the view's size. While a panel is being dragged the size changes every frame; resizing the
    /// terminal each time makes full-screen programs (Claude Code, vim) redraw constantly, so a new size is
    /// applied once it has held still for a moment (and right away the first time).
    fn sync_size(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let b = self.bounds.get();
        if b.size.width <= px(0.) { return; }
        let (cw, ch) = self.cell_size(window);
        self.cell_pixels = (f32::from(cw).max(1.) as u16, f32::from(ch).max(1.) as u16);
        let cols = ((b.size.width / cw).floor() as usize).clamp(10, u16::MAX as usize);
        let rows = ((b.size.height / ch).floor() as usize).clamp(3, u16::MAX as usize);
        if cols == self.size.cols && rows == self.size.rows { self.pending_size = None; return; }
        if self.sized {
            const SETTLE: std::time::Duration = std::time::Duration::from_millis(120);
            match self.pending_size {
                Some((c, r, at)) if c == cols && r == rows => { if at.elapsed() < SETTLE { return; } }
                _ => {
                    self.pending_size = Some((cols, rows, std::time::Instant::now()));
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(SETTLE + std::time::Duration::from_millis(10)).await;
                        let _ = this.update(cx, |_, cx| cx.notify());
                    }).detach();
                    return;
                }
            }
        }
        self.pending_size = None;
        self.sized = true;
        {
            self.size = Size { cols, rows };
            self.term.lock().resize(self.size);
            if let Some(pty) = &self.pty { let _ = pty.notifier.0.send(Msg::Resize(WindowSize { num_lines: rows as u16, num_cols: cols as u16, cell_width: f32::from(cw) as u16, cell_height: f32::from(ch) as u16 })); }
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if self.exited { return; }
        let Some(item) = cx.read_from_clipboard() else { return; };
        let paths: Vec<_> = item.entries.iter().filter_map(|entry| match entry { ClipboardEntry::ExternalPaths(paths) => Some(paths.paths().iter().cloned()), _ => None }).flatten().collect();
        if !paths.is_empty() { self.paste_paths(&paths, cx); return; }
        if let Some(text) = item.text() {
            let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
            self.write(paste_bytes(&text, bracketed));
            self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
            cx.notify();
        } else if let Some(image) = item.entries.into_iter().find_map(|entry| match entry { ClipboardEntry::Image(image) => Some(image), _ => None }) {
            if !self.local_files { super::toast("Upload the image to the server before using it in this SSH terminal.", cx); return; }
            cx.spawn(async move |this, cx| {
                let result = cx.background_spawn(async move {
                    // The temp folder has no spaces (Application Support does), so the pasted path is plain and agent
                    // CLIs see an image path they attach, not quoted text.
                    let dir = std::env::temp_dir().join("parcel-clipboard-images"); std::fs::create_dir_all(&dir)?;
                    // Files belong to pasted prompts; retain recent ones so the CLI can read them later.
                    for entry in std::fs::read_dir(&dir)?.flatten() {
                        if entry.metadata().ok().and_then(|m| m.modified().ok()).and_then(|m| m.elapsed().ok()).is_some_and(|age| age.as_secs() > 7 * 24 * 3600) { let _ = std::fs::remove_file(entry.path()); }
                    }
                    let path = dir.join(format!("paste-{}.{}", uuid::Uuid::new_v4().simple(), image.format.extension()));
                    crate::local::write_atomic(&path, &image.bytes)?;
                    Ok::<_, anyhow::Error>(path)
                }).await;
                let _ = this.update(cx, |view, cx| match result {
                    Ok(path) => view.paste_paths(&[path], cx),
                    Err(e) => super::toast(format!("Could not paste the image: {e:#}"), cx),
                });
            }).detach();
        }
    }

    fn drop_files(&mut self, paths: &[PathBuf], window: &mut Window, cx: &mut Context<Self>) {
        if !self.local_files { super::toast("Upload the files to the server before using them in this SSH terminal.", cx); return; }
        self.paste_paths(paths, cx);
        self.focus.focus(window, cx);
    }

    fn paste_paths(&mut self, paths: &[PathBuf], cx: &mut Context<Self>) {
        if self.exited { return; }
        let text = paths.iter().map(|path| path_arg(&path.to_string_lossy())).collect::<Vec<_>>().join(" ");
        let bracketed = self.term.lock().mode().contains(TermMode::BRACKETED_PASTE);
        self.write(paste_bytes(&text, bracketed));
        self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        cx.notify();
    }

    fn copy(&self, cx: &mut App) -> bool {
        let (text, cols) = { let term = self.term.lock(); (term.selection_to_string(), term.grid().columns()) };
        if let Some(text) = text.filter(|s| !s.is_empty()) {
            cx.write_to_clipboard(ClipboardItem::new_string(tidy_copied(&text, cols))); true
        } else { false }
    }

    /// Reads this terminal's text from any thread (`parcel read`): its last `n` lines, scrollback included,
    /// trailing blank lines and runs of blank lines folded away.
    pub fn reader(&self) -> crate::hooks::ScreenReader {
        let term = self.term.clone();
        std::sync::Arc::new(move |n: usize| {
            let term = term.lock();
            let grid = term.grid();
            let (rows, cols, history) = (grid.screen_lines() as i32, grid.columns(), grid.history_size() as i32);
            let mut out: Vec<String> = vec![];
            let mut blank = false;
            for row in (-history..rows).rev() {
                let line = &grid[Line(row)];
                let text: String = (0..cols).map(|c| line[Column(c)].c).collect::<String>().replace('\0', " ");
                let text = text.trim_end().to_string();
                if text.trim().is_empty() {
                    if !out.is_empty() && !blank { out.push(String::new()); }
                    blank = true;
                    continue;
                }
                blank = false;
                out.push(text);
                if out.len() >= n { break; }
            }
            while out.last().is_some_and(String::is_empty) { out.pop(); }
            out.reverse();
            out
        })
    }

    /// The last `n` lines on screen that have words in them, without the box drawing agents frame text with.
    pub fn screen_text(&self, n: usize) -> Vec<String> {
        let term = self.term.lock();
        let grid = term.grid();
        let (rows, cols) = (grid.screen_lines(), grid.columns());
        let mut out = vec![];
        for row in (0..rows).rev() {
            let line = &grid[Line(row as i32)];
            let text: String = (0..cols).map(|c| line[Column(c)].c).collect();
            let clean = text.trim_matches(|c: char| c.is_whitespace() || ('\u{2500}'..='\u{259f}').contains(&c) || c == '\0').trim().to_string();
            if !clean.chars().any(char::is_alphanumeric) { continue; }
            out.push(clean);
            if out.len() >= n { break; }
        }
        out.reverse();
        out
    }

    fn select_all(&mut self, cx: &mut Context<Self>) {
        let mut term = self.term.lock();
        let start = Point::new(Line(-(term.grid().history_size() as i32)), Column(0));
        let end = Point::new(Line(self.size.rows.saturating_sub(1) as i32), Column(self.size.cols.saturating_sub(1)));
        let mut selection = Selection::new(SelectionType::Simple, start, Side::Left);
        selection.update(end, Side::Right); term.selection = Some(selection);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let k = &ev.keystroke;
        let m = &k.modifiers;
        let shortcut = if cfg!(target_os = "macos") { m.platform } else { m.control && m.shift };
        if shortcut {
            // ⌘V and ⇧⌘V paste (bracketed when the program asked for it, so a pasted newline never runs anything).
            if k.key == "v" { self.paste(cx); cx.stop_propagation(); return; }
            if k.key == "c" && self.copy(cx) { cx.stop_propagation(); return; }
            if k.key == "a" { self.select_all(cx); cx.stop_propagation(); return; }
            if cfg!(target_os = "macos") {
                // Editing shortcuts of macOS text fields, as other terminals map them: ⌘⌫ deletes to the start of
                // the line (^U), ⌘← / ⌘→ go to its start and end (^A / ^E). Every shell's line editor knows these.
                if !self.exited && !m.alt && !m.shift && !m.control {
                    let seq: Option<&[u8]> = match k.key.as_str() { "backspace" => Some(b"\x15"), "left" => Some(b"\x01"), "right" => Some(b"\x05"), _ => None };
                    if let Some(seq) = seq { self.write(seq.to_vec()); self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Bottom); cx.stop_propagation(); cx.notify(); }
                }
                // Any other ⌘ key belongs to Parcel's shortcuts and menus.
                return;
            }
            // ⌃⇧ on Windows and Linux: past copy, paste and select all it is an ordinary ⌃⇧ key for the program.
        }
        // ⌃Tab, ⌃⇧Tab, ⌥Tab and ⌥⇧Tab switch tabs and projects in Parcel; they pass on to its key bindings.
        if k.key == "tab" && (m.control || m.alt) { return; }
        if self.exited { return; }
        let interrupt = k.key == "escape" || (k.key == "c" && m.control && !m.shift);
        if self.agent && !self.needs_attention && ((k.key == "enter" && !m.alt && !m.control && !m.shift) || (interrupt && self.busy)) { self.person_took_over(); }
        if k.key == "enter" && !m.alt && !m.control && !m.shift { self.started_turn(); }
        self.needs_attention = false; self.awaiting = false; self.ask = None;
        let mode = *self.term.lock().mode();
        // Plain text is left to the platform's text input, which delivers it through `replace_text_in_range`:
        // that way dead keys (ˆ ¨ ˜), the emoji picker, press-and-hold accents and CJK input work as in any
        // text field. Modified keys and the kitty protocol's "report all keys" mode are encoded here.
        let plain = !m.alt && !m.control && !mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC)
            && k.key_char.as_deref().is_some_and(|t| !t.is_empty() && t.chars().all(|c| !c.is_control()));
        if plain { return; }
        if let Some(seq) = key_bytes(&k.key, k.key_char.as_deref(), m.shift, m.alt, m.control, mode) {
            self.write(seq);
            let mut term = self.term.lock(); term.selection = None; term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
            cx.stop_propagation(); cx.notify();
        }
    }

    fn grid_point(&self, position: gpui::Point<Pixels>, window: &mut Window) -> (Point, Side) {
        let bounds = self.bounds.get(); let (cw, ch) = self.cell_size(window);
        self.cell_px.set((f32::from(cw), f32::from(ch)));
        let x = f32::from(position.x - bounds.origin.x) / f32::from(cw).max(1.);
        let y = f32::from(position.y - bounds.origin.y) / f32::from(ch).max(1.);
        let offset = self.term.lock().grid().display_offset() as i32;
        let point = Point::new(Line((y.floor() as i32).clamp(0, self.size.rows.saturating_sub(1) as i32) - offset), Column((x.floor() as i32).clamp(0, self.size.cols.saturating_sub(1) as i32) as usize));
        (point, if x.fract() < 0.5 { Side::Left } else { Side::Right })
    }

    fn on_mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        let (point, side) = self.grid_point(ev.position, window);
        let mode = *self.term.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !ev.modifiers.shift {
            let button = match ev.button { MouseButton::Left => 0, MouseButton::Middle => 1, MouseButton::Right => 2, _ => return };
            self.report_mouse(button, point, false, ev.modifiers, mode);
        } else if ev.button == MouseButton::Left {
            let ty = match ev.click_count { 2 => SelectionType::Semantic, 3.. => SelectionType::Lines, _ if ev.modifiers.alt => SelectionType::Block, _ => SelectionType::Simple };
            self.term.lock().selection = Some(Selection::new(ty, point, side));
            self.selecting = Some(ev.position);
        }
        cx.stop_propagation(); cx.notify();
    }

    fn on_mouse_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (point, _side) = self.grid_point(ev.position, window); let mode = *self.term.lock().mode();
        if !ev.modifiers.shift && (mode.contains(TermMode::MOUSE_MOTION) || (mode.contains(TermMode::MOUSE_DRAG) && ev.pressed_button.is_some())) {
            let button = match ev.pressed_button { Some(MouseButton::Left) => 0, Some(MouseButton::Middle) => 1, Some(MouseButton::Right) => 2, _ => 3 };
            self.report_mouse(32 + button, point, false, ev.modifiers, mode);
        } else if ev.pressed_button == Some(MouseButton::Left) && self.selecting.is_some() {
            self.drag_selection(ev.position, window, cx);
            cx.stop_propagation();
        }
    }

    /// The selection follows the pointer; past the top or bottom edge the view scrolls (faster the farther the
    /// pointer is) and the selection keeps growing, until the button is released.
    fn drag_selection(&mut self, pos: gpui::Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.selecting = Some(pos);
        let (point, side) = self.grid_point(pos, window);
        if let Some(selection) = &mut self.term.lock().selection { selection.update(point, side); }
        cx.notify();
        let b = self.bounds.get();
        let outside = pos.y < b.top() || pos.y > b.bottom();
        if outside && !self.autoscroll {
            self.autoscroll = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(40)).await;
                    let go = this.update(cx, |v, cx| v.autoscroll_step(cx)).unwrap_or(false);
                    if !go { let _ = this.update(cx, |v, _| v.autoscroll = false); break; }
                }
            }).detach();
        }
    }

    /// One step of the edge scroll; false once the drag ended or the pointer came back inside.
    fn autoscroll_step(&mut self, cx: &mut Context<Self>) -> bool {
        let Some(pos) = self.selecting else { return false };
        let b = self.bounds.get();
        let (cw, ch) = self.cell_px.get();
        let (above, below) = (f32::from(b.top() - pos.y), f32::from(pos.y - b.bottom()));
        let dist = above.max(below);
        if dist <= 0. { return false; }
        let lines = ((dist / ch.max(1.)).ceil() as i32).clamp(1, 8);
        let mut term = self.term.lock();
        term.scroll_display(alacritty_terminal::grid::Scroll::Delta(if above > 0. { lines } else { -lines }));
        let offset = term.grid().display_offset() as i32;
        let row = if above > 0. { 0 } else { self.size.rows.saturating_sub(1) as i32 };
        let col = ((f32::from(pos.x - b.origin.x) / cw.max(1.)).floor() as i32).clamp(0, self.size.cols.saturating_sub(1) as i32) as usize;
        let side = if above > 0. { Side::Left } else { Side::Right };
        if let Some(selection) = &mut term.selection { selection.update(Point::new(Line(row - offset), Column(col)), side); }
        drop(term);
        cx.notify();
        true
    }

    fn on_mouse_up(&mut self, ev: &MouseUpEvent, window: &mut Window, _cx: &mut Context<Self>) {
        self.selecting = None;
        let mode = *self.term.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !ev.modifiers.shift {
            let (point, _) = self.grid_point(ev.position, window);
            let button = match ev.button { MouseButton::Left => 0, MouseButton::Middle => 1, MouseButton::Right => 2, _ => return };
            self.report_mouse(button, point, true, ev.modifiers, mode);
        }
    }

    fn report_mouse(&mut self, button: u8, point: Point, release: bool, modifiers: Modifiers, mode: TermMode) {
        let row = point.line.0 + self.term.lock().grid().display_offset() as i32;
        if let Some(bytes) = mouse_bytes(button, point.column.0, row.max(0) as usize, release, modifiers.shift, modifiers.alt, modifiers.control, mode.contains(TermMode::SGR_MOUSE)) { self.write(bytes); }
    }

    fn on_scroll(&mut self, ev: &ScrollWheelEvent, window: &mut Window, cx: &mut Context<Self>) {
        let (_, ch) = self.cell_size(window);
        self.scroll_remainder += match ev.delta { ScrollDelta::Lines(p) => p.y, ScrollDelta::Pixels(p) => f32::from(p.y) / f32::from(ch).max(1.) };
        let lines = self.scroll_remainder.trunc() as i32;
        if lines == 0 { return; }
        self.scroll_remainder -= lines as f32;
        let mode = *self.term.lock().mode();
        if mode.intersects(TermMode::MOUSE_MODE) && !ev.modifiers.shift {
            let (point, _) = self.grid_point(ev.position, window);
            for _ in 0..lines.unsigned_abs().min(100) { self.report_mouse(if lines > 0 { 64 } else { 65 }, point, false, ev.modifiers, mode); }
        } else if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) && !ev.modifiers.shift {
            let arrow = key_bytes(if lines > 0 { "up" } else { "down" }, None, false, false, false, mode).unwrap();
            self.write(arrow.repeat(lines.unsigned_abs().min(100) as usize));
        } else { self.term.lock().scroll_display(alacritty_terminal::grid::Scroll::Delta(lines)); }
        cx.stop_propagation(); cx.notify();
    }

}

fn augmented_path() -> Option<String> {
    let mut dirs: Vec<PathBuf> = std::env::var_os("PATH").map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    if let Some(home) = dirs::home_dir() {
        let parcel_bin = home.join(".parcel/bin");
        dirs.retain(|d| d != &parcel_bin);
        let mut extra = vec![
            parcel_bin,
            home.join(".cargo/bin"),
            home.join(".local/bin"),
            home.join(".bun/bin"),
            home.join("Library/pnpm"),
            home.join(".local/share/pnpm"),
            home.join(".volta/bin"),
            home.join(".fly/bin"),
            home.join(".orbstack/bin"),
            PathBuf::from("/opt/homebrew/bin"),
            PathBuf::from("/opt/homebrew/sbin"),
            PathBuf::from("/usr/local/bin"),
        ];
        extra.retain(|d| (d.is_dir() || d.ends_with(".parcel/bin")) && !dirs.contains(d));
        extra.extend(dirs);
        dirs = extra;
    }
    std::env::join_paths(dirs).ok().and_then(|s| s.into_string().ok())
}

/// A pasted or dropped path as a terminal would type it: plain when it is safe, else with each special
/// character escaped by a backslash (what Terminal and iTerm insert on drop), which shells and agent CLIs
/// (Claude Code, Codex) both read as one path. Windows paths are quoted instead.
fn is_image_path(path: &std::path::Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| matches!(e.to_ascii_lowercase().as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp"))
}

/// A file named in a prompt as the agents read it: `@path`, quoted when it has spaces.
fn file_reference(path: &str) -> String {
    if !path.contains(|c: char| c.is_whitespace() || c == '@') { return format!("@{path}"); }
    if !path.contains('"') { return format!("@\"{path}\""); }
    format!("@'{path}'")
}

fn path_arg(path: &str) -> String {
    if cfg!(windows) { return if path.contains(' ') { format!("\"{path}\"") } else { path.to_string() }; }
    let mut out = String::with_capacity(path.len());
    for c in path.chars() {
        if !(c.is_alphanumeric() || "/._-+@%:,~".contains(c)) { out.push('\\'); }
        out.push(c);
    }
    out
}

/// Typed text, from the platform's text input: what the keyboard composes (IME, dead keys, emoji picker,
/// press-and-hold accents) comes here, the rest of the keys through `on_key`. There is no text to edit, so
/// ranges are empty and marked text is left to the system's own display; the cursor cell is given for the
/// IME's candidate window.
impl EntityInputHandler for TerminalView {
    fn text_for_range(&mut self, _: std::ops::Range<usize>, _: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> { None }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> { None }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> {
        (!self.marked.is_empty()).then(|| 0..self.marked.encode_utf16().count())
    }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) { self.marked.clear(); }
    fn replace_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.marked.clear();
        if self.exited || text.is_empty() { return; }
        self.needs_attention = false; self.awaiting = false; self.ask = None;
        self.write(text.as_bytes().to_vec());
        let mut term = self.term.lock(); term.selection = None; term.scroll_display(alacritty_terminal::grid::Scroll::Bottom);
        cx.notify();
    }
    // Only remembered, never written: the program gets the composed text once, from `replace_text_in_range`.
    fn replace_and_mark_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) {
        self.marked = text.to_string();
    }
    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, element: Bounds<Pixels>, window: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let (cw, ch) = self.cell_size(window);
        let cursor = self.term.lock().renderable_content().cursor.point;
        Some(Bounds::new(point(element.origin.x + cw * cursor.column.0 as f32, element.origin.y + ch * cursor.line.0.max(0) as f32), size(cw, ch)))
    }
    fn character_index_for_point(&mut self, _: gpui::Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { None }
}

fn paste_bytes(text: &str, bracketed: bool) -> Vec<u8> {
    // Strip embedded control escapes so pasted text cannot terminate bracketed paste itself.
    let text: String = text.replace("\r\n", "\n").replace('\r', "\n").chars().filter(|c| !c.is_control() || *c == '\n' || *c == '\t').collect();
    if bracketed { format!("\x1b[200~{text}\x1b[201~").into_bytes() } else { text.replace('\n', "\r").into_bytes() }
}

/// The bytes a key sends to the program running in the terminal, encoded the way xterm does (and so
/// Terminal.app, iTerm2 and Ghostty): modifiers ride as the CSI parameter `1 + ⇧ + 2·⌥ + 4·⌃`
/// (`\x1b[1;5D` is ⌃←), the cursor keys switch to SS3 (`\x1bOA`) in application cursor mode (DECCKM), and ⌥
/// is Meta (an ESC prefix) unless the layout composes a character with it. When the program has pushed the
/// kitty keyboard protocol, Esc, Enter, Tab, Backspace and modified text keys use its `CSI code;mods u` form.
///
/// Return with ⇧ or ⌥ sends ESC CR (Meta-Return). Claude Code and Codex read it as "new line"
/// without the kitty protocol: it is what Claude Code's `/terminal-setup` makes VS Code and Terminal.app send,
/// and the ⌥⏎ its docs name. `\x1b[13;2u` would only be understood after Claude Code pushed the kitty protocol,
/// which it does only for terminals it knows by `TERM_PROGRAM` (we are "Parcel"); a stray CSI u otherwise ends
/// up as literal text. ⇧⏎ in kitty mode is `\x1b[13;2u` (below).
fn key_bytes(key: &str, text: Option<&str>, shift: bool, alt: bool, control: bool, mode: TermMode) -> Option<Vec<u8>> {
    let modifier = 1 + shift as u8 + 2 * alt as u8 + 4 * control as u8;
    let kitty = mode.intersects(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC);
    let all_keys = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    // ⌥← / ⌥→ move by word: ESC b / ESC f (backward-word / forward-word), which bash, zsh, fish, readline and
    // Claude Code all bind out of the box, unlike `\x1b[1;3D`. The same as iTerm2's and Ghostty's defaults.
    if alt && !shift && !control && !kitty {
        match key { "left" => return Some(b"\x1bb".to_vec()), "right" => return Some(b"\x1bf".to_vec()), _ => {} }
    }
    let cursor = match key { "up" => Some('A'), "down" => Some('B'), "right" => Some('C'), "left" => Some('D'), "home" => Some('H'), "end" => Some('F'), _ => None };
    if let Some(code) = cursor {
        return Some(if modifier != 1 { format!("\x1b[1;{modifier}{code}") } else if mode.contains(TermMode::APP_CURSOR) { format!("\x1bO{code}") } else { format!("\x1b[{code}") }.into_bytes());
    }
    let function = match key { "f1" => Some(('P', 0)), "f2" => Some(('Q', 0)), "f3" => Some(('R', 0)), "f4" => Some(('S', 0)), "f5" => Some(('~', 15)), "f6" => Some(('~', 17)), "f7" => Some(('~', 18)), "f8" => Some(('~', 19)), "f9" => Some(('~', 20)), "f10" => Some(('~', 21)), "f11" => Some(('~', 23)), "f12" => Some(('~', 24)), _ => None };
    if let Some((code, number)) = function {
        return Some(if number == 0 { if modifier == 1 { format!("\x1bO{code}") } else { format!("\x1b[1;{modifier}{code}") } } else if modifier == 1 { format!("\x1b[{number}~") } else { format!("\x1b[{number};{modifier}~") }.into_bytes());
    }
    // ⌥⌦ deletes the word ahead. Shells bind ESC d (kill-word) out of the box but not the CSI form `\x1b[3;3~`.
    if key == "delete" && alt && !shift && !control && !kitty { return Some(b"\x1bd".to_vec()); }
    let csi_key = match key { "insert" => Some(2), "delete" => Some(3), "pageup" => Some(5), "pagedown" => Some(6), _ => None };
    if let Some(code) = csi_key { return Some(if modifier == 1 { format!("\x1b[{code}~") } else { format!("\x1b[{code};{modifier}~") }.into_bytes()); }
    let printable = |t: &&str| !t.is_empty() && t.chars().all(|c| !c.is_control());
    // ⌥ composing a character the key alone doesn't give types that character: @ on ⌥Q and € on ⌥E of a Turkish
    // keyboard, { } [ ] | \ ~ on most European layouts. ⌥ is Meta only when the layout composes nothing new,
    // as Terminal.app does out of the box. (⌥Space composes a no-break space, which shells reject: Meta-Space.)
    if alt && !control && key != "space" {
        if let Some(t) = text.filter(printable).filter(|t| *t != key) { return Some(t.as_bytes().to_vec()); }
    }
    // The kitty keyboard protocol (CSI > flags u), once the program asks for it: Esc is always `CSI 27 u`, so
    // it never reads as the start of a sequence; Enter, Tab and Backspace stay legacy unless modified; text
    // (shifted or not) stays text unless "report all keys" is on. Everything else modified is `CSI code;mods u`
    // with the key's unshifted code point.
    if kitty {
        let code = match key {
            "escape" => Some(27), "enter" => Some(13), "tab" => Some(9), "backspace" => Some(127), "space" => Some(32),
            k if k.chars().count() == 1 => k.chars().next().map(|c| c.to_lowercase().next().unwrap_or(c) as u32),
            _ => None,
        };
        if let Some(code) = code {
            let legacy = !all_keys && match key {
                "escape" => false,
                "enter" | "tab" | "backspace" => modifier == 1,
                _ => modifier == 1 || (modifier == 2 && text.filter(printable).is_some()),
            };
            if !legacy { return Some(if modifier == 1 { format!("\x1b[{code}u") } else { format!("\x1b[{code};{modifier}u") }.into_bytes()); }
        }
    }
    let meta = |mut v: Vec<u8>| { if alt { v.insert(0, 0x1b); } v };
    match key {
        "enter" if alt || shift => Some(b"\x1b\r".to_vec()),
        "enter" => Some(if mode.contains(TermMode::LINE_FEED_NEW_LINE) { b"\r\n".to_vec() } else { b"\r".to_vec() }),
        // ⌫ is DEL; ⌃⌫ is ^H (xterm's "backspace sends ^H" with ⌃), which readline and Claude Code treat as
        // backspace too, and vim and emacs keep apart; ⌥⌫ is Meta-DEL, backward-kill-word.
        "backspace" => Some(meta(if control { vec![0x08] } else { vec![0x7f] })),
        "tab" => Some(if shift { b"\x1b[Z".to_vec() } else { b"\t".to_vec() }),
        // A lone ESC, written at once: no delay, no debounce, so Esc Esc reaches the program as two presses.
        "escape" => Some(meta(vec![0x1b])),
        "space" if control => Some(meta(vec![0])),
        "space" if alt => Some(b"\x1b ".to_vec()),
        key if control && key.chars().count() == 1 => ctrl_byte(key.chars().next()?).map(|b| meta(vec![b])),
        _ => text.filter(printable).map(|s| meta(s.as_bytes().to_vec())),
    }
}

/// ⌃ with a key, as xterm maps it: letters to 1–26, ⌃@ / ⌃2 to NUL, ⌃[ / ⌃3 to ESC, ⌃\ ⌃] ⌃^ ⌃_ (and ⌃4–⌃7,
/// ⌃/ and ⌃- for the last) to 28–31, ⌃8 and ⌃? to DEL.
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 & 0x1f,
        '@' | '2' | ' ' | '`' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' | '~' => 0x1e,
        '_' | '7' | '/' | '-' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

fn mouse_bytes(button: u8, col: usize, row: usize, release: bool, shift: bool, alt: bool, control: bool, sgr: bool) -> Option<Vec<u8>> {
    let mods = 4 * shift as u8 + 8 * alt as u8 + 16 * control as u8;
    if sgr { return Some(format!("\x1b[<{};{};{}{}", button + mods, col + 1, row + 1, if release { 'm' } else { 'M' }).into_bytes()); }
    if col >= 223 || row >= 223 { return None; }
    Some(vec![0x1b, b'[', b'M', 32 + if release { 3 } else { button } + mods, 33 + col as u8, 33 + row as u8])
}

/// GitHub-like terminal colors (the "github" scheme).
fn named(c: NamedColor, dark: bool) -> Rgb {
    use NamedColor::*;
    let hex = |v: u32| Rgb { r: (v >> 16) as u8, g: (v >> 8) as u8, b: v as u8 };
    let light = [0x24292f, 0xcf222e, 0x116329, 0x4d2d00, 0x0969da, 0x8250df, 0x1b7c83, 0x6e7781, 0x57606a, 0xa40e26, 0x1a7f37, 0x633c01, 0x218bff, 0xa475f9, 0x3192aa, 0x8c959f];
    let darkp = [0x484f58, 0xff7b72, 0x3fb950, 0xd29922, 0x58a6ff, 0xbc8cff, 0x39c5cf, 0xb1bac4, 0x6e7681, 0xffa198, 0x56d364, 0xe3b341, 0x79c0ff, 0xd2a8ff, 0x56d4dd, 0xffffff];
    let p = if dark { darkp } else { light };
    match c {
        Foreground | BrightForeground => hex(if dark { 0xe6edf3 } else { 0x1f2328 }),
        Background => hex(if dark { 0x1c1c1e } else { 0xffffff }),
        DimForeground => hex(if dark { 0x8b949e } else { 0x57606a }),
        Cursor => hex(if dark { 0xe6edf3 } else { 0x1f2328 }),
        other => {
            let i = other as usize;
            if i < 16 { hex(p[i]) } else if (DimBlack as usize..=DimWhite as usize).contains(&i) { hex(p[i - DimBlack as usize]) } else { hex(p[7]) }
        }
    }
}

fn indexed(i: u8, dark: bool) -> Rgb {
    if i < 16 {
        use NamedColor::*;
        const ALL: [NamedColor; 16] = [Black, Red, Green, Yellow, Blue, Magenta, Cyan, White, BrightBlack, BrightRed, BrightGreen, BrightYellow, BrightBlue, BrightMagenta, BrightCyan, BrightWhite];
        return named(ALL[i as usize], dark);
    }
    if i < 232 {
        let i = i - 16;
        let v = |x: u8| if x == 0 { 0 } else { x * 40 + 55 };
        return Rgb { r: v(i / 36), g: v((i / 6) % 6), b: v(i % 6) };
    }
    let g = 8 + (i - 232) * 10;
    Rgb { r: g, g, b: g }
}

fn to_hsla(c: Rgb) -> Hsla { Rgba { r: c.r as f32 / 255., g: c.g as f32 / 255., b: c.b as f32 / 255., a: 1. }.into() }

fn resolve(c: AnsiColor, dark: bool) -> Rgb {
    match c { AnsiColor::Named(n) => named(n, dark), AnsiColor::Spec(rgb) => rgb, AnsiColor::Indexed(i) => indexed(i, dark) }
}

impl Focusable for TerminalView { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

/// Files dragged from the Files or Changes list: dropped on a terminal, their paths are typed there. Those
/// from the Files tree (`tree`) can also be dropped on one of its folders, which moves them.
#[derive(Clone)]
pub(crate) struct FileDrag { pub paths: Vec<std::path::PathBuf>, pub label: SharedString, pub tree: bool }

impl Render for FileDrag {
    // A small pill with the name follows the pointer.
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_component::ActiveTheme as _;
        let p = super::theme::Palette::new(cx.theme());
        div().px_2().py_1().rounded(px(6.)).bg(p.peek).border_1().border_color(p.border_strong).shadow_sm()
            .text_size(px(12.)).text_color(p.text).child(self.label.clone())
    }
}

/// A row of a server's file list dragged onto a folder of the same list, which moves it there (with the other
/// selected rows when it is one of them). `lead` is the row taken.
#[derive(Clone)]
pub(crate) struct RemoteDrag { pub tab: u64, pub lead: crate::remote::Entry, pub label: SharedString }

impl Render for RemoteDrag {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use gpui_component::ActiveTheme as _;
        let p = super::theme::Palette::new(cx.theme());
        div().px_2().py_1().rounded(px(6.)).bg(p.peek).border_1().border_color(p.border_strong).shadow_sm()
            .text_size(px(12.)).text_color(p.text).child(self.label.clone())
    }
}

impl Render for TerminalView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_size(window, cx);
        // A held terminal on screen starts now, at its real size.
        if self.sized { self.start(); }
        let (cw, ch) = self.cell_size(window);
        let dark = self.dark;
        let font = self.font.clone();
        let default_bg = named(NamedColor::Background, dark);
        let focused = self.focus.is_focused(window);

        // Build one styled line per screen row.
        let term = self.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let cursor = content.cursor.point;
        let rows = self.size.rows;
        let mut lines: Vec<(String, Vec<TextRun>)> = vec![(String::new(), vec![]); rows];
        let mut last_col = vec![0usize; rows];
        // Block elements (▀ ▐ ▛ █ ░ …) are painted as rectangles filling their cells, as terminals do,
        // so logos built from them (Claude Code's, for one) join up whatever the font is.
        let mut blocks: Vec<(usize, usize, char, Hsla)> = vec![];
        for cell in content.display_iter {
            let row = cell.point.line.0 + offset;
            if row < 0 || row as usize >= rows { continue; }
            let row = row as usize;
            let (text, runs) = &mut lines[row];
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) { continue; }
            // pad skipped columns
            while last_col[row] < cell.point.column.0 { text.push(' '); push_run(runs, 1, &font, to_hsla(named(NamedColor::Foreground, dark)), None, false); last_col[row] += 1; }
            let mut fg = resolve(cell.fg, dark);
            let mut bg = resolve(cell.bg, dark);
            if cell.flags.contains(Flags::INVERSE) { std::mem::swap(&mut fg, &mut bg); }
            let is_cursor = focused && cell.point == Point::new(Line(cursor.line.0), Column(cursor.column.0)) && content.cursor.shape != alacritty_terminal::vte::ansi::CursorShape::Hidden;
            if content.selection.is_some_and(|s| s.contains_cell(&cell, cursor, content.cursor.shape)) { bg = if dark { Rgb { r: 52, g: 75, b: 105 } } else { Rgb { r: 190, g: 215, b: 245 } }; }
            if is_cursor { std::mem::swap(&mut fg, &mut bg); if bg == default_bg { bg = named(NamedColor::Cursor, dark); fg = default_bg; } }
            let mut ch = if cell.c == '\0' || cell.c == '\t' { ' ' } else { cell.c };
            if block_rects(ch).is_some() { blocks.push((row, cell.point.column.0, ch, to_hsla(fg))); ch = ' '; }
            let before = text.len();
            text.push(ch);
            if let Some(extra) = cell.zerowidth() { for z in extra { text.push(*z); } }
            let len = text.len() - before;
            let bold = cell.flags.contains(Flags::BOLD);
            push_run(runs, len, &font, to_hsla(fg), (bg != default_bg).then(|| to_hsla(bg)), bold);
            last_col[row] = cell.point.column.0 + if cell.flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
        }
        drop(term);

        let bounds = self.bounds.clone();
        let view_id = cx.entity_id();
        let drop_target = cx.entity().downgrade();
        let (focus, input_view) = (self.focus.clone(), cx.entity());
        div()
            .id("terminal")
            .key_context("Terminal")
            .track_focus(&self.focus)
            .flex()
            .flex_col()
            .size_full()
            .px_2()
            .py_1()
            .bg(self.background.unwrap_or_else(|| to_hsla(default_bg)))
            .font(self.font.clone())
            .text_size(self.font_size)
            .line_height(ch)
            .cursor_text()
            .on_key_down(cx.listener(Self::on_key))
            .on_scroll_wheel(cx.listener(Self::on_scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Right, cx.listener(Self::on_mouse_down))
            .on_mouse_down(MouseButton::Middle, cx.listener(Self::on_mouse_down))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Right, cx.listener(Self::on_mouse_up))
            .on_mouse_up(MouseButton::Middle, cx.listener(Self::on_mouse_up))
            .on_action(cx.listener(|view, _: &gpui_component::input::Paste, _, cx| view.paste(cx)))
            // Dropping files (a screenshot's thumbnail, files from Finder) types their paths, like other terminals.
            // Not `on_drop`: gpui only drops on a hovered element, and after typing (keyboard input) a drag from
            // another app never counts as hovering. Drag moves arrive regardless, so remember what is over us and
            // take the release ourselves (below).
            .on_drag_move(cx.listener(|view, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                view.drop_paths = ev.bounds.contains(&ev.event.position).then(|| ev.drag(cx).paths().to_vec());
            }))
            // Rows dragged from the Files or Changes list, the same way.
            .on_drag_move(cx.listener(|view, ev: &DragMoveEvent<FileDrag>, _, cx| {
                view.drop_paths = ev.bounds.contains(&ev.event.position).then(|| ev.drag(cx).paths.clone());
            }))
            .on_action(cx.listener(|view, _: &gpui_component::input::Copy, _, cx| { view.copy(cx); }))
            .on_action(cx.listener(|view, _: &gpui_component::input::SelectAll, _, cx| view.select_all(cx)))
            .child(
                div().relative().flex_1().min_h_0().w_full().overflow_hidden()
                    .child(canvas(move |b, window, _| { if bounds.replace(b) != b { window.on_next_frame(move |_, cx| cx.notify(view_id)); } }, move |b, _, window, cx| {
                        // Text input (typing, IME, dead keys, emoji) reaches `replace_text_in_range` while focused.
                        window.handle_input(&focus, ElementInputHandler::new(b, input_view.clone()), cx);
                        // A selection being dragged follows the pointer anywhere in the window (the view's own
                        // listeners stop at its edge), and ends wherever the button is released.
                        let sel = drop_target.clone();
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture || ev.pressed_button != Some(MouseButton::Left) { return; }
                            let _ = sel.update(cx, |view, cx| { if view.selecting.is_some() && !b.contains(&ev.position) { view.drag_selection(ev.position, window, cx); } });
                        });
                        let sel_up = drop_target.clone();
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                            if phase != DispatchPhase::Capture || ev.button != MouseButton::Left { return; }
                            let _ = sel_up.update(cx, |view, _| { view.selecting = None; });
                        });
                        // The release of a file drag over the terminal (see `on_drag_move` above).
                        let this = drop_target.clone();
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture { return; }
                            let _ = this.update(cx, |view, cx| {
                                let Some(paths) = view.drop_paths.take() else { return };
                                if !b.contains(&ev.position) || !cx.has_active_drag() { return; }
                                cx.stop_active_drag(window);
                                cx.stop_propagation();
                                view.drop_files(&paths, window, cx);
                            });
                        });
                    }).absolute().top_0().left_0().size_full())

                    .children(lines.into_iter().map(move |(text, runs)| {
                        div().h(ch).min_w(cw * 1.).whitespace_nowrap().child(if text.is_empty() { StyledText::new(" ").into_any_element() } else { StyledText::new(text).with_runs(runs).into_any_element() })
                    }))
                    // Painted after the text, so cell backgrounds (Claude Code draws its logo on black cells) do not cover the blocks.
                    .child(canvas(|_, _, _| {}, move |b, _, window, _| {
                        let (w, h) = (f32::from(cw), f32::from(ch));
                        for (row, col, c, color) in &blocks {
                            let (x, y) = (f32::from(b.origin.x) + *col as f32 * w, f32::from(b.origin.y) + *row as f32 * h);
                            for (x0, y0, x1, y1, alpha) in block_rects(*c).unwrap_or_default() {
                                // Snap to whole pixels so neighbouring cells meet without seams.
                                let (l, t, r, btm) = ((x + x0 * w).round(), (y + y0 * h).round(), (x + x1 * w).round(), (y + y1 * h).round());
                                if r > l && btm > t { window.paint_quad(fill(Bounds::from_corners(point(px(l), px(t)), point(px(r), px(btm))), color.opacity(alpha))); }
                            }
                        }
                    // Pinned to the top-left: an absolute child without offsets sits after the lines, at the bottom.
                    }).absolute().top_0().left_0().size_full()),
            )
            .when(self.exited, |d| d.child(div().flex_shrink_0().text_color(to_hsla(named(NamedColor::DimForeground, dark))).child(match self.exit_code { Some(0) => "[process exited]".to_owned(), Some(code) => format!("[process exited with status {code}]"), None => "[process terminated]".to_owned() })))
    }
}

/// Rectangles (x0, y0, x1, y1 as fractions of the cell, and opacity) for a Unicode block element.
fn block_rects(c: char) -> Option<Vec<(f32, f32, f32, f32, f32)>> {
    let n = c as u32;
    let quads = |bits: u8| {
        [(1, 0., 0.), (2, 0.5, 0.), (4, 0., 0.5), (8, 0.5, 0.5)].into_iter().filter(|(b, _, _)| bits & b != 0).map(|(_, x, y)| (x, y, x + 0.5, y + 0.5, 1.)).collect::<Vec<_>>()
    };
    Some(match n {
        0x2580 => vec![(0., 0., 1., 0.5, 1.)],
        0x2581..=0x2588 => { let f = (n - 0x2580) as f32 / 8.; vec![(0., 1. - f, 1., 1., 1.)] }
        0x2589..=0x258F => { let f = (0x2590 - n) as f32 / 8.; vec![(0., 0., f, 1., 1.)] }
        0x2590 => vec![(0.5, 0., 1., 1., 1.)],
        0x2591..=0x2593 => vec![(0., 0., 1., 1., (n - 0x2590) as f32 * 0.25)],
        0x2594 => vec![(0., 0., 1., 0.125, 1.)],
        0x2595 => vec![(0.875, 0., 1., 1., 1.)],
        0x2596..=0x259F => quads([4, 8, 1, 1 | 4 | 8, 1 | 8, 1 | 2 | 4, 1 | 2 | 8, 2, 2 | 4, 2 | 4 | 8][(n - 0x2596) as usize]),
        _ => return None,
    })
}

fn push_run(runs: &mut Vec<TextRun>, len: usize, font: &Font, color: Hsla, bg: Option<Hsla>, bold: bool) {
    let weight = if bold { FontWeight::BOLD } else { FontWeight::NORMAL };
    if let Some(last) = runs.last_mut() {
        if last.color == color && last.background_color == bg && last.font.weight == weight { last.len += len; return; }
    }
    runs.push(TextRun { len, font: Font { weight, ..font.clone() }, color, background_color: bg, underline: None, strikethrough: None });
}

use gpui::prelude::FluentBuilder as _;

/// The configured terminal font when installed, else the platform monospace font; an installed
/// Nerd Font is added as fallback so prompt glyphs render instead of "?".
/// Resolves a monospace font once per family name. Listing the system fonts is slow (tens of
/// milliseconds), so the answer is cached; this is called while drawing every frame.
pub fn resolve_font(family: &str, cx: &App) -> Font {
    thread_local! { static CACHE: std::cell::RefCell<std::collections::HashMap<String, Font>> = Default::default(); }
    if let Some(font) = CACHE.with(|c| c.borrow().get(family).cloned()) { return font; }
    let font = resolve_font_uncached(family, cx);
    CACHE.with(|c| c.borrow_mut().insert(family.to_string(), font.clone()));
    font
}

fn resolve_font_uncached(family: &str, cx: &App) -> Font {
    let names = cx.text_system().all_font_names();
    let installed = |f: &str| names.iter().any(|n| n.eq_ignore_ascii_case(f));
    let platform = if cfg!(target_os = "macos") { "Menlo" } else if cfg!(windows) { "Consolas" } else { "DejaVu Sans Mono" };
    let primary = if !family.trim().is_empty() && installed(family.trim()) { family.trim().to_string() } else { platform.to_string() };
    // For prompt icons only; Meslo (Menlo's metrics) and the common coding fonts first, so a missing
    // glyph does not come from an odd-sized font that happens to sort first.
    let preferred = ["MesloLGS Nerd Font Mono", "MesloLGM Nerd Font Mono", "JetBrainsMono Nerd Font Mono", "Hack Nerd Font Mono", "FiraCode Nerd Font Mono", "SauceCodePro Nerd Font Mono", "MesloLGS NF"];
    let mut fallbacks: Vec<String> = preferred.iter().filter(|f| installed(f)).take(1).map(|f| f.to_string()).collect();
    if fallbacks.is_empty() { fallbacks = names.iter().filter(|n| n.contains("Nerd Font Mono")).take(1).cloned().collect(); }
    if fallbacks.is_empty() { fallbacks = names.iter().filter(|n| n.contains("Nerd Font")).take(1).cloned().collect(); }
    fallbacks.push("Apple Symbols".into());
    Font { family: primary.into(), fallbacks: Some(FontFallbacks::from_fonts(fallbacks)), ..Font::default() }
}

/// Text copied from a terminal. When it is a quoted block an agent drew (every line behind a bar down the left
/// edge, `  ▎ like this`), the bars are dropped and the lines the program broke at the terminal's width are
/// joined again, so what is pasted reads as the paragraph it was. Anything else (code, tables, command output)
/// is copied exactly as it is.
fn tidy_copied(text: &str, cols: usize) -> String {
    const BARS: [char; 5] = ['▎', '▏', '▍', '▌', '┃'];
    // Bytes of the bar with its indent and the space after it, when the line starts with one.
    fn gutter(line: &str) -> Option<usize> {
        let t = line.trim_start_matches(' ');
        let rest = t.strip_prefix(BARS)?;
        Some((line.len() - t.len()) + (t.len() - rest.len()) + usize::from(rest.starts_with(' ')))
    }
    // A line that starts something of its own (a list item, a heading, a code fence, an indented line) is never
    // the continuation of the one above it.
    fn starts_block(s: &str) -> bool {
        let first = s.split_whitespace().next().unwrap_or("");
        s.starts_with(char::is_whitespace) || matches!(first, "-" | "*" | "•" | "–" | ">" | "#" | "##" | "###") || first.starts_with("```")
            || first.trim_end_matches(['.', ')']).parse::<u32>().is_ok() && first.ends_with(['.', ')'])
    }
    let lines: Vec<&str> = text.split('\n').map(str::trim_end).collect();
    let bars: Vec<Option<usize>> = lines.iter().map(|l| gutter(l)).collect();
    // A quoted block: the bar is on every line but, when the selection began inside the first, that one.
    let quoted = bars.iter().any(Option::is_some)
        && lines.iter().zip(&bars).enumerate().all(|(i, (l, b))| b.is_some() || l.is_empty() || i == 0);
    if !quoted || cols == 0 { return text.to_string(); }
    let body: Vec<&str> = lines.iter().zip(&bars).map(|(l, b)| b.map_or(*l, |n| &l[n..]).trim_end()).collect();
    let width = |l: &str| l.chars().count();
    let mut out: Vec<String> = vec![];
    for (i, line) in body.iter().enumerate() {
        // The row above was cut where this line's first word would not have fitted: this is its continuation.
        // The first row is only a part of its row when the selection began inside it, so nothing joins to it.
        let (before, first_word) = (lines[i.saturating_sub(1)], line.split_whitespace().next().map_or(0, width));
        let carry = i > 0 && (i > 1 || bars[0].is_some()) && !line.is_empty() && !body[i - 1].is_empty()
            && width(before) + 1 + first_word > cols && width(before) >= cols / 2 && !starts_block(line);
        match out.last_mut() {
            Some(last) if carry => { last.push(' '); last.push_str(line); }
            _ => out.push((*line).to_string()),
        }
    }
    out.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn a_quoted_block_loses_its_bar_and_its_breaks_at_the_terminals_width() {
        let rows = ["  ▎ Evet, butona iki kez basılınca iki kayıt oluşuyordu. Düzelttim, artık kaydederken buton kilitleniyor, aynı",
            "  ▎ giriş tekrar gelirse sistem uyarıyor. Cariyi zaten düzeltmişsiniz. Stokta 5 ürün düşülmemiş (ZB3996-2-38,",
            "  ▎ ZB3996-2-44, VB2155-92-49, VB5011-4-42, VB5011-46), rafta kontrol edin."];
        let cols = rows.iter().map(|r| r.chars().count()).max().unwrap() + 1;
        assert_eq!(tidy_copied(&rows.join("\n"), cols),
            "Evet, butona iki kez basılınca iki kayıt oluşuyordu. Düzelttim, artık kaydederken buton kilitleniyor, aynı giriş tekrar gelirse sistem uyarıyor. \
Cariyi zaten düzeltmişsiniz. Stokta 5 ürün düşülmemiş (ZB3996-2-38, ZB3996-2-44, VB2155-92-49, VB5011-4-42, VB5011-46), rafta kontrol edin.");
    }

    #[::core::prelude::v1::test]
    fn a_quoted_block_keeps_its_paragraphs_and_list_items() {
        let text = "  ▎ Steps:\n  ▎ - one\n  ▎ - two\n  ▎\n  ▎ Done.";
        assert_eq!(tidy_copied(text, 100), "Steps:\n- one\n- two\n\nDone.");
        // The selection began inside the first row: its bar isn't there, and nothing is joined to it.
        assert_eq!(tidy_copied("tion one\n  ▎ two", 10), "tion one\ntwo");
    }

    #[::core::prelude::v1::test]
    fn other_text_is_copied_exactly() {
        for text in ["fn main() {\n    run();\n}", "│ a │ b │\n│ c │ d │", "ls   \n\nfoo  ", "▎ one\ntwo"] {
            assert_eq!(tidy_copied(text, 20), text);
        }
    }

    #[::core::prelude::v1::test]
    fn block_elements_fill_their_cells() {
        assert_eq!(block_rects('█'), Some(vec![(0., 0., 1., 1., 1.)]));
        assert_eq!(block_rects('▐'), Some(vec![(0.5, 0., 1., 1., 1.)]));
        assert_eq!(block_rects('▛').unwrap().len(), 3);
        assert_eq!(block_rects('▘'), Some(vec![(0., 0., 0.5, 0.5, 1.)]));
        assert_eq!(block_rects('▝'), Some(vec![(0.5, 0., 1., 0.5, 1.)]));
        assert!(block_rects('a').is_none());
    }

    fn kb(key: &str, text: Option<&str>, shift: bool, alt: bool, control: bool, mode: TermMode) -> Vec<u8> {
        key_bytes(key, text, shift, alt, control, mode).unwrap_or_else(|| panic!("{key} sent nothing"))
    }

    #[::core::prelude::v1::test]
    fn terminal_modes_and_modifiers_produce_complete_key_sequences() {
        const N: TermMode = TermMode::NONE;
        // Esc: a lone ESC, at once; ⌥Esc is Meta-Esc.
        assert_eq!(kb("escape", None, false, false, false, N), b"\x1b");
        assert_eq!(kb("escape", None, false, true, false, N), b"\x1b\x1b");
        // Arrows: plain, application cursor mode (SS3), and every modifier as CSI 1;m.
        assert_eq!(kb("up", None, false, false, false, N), b"\x1b[A");
        assert_eq!(kb("up", None, false, false, false, TermMode::APP_CURSOR), b"\x1bOA");
        assert_eq!(kb("down", None, true, false, false, N), b"\x1b[1;2B");
        assert_eq!(kb("up", None, false, true, false, N), b"\x1b[1;3A");
        assert_eq!(kb("left", None, false, false, true, N), b"\x1b[1;5D");
        assert_eq!(kb("right", None, true, false, true, TermMode::APP_CURSOR), b"\x1b[1;6C");
        // ⌥← / ⌥→: word moves as ESC b / ESC f.
        assert_eq!(kb("left", None, false, true, false, N), b"\x1bb");
        assert_eq!(kb("right", None, false, true, false, TermMode::APP_CURSOR), b"\x1bf");
        // Home / End / PageUp / PageDown / Insert / Delete.
        assert_eq!(kb("home", None, false, false, false, N), b"\x1b[H");
        assert_eq!(kb("end", None, false, false, false, TermMode::APP_CURSOR), b"\x1bOF");
        assert_eq!(kb("home", None, true, false, false, N), b"\x1b[1;2H");
        assert_eq!(kb("pageup", None, false, false, false, N), b"\x1b[5~");
        assert_eq!(kb("pagedown", None, false, false, true, N), b"\x1b[6;5~");
        assert_eq!(kb("insert", None, false, false, false, N), b"\x1b[2~");
        assert_eq!(kb("delete", None, false, false, false, N), b"\x1b[3~");
        assert_eq!(kb("delete", None, true, false, false, N), b"\x1b[3;2~");
        // F-keys.
        assert_eq!(kb("f1", None, false, false, false, N), b"\x1bOP");
        assert_eq!(kb("f4", None, false, false, true, N), b"\x1b[1;5S");
        assert_eq!(kb("f5", None, false, false, false, N), b"\x1b[15~");
        assert_eq!(kb("f10", None, false, false, false, N), b"\x1b[21~");
        assert_eq!(kb("f12", None, true, true, false, N), b"\x1b[24;4~");
        // Tab, ⇧Tab.
        assert_eq!(kb("tab", Some("\t"), false, false, false, N), b"\t");
        assert_eq!(kb("tab", None, true, false, false, N), b"\x1b[Z");
        // Return; ⇧⏎ and ⌥⏎ are Meta-Return (a new line in Claude Code, Codex).
        assert_eq!(kb("enter", Some("\r"), false, false, false, N), b"\r");
        assert_eq!(kb("enter", None, false, false, false, TermMode::LINE_FEED_NEW_LINE), b"\r\n");
        assert_eq!(kb("enter", None, true, false, false, N), b"\x1b\r");
        assert_eq!(kb("enter", None, false, true, false, N), b"\x1b\r");
        // Backspace: DEL, ⇧⌫ the same, ⌥⌫ Meta-DEL, ⌃⌫ ^H; ⌥⌦ ESC d.
        assert_eq!(kb("backspace", None, false, false, false, N), b"\x7f");
        assert_eq!(kb("backspace", None, true, false, false, N), b"\x7f");
        assert_eq!(kb("backspace", None, false, true, false, N), b"\x1b\x7f");
        assert_eq!(kb("backspace", None, false, false, true, N), b"\x08");
        assert_eq!(kb("delete", None, false, true, false, N), b"\x1bd");
        // ⌃ letters and symbols.
        for (k, b) in [("a", 1u8), ("c", 3), ("d", 4), ("e", 5), ("k", 11), ("l", 12), ("r", 18), ("u", 21), ("w", 23), ("z", 26)] {
            assert_eq!(kb(k, Some(k), false, false, true, N), [b], "ctrl-{k}");
        }
        assert_eq!(kb("c", Some("C"), true, false, true, N), [3]);
        assert_eq!(kb("[", Some("["), false, false, true, N), [0x1b]);
        assert_eq!(kb("\\", None, false, false, true, N), [0x1c]);
        assert_eq!(kb("]", None, false, false, true, N), [0x1d]);
        assert_eq!(kb("/", None, false, false, true, N), [0x1f]);
        assert_eq!(kb("2", None, false, false, true, N), [0]);
        assert_eq!(kb("space", Some(" "), false, false, true, N), [0]);
        assert_eq!(kb("x", Some("x"), false, true, true, N), [0x1b, 0x18]);
        assert!(key_bytes("1", None, false, false, true, N).is_none());
        // Space with modifiers; text keys with ⇧; ⌥ composing (⌥Q on a Turkish keyboard is @) vs Meta.
        assert_eq!(kb("space", Some(" "), false, true, false, N), b"\x1b ");
        assert_eq!(kb("space", Some("\u{a0}"), false, true, false, N), b"\x1b ");
        assert_eq!(kb("1", Some("!"), true, false, false, N), b"!");
        assert_eq!(kb("é", Some("é"), false, false, false, N), "é".as_bytes());
        assert_eq!(kb("q", Some("@"), false, true, false, N), b"@");
        assert_eq!(kb("q", Some("@"), false, true, false, TermMode::DISAMBIGUATE_ESC_CODES), b"@");
        assert_eq!(kb("q", Some("q"), false, true, false, N), b"\x1bq");
    }

    #[::core::prelude::v1::test]
    fn kitty_keyboard_protocol_encodes_esc_and_modified_keys_as_csi_u() {
        let d = TermMode::DISAMBIGUATE_ESC_CODES;
        let all = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC;
        assert_eq!(kb("escape", None, false, false, false, d), b"\x1b[27u");
        assert_eq!(kb("escape", None, true, false, false, d), b"\x1b[27;2u");
        // Unmodified Enter / Tab / Backspace and plain or shifted text stay legacy in disambiguate mode.
        assert_eq!(kb("enter", None, false, false, false, d), b"\r");
        assert_eq!(kb("tab", None, false, false, false, d), b"\t");
        assert_eq!(kb("backspace", None, false, false, false, d), b"\x7f");
        assert_eq!(kb("a", Some("A"), true, false, false, d), b"A");
        // Modified ones are CSI code;mods u.
        assert_eq!(kb("enter", None, true, false, false, d), b"\x1b[13;2u");
        assert_eq!(kb("enter", None, false, true, false, d), b"\x1b[13;3u");
        assert_eq!(kb("tab", None, true, false, false, d), b"\x1b[9;2u");
        assert_eq!(kb("backspace", None, false, true, false, d), b"\x1b[127;3u");
        assert_eq!(kb("c", Some("c"), false, false, true, d), b"\x1b[99;5u");
        assert_eq!(kb("space", Some(" "), false, false, true, d), b"\x1b[32;5u");
        assert_eq!(kb("delete", None, false, true, false, d), b"\x1b[3;3~");
        assert_eq!(kb("left", None, false, true, false, d), b"\x1b[1;3D");
        // Report all keys: everything, text included, as CSI u.
        assert_eq!(kb("enter", None, false, false, false, all), b"\x1b[13u");
        assert_eq!(kb("a", Some("a"), false, false, false, all), b"\x1b[97u");
        assert_eq!(kb("a", Some("A"), true, false, false, all), b"\x1b[97;2u");
    }

    #[::core::prelude::v1::test]
    fn dropped_paths_are_typed_plain_or_escaped() {
        assert_eq!(path_arg("/tmp/parcel-clipboard-images/paste-1.png"), "/tmp/parcel-clipboard-images/paste-1.png");
        if !cfg!(windows) { assert_eq!(path_arg("/Users/me/Desktop/Screen Shot (2).png"), "/Users/me/Desktop/Screen\\ Shot\\ \\(2\\).png"); }
    }

    #[::core::prelude::v1::test]
    fn paste_preserves_lines_without_allowing_escape_sequence_injection() {
        assert_eq!(paste_bytes("one\r\ntwo\rthree", false), b"one\rtwo\rthree");
        assert_eq!(paste_bytes("one\r\ntwo\x1b[201~\0", true), b"\x1b[200~one\ntwo[201~\x1b[201~");
        assert_eq!(paste_bytes("日本語\tdata", true), "\x1b[200~日本語\tdata\x1b[201~".as_bytes());
    }

    #[::core::prelude::v1::test]
    fn wakeup_flood_is_coalesced_without_dropping_protocol_replies() {
        let (tx, mut rx) = futures::channel::mpsc::unbounded();
        let pending = Arc::new(AtomicBool::new(false));
        let listener = Listener { tx, wake_pending: pending.clone() };
        for _ in 0..10_000 { listener.send_event(TermEvent::Wakeup); }
        listener.send_event(TermEvent::PtyWrite("reply".into()));
        assert!(matches!(rx.try_recv().unwrap(), TermEvent::Wakeup));
        assert!(matches!(rx.try_recv().unwrap(), TermEvent::PtyWrite(s) if s == "reply"));
        assert!(rx.try_recv().is_err());
        pending.store(false, Ordering::Release); listener.send_event(TermEvent::Wakeup);
        assert!(matches!(rx.try_recv().unwrap(), TermEvent::Wakeup));
    }

    #[::core::prelude::v1::test]
    fn mouse_coordinates_and_modifiers_respect_sgr_and_legacy_limits() {
        assert_eq!(mouse_bytes(0, 9, 4, false, false, false, false, true).unwrap(), b"\x1b[<0;10;5M");
        assert_eq!(mouse_bytes(0, 9, 4, true, false, false, true, true).unwrap(), b"\x1b[<16;10;5m");
        assert!(mouse_bytes(0, 400, 4, false, false, false, false, false).is_none());
        assert_eq!(mouse_bytes(0, 0, 0, true, false, false, false, false).unwrap(), [27, b'[', b'M', 35, 33, 33]);
    }

    #[cfg(unix)]
    #[::core::prelude::v1::test]
    fn dropping_an_unattached_terminal_shuts_down_its_child() {
        let spawned = TerminalView::spawn(std::path::Path::new("/tmp"), "/bin/sh", Some("/bin/sleep 60")).unwrap();
        let pid = spawned.pty.as_ref().and_then(|p| p.lifetime._process_id).unwrap().to_string();
        drop(spawned);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(3);
        loop {
            let alive = std::process::Command::new("/bin/kill").args(["-0", &pid]).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null()).status().is_ok_and(|s| s.success());
            if !alive { break; }
            if std::time::Instant::now() > deadline {
                let _ = std::process::Command::new("/bin/kill").args(["-TERM", &pid]).status();
                panic!("Terminal child was left running after its view was dropped");
            }
            std::thread::sleep(std::time::Duration::from_millis(25));
        }
    }
}
