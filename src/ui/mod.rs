//! Main window state and behavior. Rendering lives in `view.rs`; dialogs in `dialogs.rs`.
mod dialogs;
mod welcome;
mod usage_view;
mod goals;
mod cleanup_view;
mod notes_view;
mod review;
mod reorder;
mod graph;
mod graph_view;
mod notifications;
mod diffview;
mod document;
mod closing;
mod recovery;
mod metrics;
mod git_actions;
mod github_view;
mod tests_view;
mod change_list;
mod cli_icons;
mod form;
mod importer;
mod icon_theme;
mod icons;
mod search;
mod settings;
mod import_view;
mod chat_view;
mod companion_view;
mod terminal;
mod theme;
mod view;
mod preview;
mod file_hover;
mod file_ops;
pub mod servers;

use crate::config::{self, Connection};
use crate::git::{self, Change, Commit};
use crate::local::{self, LocalEntry};
use crate::remote::{self, ConnectError, Credentials, Entry, Session};
use crate::store::{Settings, State};
use crate::transfer::{self, Direction, Plan};
use gpui::*;
use gpui_component::{
    Root, TitleBar,
    input::{EditorState, InputEvent},
    theme::{Theme, ThemeMode},
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use terminal::TerminalView;

actions!(parcel, [EditorLarger, EditorSmaller, EditorResetSize, GoToFolder, ToggleLeft, ToggleRight, ToggleTerminal, Search, OpenSettings, OpenFolder, SaveFile, CloseTab, CloseOverlay, Quit, About, CheckForUpdates, NewConnection, ImportConnections, NewTerminal, HideApp, HideOthers, ShowAll, Minimize, Zoom, NextActiveProject, PreviousActiveProject, NextWaiting, OpenGoals, QuickNote, ReopenClosedTab, NewWindow, OpenDisk, ToggleDeckGrid, ToggleChat, NextTab, PreviousTab, Tab1, Tab2, Tab3, Tab4, Tab5, Tab6, Tab7, Tab8, Tab9]);

/// Ends the process once state is on disk. AppKit's own teardown on macOS 26 can abort while
/// removing its Touch Bar observers from already-closed windows, so it is skipped.
pub fn quit_app(cx: &mut App) {
    let _ = cx;
    // A test run's processes are not left behind at work.
    crate::testrun::kill_all();
    // The Mac may sleep again (a no-op unless Keep awake is holding it).
    crate::awake::release_on_quit();
    std::process::exit(0);
}

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("secondary-b", ToggleLeft, None),
        KeyBinding::new("secondary-alt-b", ToggleRight, None),
        KeyBinding::new("ctrl-`", ToggleTerminal, None),
        KeyBinding::new("secondary-k", Search, None),
        KeyBinding::new("secondary-p", Search, None),
        KeyBinding::new("secondary-,", OpenSettings, None),
        KeyBinding::new("secondary-o", OpenFolder, None),
        KeyBinding::new("secondary-s", SaveFile, None),
        KeyBinding::new("secondary-w", CloseTab, None),
        KeyBinding::new("secondary-shift-t", ReopenClosedTab, None),
        KeyBinding::new("escape", CloseOverlay, Some("Workspace")),
        KeyBinding::new("secondary-q", Quit, None),
        KeyBinding::new("secondary-h", HideApp, None),
        KeyBinding::new("secondary-alt-h", HideOthers, None),
        KeyBinding::new("secondary-m", Minimize, None),
        KeyBinding::new("secondary-n", NewConnection, None),
        KeyBinding::new("secondary-t", NewTerminal, None),
        KeyBinding::new("secondary-shift-g", GoToFolder, None),
        KeyBinding::new("secondary-=", EditorLarger, Some("Workspace")),
        KeyBinding::new("secondary-+", EditorLarger, Some("Workspace")),
        KeyBinding::new("secondary--", EditorSmaller, Some("Workspace")),
        KeyBinding::new("secondary-0", EditorResetSize, Some("Workspace")),
        KeyBinding::new("secondary-alt-down", NextActiveProject, None),
        KeyBinding::new("secondary-alt-up", PreviousActiveProject, None),
        KeyBinding::new("secondary-alt-enter", NextWaiting, None),
        // Tabs the way browsers and Terminal.app switch them: ⇧⌘] / ⇧⌘[, ⌥⌘→ / ⌥⌘←, and ⌘1…⌘9 (9 is the last).
        // ⌃Tab / ⌃⇧Tab and ⌥Tab / ⌥⇧Tab do the same for tabs and for projects with agents; they are taken at the
        // window (see `capture_key_down` in view.rs) rather than bound here, so the menu bar never lists a Tab
        // key equivalent, which AppKit handles unreliably. Plain Tab and ⇧Tab stay with the terminal (Claude Code
        // cycles its modes with ⇧Tab).
        KeyBinding::new("secondary-shift-]", NextTab, None),
        // ⇧⌘J: an agent tab as chat or as its terminal.
        KeyBinding::new("secondary-shift-j", ToggleChat, None),
        KeyBinding::new("secondary-shift-[", PreviousTab, None),
        KeyBinding::new("secondary-alt-right", NextTab, None),
        KeyBinding::new("secondary-alt-left", PreviousTab, None),
        KeyBinding::new("secondary-1", Tab1, None), KeyBinding::new("secondary-2", Tab2, None), KeyBinding::new("secondary-3", Tab3, None),
        KeyBinding::new("secondary-4", Tab4, None), KeyBinding::new("secondary-5", Tab5, None), KeyBinding::new("secondary-6", Tab6, None),
        KeyBinding::new("secondary-7", Tab7, None), KeyBinding::new("secondary-8", Tab8, None), KeyBinding::new("secondary-9", Tab9, None),
        // ⇧⌘G is Go to folder; Goals takes ⌥⌘G (Ctrl+Alt+G on Windows and Linux).
        KeyBinding::new("secondary-alt-g", OpenGoals, None),
        KeyBinding::new("secondary-alt-d", OpenDisk, None),
        // ⌥⌘O: every project with agents as cards in a grid, in place of the center card.
        KeyBinding::new("secondary-alt-o", ToggleDeckGrid, None),
        KeyBinding::new("secondary-shift-n", QuickNote, None),
        KeyBinding::new("secondary-alt-n", NewWindow, None),
    ]);
}

/// The macOS menu bar (and the app menu on other platforms).
pub fn set_menus(cx: &mut App) {
    use gpui_component::input::{Copy, Cut, Paste, Redo, SelectAll, Undo};
    // Closing the last window quits, the same way.
    cx.on_window_closed(|cx, _| if cx.windows().is_empty() { quit_app(cx) }).detach();
    cx.on_action(|_: &HideApp, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.set_menus([
        Menu { name: "Parcel".into(), disabled: false, items: vec![
            MenuItem::action("About Parcel", About),
            MenuItem::action("Check for Updates…", CheckForUpdates),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::action("Hide Parcel", HideApp),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit Parcel", Quit),
        ] },
        Menu { name: "File".into(), disabled: false, items: vec![
            MenuItem::action("New Window", NewWindow),
            MenuItem::action("New Connection…", NewConnection),
            MenuItem::action("New Terminal", NewTerminal),
            MenuItem::action("Open Folder…", OpenFolder),
            MenuItem::action("Import Connections…", ImportConnections),
            MenuItem::separator(),
            MenuItem::action("Save", SaveFile),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Reopen Closed Tab", ReopenClosedTab),
        ] },
        Menu { name: "Edit".into(), disabled: false, items: vec![
            MenuItem::os_action("Undo", Undo, OsAction::Undo),
            MenuItem::os_action("Redo", Redo, OsAction::Redo),
            MenuItem::separator(),
            MenuItem::os_action("Cut", Cut, OsAction::Cut),
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::os_action("Select All", SelectAll, OsAction::SelectAll),
        ] },
        Menu { name: "View".into(), disabled: false, items: vec![
            MenuItem::action("Search…", Search),
            MenuItem::action("Goals", OpenGoals),
            MenuItem::action("Disk Cleanup…", OpenDisk),
            MenuItem::action("Add a Note…", QuickNote),
            MenuItem::separator(),
            MenuItem::action("Toggle Sidebar", ToggleLeft),
            MenuItem::action("Toggle Right Panel", ToggleRight),
            MenuItem::action("Toggle Terminal", ToggleTerminal),
            MenuItem::separator(),
            MenuItem::action("Next Tab", NextTab),
            MenuItem::action("Previous Tab", PreviousTab),
            MenuItem::action("Next Project with Agents", NextActiveProject),
            MenuItem::action("Previous Project with Agents", PreviousActiveProject),
            MenuItem::action("Next Session Waiting for You", NextWaiting),
            MenuItem::action("All Agents", ToggleDeckGrid),
            MenuItem::action("Chat or Terminal", ToggleChat),
        ] },
        Menu { name: "Window".into(), disabled: false, items: vec![
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
        ] },
    ]);
}

/// How a project is pictured when it has no icon of its own: a picture, or a letter on a hue.
#[derive(Clone, Debug, PartialEq)]
pub enum Avatar { #[allow(dead_code)] Image(PathBuf), Badge { text: String, hue: f32 } }

/// A project folder shown in the sidebar.
#[derive(Clone)]
pub struct Project {
    pub key: String,
    pub name: String,
    pub avatar: Avatar,
    /// Worktree in use (the main folder unless another was chosen).
    pub root: PathBuf,
    pub worktree: String,
    pub branch: Option<String>,
    pub connections: Vec<Connection>,
    pub error: Option<String>,
    /// Logo of what the project is built with (Laravel, Next.js, Cargo…), shown instead of the letter badge.
    pub logo: Option<PathBuf>,
    /// The project's own icon (favicon, app icon), shown before the stack logo.
    pub app_icon: Option<PathBuf>,
    /// The repository's worktrees when there is more than one (the main one first); `root` is the one in use.
    pub worktrees: Vec<git::Worktree>,
    /// A new worktree can be made: the folder is a git repository.
    pub can_worktree: bool,
}

/// A project of any workspace, without its connections or logos: enough to tell which project a tab or an
/// agent belongs to, and to switch to it, whichever workspace is shown.
#[derive(Clone)]
pub(crate) struct KnownProject {
    pub key: String,
    pub name: String,
    pub avatar: Avatar,
    pub root: PathBuf,
    /// Its other worktrees (and the main folder when a worktree is in use), matched like `root`.
    pub worktrees: Vec<PathBuf>,
    pub branch: Option<String>,
    /// The workspace as `ws_choice` names it, to pass to `choose_workspace`.
    pub ws: Option<String>,
    /// The workspace's own id ("local:<id>", or empty for loose folders), for comparing.
    pub ws_id: String,
    pub ws_name: String,
}

#[derive(Clone, PartialEq)]
pub enum Status { Connecting, Connected, Failed(String), /** Reopened from the last session, not connected until asked. */ Idle }

pub struct RemoteTab {
    pub conn: Connection,
    /// Local folder used for transfers (the project of a project connection, else the project selected when opened).
    pub project_root: Option<PathBuf>,
    pub status: Status,
    connect_generation: u64,
    list_generation: u64,
    search_generation: u64,
    pub session: Option<Session>,
    pub creds: Credentials,
    pub cwd: String,
    pub entries: Vec<Entry>,
    pub selected: HashSet<String>,
    pub anchor: Option<usize>,
    pub loading: bool,
    pub list_error: Option<String>,
    /// Sort column (0 name, 1 size, 2 modified) and direction.
    pub sort: (u8, bool),
    pub filter: Option<Entity<gpui_component::input::InputState>>,
    pub filter_open: bool,
    /// Server-side search: query and results (None = showing the folder).
    pub search: Option<(String, Option<Vec<Entry>>)>,
}

pub enum FileOrigin { Local(PathBuf), Remote { tab: u64, path: String } }

pub struct FileTab { pub origin: FileOrigin, pub title: String, pub editor: Entity<EditorState>, pub save: document::SaveState, pub rich: bool }

/// The file a page's picture is: `assets/banner.png` stands next to the page. `None` for an address elsewhere.
fn picture_beside(folder: &Path, src: &str) -> Option<PathBuf> {
    let name = src.split(['?', '#']).next().unwrap_or_default();
    // A scheme (`https:`), not a Windows drive.
    if name.is_empty() || src.starts_with("//") || src.split_once(':').is_some_and(|(s, _)| s.len() > 1 && s.chars().all(|c| c.is_ascii_alphanumeric())) { return None; }
    Some(folder.join(crate::percent_decode(name)))
}

pub(crate) fn page_picture(folder: &Path, src: &gpui::SharedUri) -> gpui::ImageSource {
    match picture_beside(folder, src.as_ref()) { Some(path) => path.into(), None => src.clone().into() }
}

/// Files with a rendered view (Markdown, HTML) next to their source.
pub(crate) fn has_rich_view(name: &str) -> Option<&'static str> {
    match name.rsplit('.').next().map(|e| e.to_lowercase()).as_deref() { Some("md" | "markdown" | "mdx") => Some("markdown"), Some("html" | "htm") => Some("html"), _ => None }
}

#[derive(Clone, Copy)]
enum CloseIntent { Tab(u64), Quit, Update, /** A secondary window closing: its tabs go, the app stays. */ Window }

pub enum TabKind { Remote(RemoteTab), File(FileTab), Deploy(crate::deploy::Target), Terminal { view: Entity<TerminalView>, title: String, agent: Option<String> }, Diff { path: PathBuf, title: String, text: String }, Changes(Box<diffview::ChangesTab>), Preview(PreviewTab), Home { root: PathBuf, name: String }, /** Every project's goal, across the workspace. */ Goals, /** A project's Commit Graph. */ Graph(Box<graph_view::GraphTab>), /** Disk space and what developer tools left behind. */ Disk(Entity<cleanup_view::DiskView>) }

/// A file the editor can't show (images, PDFs, archives…). Pictures are drawn as they are; anything else is loaded
/// into `loaded` (a Quick Look thumbnail, the start of its text, or a card saying what it is) until then nothing is drawn.
pub struct PreviewTab { pub path: PathBuf, pub title: String, pub source: String, pub size: u64, pub remote: Option<u64>, pub loaded: Option<preview::Loaded> }

pub struct Tab { pub id: u64, pub kind: TabKind }

impl Tab {
    pub fn title(&self) -> String { match &self.kind { TabKind::Remote(r) => r.conn.name.clone(), TabKind::File(f) => f.title.clone(), TabKind::Deploy(t) => t.name.clone(), TabKind::Terminal { title, .. } => title.clone(), TabKind::Diff { title, .. } => title.clone(), TabKind::Changes(c) if c.commit.is_some() => c.commit.as_ref().map(|c| c.1.clone()).unwrap_or_default(), TabKind::Changes(c) => match c.scope { 1 => "Staged".into(), 2 => "Uncommitted".into(), 3 => "Committed".into(), _ => "Changes".into() }, TabKind::Preview(v) => v.title.clone(), TabKind::Home { name, .. } => name.clone(), TabKind::Goals => "Goals".into(), TabKind::Graph(_) => "Commit Graph".into(), TabKind::Disk(_) => "Disk".into() } }
}

#[derive(Clone)]
pub enum UpdateStatus { Idle, Checking, UpToDate, Available(crate::update::Release), Downloading(crate::update::Release, f32), Ready(crate::update::Release, PathBuf), Failed(String) }

/// Files a server doesn't have yet: changed since its last full upload and not uploaded one by one since.
#[derive(Clone, Default)]
pub struct PendingUpload { pub files: Vec<PathBuf>, pub deleted: usize }

/// Key of a server's upload mark for a project.
pub(crate) fn upload_key(conn: &Connection, root: &Path) -> String { format!("{}|{}", conn.id, root.display()) }

fn file_stamp(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    let secs = m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs();
    Some((secs, m.len()))
}

/// What a server is missing of a project, from its mark: files changed since the marked commit plus the
/// uncommitted ones, inside the connection's local folder, minus files uploaded one by one and unchanged since.
fn pending_for(root: &Path, conn: &Connection, mark: &crate::store::UploadMark, uncommitted: &[git::Change]) -> PendingUpload {
    let Ok(local) = transfer::local_root(root, conn) else { return PendingUpload::default() };
    let mut seen = HashSet::new();
    let mut out = PendingUpload::default();
    let changed = git::changed_since(root, &mark.commit).into_iter().chain(uncommitted.iter().map(|c| (c.path.clone(), c.status)));
    for (rel, status) in changed {
        if !seen.insert(rel.clone()) { continue; }
        let abs = root.join(&rel);
        if !abs.starts_with(&local) { continue; }
        if status == 'D' || !abs.exists() { out.deleted += 1; continue; }
        if abs.is_dir() { continue; }
        if mark.files.get(&rel).is_some_and(|stamp| Some(*stamp) == file_stamp(&abs)) { continue; }
        out.files.push(abs);
    }
    out
}

pub struct Transfer {
    pub id: u64, pub tab: u64, pub direction: Direction, pub connection: String,
    pub total: usize, pub done: usize, pub failed: Vec<(String, String)>, pub running: bool,
    pub control: std::sync::Arc<transfer::Control>, pub bytes_total: u64,
    pub speed: f64, pub active_file: String, last_bytes: u64, last_tick: std::time::Instant,
    remaining: Vec<transfer::Item>, plan: Plan,
}

#[derive(Clone, Copy, PartialEq)]
pub enum RightTab { Files, Changes, History, Tests }

#[derive(Clone, Copy, PartialEq)]
pub enum Drag { Left, Right, Bottom }

impl Drag { fn index(self) -> usize { self as usize } }

pub struct Workspace {
    left_panel: Option<Entity<view::Panel>>,
    restarting: bool,
    /// Commands started from deploy/build buttons, by (folder, command), until they exit.
    running_cmds: HashMap<(PathBuf, String), WeakEntity<TerminalView>>,
    refresh_spin_until: Option<std::time::Instant>,
    right_panel: Option<Entity<view::Panel>>,
    ticker: Entity<view::Ticker>,
    window: AnyWindowHandle,
    /// A window opened with New Window. It shares the data folder but never writes state.json or the session:
    /// those are the main window's, so two windows can't overwrite each other's settings.
    pub(crate) secondary: bool,
    pub(crate) focus: FocusHandle,
    /// The Commit Graph's list, for its arrow keys.
    pub(crate) graph_focus: FocusHandle,
    state: State,
    /// Workspace shown in the sidebar ("local:<id>"); None is the loose folders.
    ws_choice: Option<String>,
    /// The import picker: what the apps on this machine offer (None until read), whether it is being read,
    /// the folders ticked ("<source>|<path>") and the sources opened to their folders.
    pub(crate) import_sources: Option<Vec<crate::ws_import::Source>>,
    pub(crate) import_reading: bool,
    pub(crate) import_picked: HashSet<String>,
    pub(crate) import_expanded: HashSet<String>,
    /// Setup's Projects step shows the picker.
    pub(crate) import_open: bool,
    /// A sync of imported workspaces is being read.
    pub(crate) importing_workspaces: bool,
    /// Agent tabs shown as chat (by tab id). Each chat follows its log itself and goes when its tab closes.
    pub(crate) chat_tabs: HashMap<u64, Entity<chat_view::ChatView>>,
    /// Terminal tabs the user named: the agent's own session title doesn't replace their name.
    pub(crate) renamed_tabs: HashSet<u64>,
    /// The phone companion: the channel to its link (None while off), whether the relay is reached, the agent
    /// the phone watches, and what it was last sent (to send only changes).
    pub(crate) companion_tx: Option<futures::channel::mpsc::UnboundedSender<crate::companion::Up>>,
    pub(crate) companion_online: bool,
    /// Why the last connection attempt failed (shown in Settings › Phone), empty when none did.
    pub(crate) companion_error: String,
    pub(crate) companion_watch: Option<String>,
    pub(crate) companion_last: (Option<crate::companion::State>, Vec<String>),
    /// Project roots whose icon the phone already has: icons travel once, not with every state.
    pub(crate) companion_icons_sent: HashSet<String>,
    /// Project icons as the phone gets them (64 px PNG, base64), by file; None when the file gave none.
    pub(crate) companion_icons: HashMap<PathBuf, Option<String>>,
    pub(crate) companion_icon_jobs: std::cell::RefCell<HashSet<PathBuf>>,
    /// The watched agent's conversation as last sent, and its log's time, so it is read again only on change.
    pub(crate) companion_chat: (Option<std::time::SystemTime>, Vec<crate::transcript::ChatMsg>),
    /// The phone was told there is no conversation for the watched agent (so it stops waiting for one).
    pub(crate) companion_chat_told: bool,
    /// How many turns of the watched conversation the phone gets; it asks for more with Earlier.
    pub(crate) companion_chat_max: usize,
    /// Each project's worktrees folder and every worktree's HEAD, as last seen: a worktree added or removed,
    /// or a branch switched in any of them, from outside (a terminal, an agent) rebuilds the sidebar within seconds.
    wt_stamps: HashMap<PathBuf, Vec<Option<std::time::SystemTime>>>,
    /// A sidebar rebuild noticed while another was under way: done when that one ends.
    wt_pending: bool,
    /// The current project's git state as last seen (HEAD, its reflog, the index, fetch and remote refs): a
    /// switch, commit, stage, fetch or push made outside Parcel refreshes the panels within seconds.
    head_stamp: Option<(PathBuf, Vec<Option<std::time::SystemTime>>)>,
    /// The current project's folder, watched for file changes (an agent editing outside Parcel's terminals):
    /// Changes and the open folders follow within a second.
    fs_watch: Option<(PathBuf, notify::RecommendedWatcher)>,
    /// The pairing QR shows in Settings › Phone.
    pub(crate) companion_qr: bool,
    /// The agents' accounts as aisw reports them (empty without aisw), a switch under way, and the list open
    /// in the usage popover.
    pub(crate) accounts: Vec<crate::accounts::ToolAccounts>,
    pub(crate) account_switching: bool,
    /// The account being switched to (tool, profile), whose row shows the spinner.
    pub(crate) account_switch_to: Option<(String, String)>,
    /// The one asked for meanwhile, how many switches have started or ended (a reading from before one is stale),
    /// the accounts chosen by hand per tool, and when each tool was last moved by itself.
    pub(crate) account_next: Option<(String, String)>,
    pub(crate) account_switches: u64,
    pub(crate) account_chosen: HashMap<String, String>,
    pub(crate) account_moved: HashMap<String, std::time::Instant>,
    /// Terminals (by id) whose agent starts again in its conversation when its turn ends: it was at work when its
    /// account was switched (see `restart_after_switch`).
    pub(crate) restart_after_turn: HashSet<String>,
    pub(crate) account_pick: bool,
    ws_menu: bool,
    projects_collapsed: bool,
    /// The system folder picker has been asked for and hasn't come back yet: the button that asked spins.
    folder_prompt: bool,
    sort_menu: bool,
    filter_menu: bool,
    /// Where the Projects heading's sort and filter buttons are, for their menus.
    pub(crate) sort_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    icon_menu: bool,
    pub(crate) search: Option<Entity<search::SearchView>>,
    pub(crate) project_picker: Option<(Entity<search::ProjectPicker>, Pixels)>,
    pub(crate) picker_pinned: bool,
    pub(crate) picker_hovered: bool,
    project_menu: Option<(String, Pixels)>,
    global_menu: Option<(usize, Pixels)>,
    projects: Vec<Project>,
    manual: Vec<PathBuf>,
    pub(crate) expanded: HashSet<String>,
    selected: Option<String>,
    globals: Vec<Connection>,
    globals_error: Option<String>,
    globals_open: bool,
    tabs: Vec<Tab>,
    active_tab: Option<u64>,
    /// The tab last in front for each project, so coming back to a project returns to it.
    last_tab: HashMap<String, u64>,
    /// Every project loaded so far, by key, with the rebuild that loaded it: a workspace shown again lists
    /// at once from here while it is read again in the background, and the project in front stays known
    /// while another workspace is shown.
    project_cache: HashMap<String, (u64, Project)>,
    /// When each workspace (by `order_key`) was last read in full; switching back soon after doesn't read again.
    ws_fresh: HashMap<String, std::time::Instant>,
    /// The sidebar's scroll in each workspace, so coming back finds the list where it was left.
    ws_scroll: HashMap<String, Point<Pixels>>,
    tab_scroll: ScrollHandle,
    reveal_tab: std::cell::Cell<bool>,
    /// The sidebar's scroll, and where its project and worktree rows were last drawn ("project:<key>",
    /// "wt:<path>"), so an opened session's row can be brought into view: the row to reveal and how many
    /// frames to keep trying (the row may not be drawn yet).
    pub(crate) sidebar_scroll: ScrollHandle,
    pub(crate) sidebar_rows: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>,
    pub(crate) reveal_sidebar: std::cell::Cell<Option<(String, u8)>>,
    /// When each tab last came to the front (ms since the epoch), and the tab seen in front last frame: lists
    /// of sessions and projects put the most recently used first.
    pub(crate) tab_used: HashMap<u64, u128>,
    /// When a prompt was last typed in an agent tab (ms): from its hooks, and for tabs brought back at launch
    /// from the conversation's log. "Used" for the activity list, beside being brought to the front.
    pub(crate) tab_talk: HashMap<u64, u128>,
    /// Second opinions under way or done (see `review`).
    pub(crate) reviews: Vec<review::Review>,
    /// Terminals whose agent has finished a turn since it started: they can be reviewed.
    pub(crate) turned: HashSet<String>,
    /// The Second opinion list: the agent's tab it was opened on, and where.
    pub(crate) review_menu: Option<(u64, Point<Pixels>)>,
    /// Rounds of looking for the conversations of agents that never say which one they are in (see `find_agent_sessions`).
    session_rounds: u32,
    /// Folders dragged from Finder over the sidebar: dropped, they become projects.
    pub(crate) sidebar_drop: Option<Vec<PathBuf>>,
    /// The Files tab's list scroll, and a file or folder to bring into view there once its row is drawn.
    pub(crate) files_scroll: UniformListScrollHandle,
    /// A row asked for (Go to File / Folder) and when it was first found: the list keeps scrolling to it for a
    /// moment, while the panel and the tree above it settle.
    pub(crate) files_reveal: std::cell::RefCell<Option<(PathBuf, Option<std::time::Instant>)>>,
    /// The row last revealed or clicked in the Files tab, shown selected.
    pub(crate) files_selected: Option<PathBuf>,
    /// What Copy or Cut in the Files tab holds for Paste, and whether it was cut.
    pub(crate) files_clip: Option<(Vec<PathBuf>, bool)>,
    /// What a drag over the Files tab would do if let go now.
    pub(crate) files_drag: file_ops::FilesDrag,
    pub(crate) front_seen: Option<u64>,
    /// Tabs of the last session are being brought back: nothing counts as used.
    restoring: bool,
    next_id: u64,
    right_tab: RightTab,
    /// Each folder's test command (found in the background; None: nothing to run), results and the CI as last read,
    /// the rows opened in the Tests tab. See `tests_view`.
    test_plans: HashMap<PathBuf, Option<crate::testrun::Plan>>,
    tests: HashMap<PathBuf, tests_view::TestState>,
    tests_ci: HashMap<PathBuf, tests_view::CiState>,
    tests_open: HashSet<String>,
    tree: HashMap<PathBuf, Vec<LocalEntry>>,
    tree_open: HashSet<PathBuf>,
    picked: HashSet<PathBuf>,
    changes: Vec<Change>,
    pub(super) git_status: Option<git::RepoStatus>,
    pub(super) git_busy: bool,
    commits: Vec<Commit>,
    commit_open: Option<String>,
    commit_files: Vec<Change>,
    commit_message: String,
    /// Hashes not on the upstream branch; None when the branch has no upstream.
    unpushed: Option<HashSet<String>>,
    /// What GitHub says about each project (read with `gh`), when it was last read, and reads under way.
    pub(crate) github: HashMap<PathBuf, crate::github::Snapshot>,
    github_at: HashMap<PathBuf, std::time::Instant>,
    github_loading: HashSet<PathBuf>,
    /// Local branches against their upstreams, for the branch menu.
    pub(crate) branch_track: HashMap<String, git::Track>,
    /// History's range: 0 today (the default at launch), 1 the last 7 days, 2 everything loaded.
    pub(crate) history_range: usize,
    /// Pages of 40 commits opened with "Show more" in History's All view, so a long history doesn't cost a long frame.
    pub(crate) history_more: usize,
    /// Upstream commits already seen per project and upstream ("root|origin/main"), so only newly fetched
    /// ones are announced.
    incoming_seen: HashMap<String, HashSet<String>>,
    /// Commits on the upstream branch not pulled yet, as of the last fetch.
    incoming: Vec<Commit>,
    /// Files dragged from another app over a server's file list (its tab id): uploaded on release. See
    /// `render_remote`: gpui's own drop misses drags that follow typing.
    remote_drop: Option<(u64, Vec<PathBuf>)>,
    project_refreshes: usize,
    projects_generation: u64,
    git_generation: u64,
    git_scan_active: bool,
    git_scan_pending: bool,
    tree_generation: u64,
    tree_loading: HashSet<PathBuf>,
    select_after_rebuild: Option<PathBuf>,
    /// Every workspace's projects, current workspace first (see `rebuild_known`).
    pub(crate) known: Vec<KnownProject>,
    /// `known_of` by folder: which project a folder belongs to, worked out once per folder until the projects
    /// change (it compares the folder with every project and worktree, and lists ask it every frame).
    known_cache: std::cell::RefCell<HashMap<PathBuf, Option<usize>>>,
    /// The project each tab was last found in: a tab whose folder stops being any project's (its worktree was
    /// deleted, its shell went elsewhere) stays in that project's row instead of showing in every project.
    tab_homes: std::cell::RefCell<HashMap<u64, String>>,
    /// `activities` as worked out last, and when: the title bar, sidebar rows, deck and popover all ask for it
    /// while one frame is drawn. Dropped at the start of each frame (see `render`).
    pub(crate) acts_cache: std::cell::RefCell<Option<(std::time::Instant, Vec<Activity>)>>,
    /// A project (and tab) of another workspace to bring to the front once that workspace's projects are loaded.
    pending_select: Option<(String, Option<u64>)>,
    transfers: Vec<Transfer>,
    drag: Option<Drag>,
    handle_hover: Option<(Drag, Point<Pixels>)>,
    handle_bounds: [std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>; 3],
    left_peek: bool,
    right_peek: bool,
    /// The pointer is over a peeking card (left, right). The card occludes its hover zone, so both count.
    pub(crate) peek_card: [bool; 2],
    /// The drag in progress resizes a peeking sidebar (see `peek_w`).
    pub(crate) drag_peek: bool,
    /// Peek slide per side (left, right): the state last drawn and when it changed.
    pub(crate) peek_anim: [std::cell::Cell<(bool, std::time::Instant)>; 2],
    /// The bottom panel's active terminal (one of `bottom_terms`).
    terminal: Option<Entity<TerminalView>>,
    /// The bottom panel's terminal tabs, in order.
    pub(crate) bottom_terms: Vec<Entity<TerminalView>>,
    terminal_open: bool,
    settings_page: Option<Entity<settings::SettingsPage>>,
    /// System notifications: what is queued, recently sent, and whether the window is in front.
    pub(crate) notes: notifications::Notes,
    /// Deploy targets per project, with the chosen environment applied (see `deploy_env`).
    pub(crate) deploys: HashMap<PathBuf, Vec<crate::deploy::Target>>,
    /// As detected, and when; a scan older than `DEPLOY_TTL` runs again in the background on the next visit.
    deploys_raw: HashMap<PathBuf, (std::time::Instant, Vec<crate::deploy::Target>)>,
    pub(crate) update: UpdateStatus,
    cli_tools: Vec<crate::agents::CliTool>,
    cli_updates: Vec<crate::cliupdate::CliUpdate>,
    /// CLI updates being installed in the background: key -> running (None) or finished (Some(error)).
    pub(crate) cli_running: HashMap<String, Option<Option<String>>>,
    updates_open: bool,
    new_menu: bool,
    /// Where the new-tab menu was opened from, when not the tab bar's + (the terminal pane's split +).
    pub(crate) new_menu_at: Option<Point<Pixels>>,
    pub(crate) view_menu: bool,
    pub(crate) open_in_menu: bool,
    new_menu_more: bool,
    /// Open time and last rendered frame of each popover, for the drop-in animation.
    pub(crate) pops: std::cell::RefCell<HashMap<&'static str, (std::time::Instant, u64)>>,
    frame: std::cell::Cell<u64>,
    /// Set when a press starts on a row's own button, so the row's click handler skips that click.
    pub(crate) row_click_guard: std::cell::Cell<bool>,
    /// A drag with a regular mouse over the project list: where it started, how far it has moved
    /// sideways, and whether it already switched the workspace.
    pub(crate) mouse_swipe: Option<(Point<Pixels>, f32, bool)>,
    /// The pointer drag on the project list went sideways past its first few pixels: it is a swipe.
    mouse_swipe_locked: bool,
    /// Popover opened by a click (stays until an outside click / Esc); hover-opened ones close when the pointer leaves.
    pub(crate) pop_pinned: Option<&'static str>,
    /// Hovered parts of popovers: (popover, "btn" | "pop").
    pop_hover: HashSet<(&'static str, &'static str)>,
    pub(crate) transfers_open: bool,
    /// Activity popover in the title bar: open, and which list (0 running, 1 waiting, 2 open).
    pub(crate) activity_open: bool,
    /// The title bar's ⋯ menu (appearance and window options).
    pub(crate) more_menu: bool,
    /// Agent spend from their local logs (None until the first scan), the usage popover, and its range.
    pub(crate) usage: Option<crate::usage::Usage>,
    pub(crate) usage_open: bool,
    /// When the limits of the saved accounts not in use were last asked for (aisw `--saved`).
    pub(crate) accounts_saved_read: Option<std::time::Instant>,
    pub(crate) usage_range: usize,
    /// Where the spend pill was drawn (the popover opens under it), and the popover's page (0 spend, 1 tabs).
    pub(crate) usage_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    /// Where the title bar's activity pill is, so its list opens under it.
    pub(crate) activity_anchor: std::rc::Rc<std::cell::Cell<Option<Bounds<Pixels>>>>,
    pub(crate) usage_page: u8,
    /// The usage popover's tab (0 spend, 1 limits), the provider its limits show (0 Claude, 1 Codex), and
    /// whether Usage details is open.
    pub(crate) usage_tab: usize,
    pub(crate) usage_provider: u8,
    pub(crate) usage_details: bool,
    /// When what the usage popover shows last changed (its tab, view, provider or page), and that state: its
    /// charts grow in from then. And a refresh under way.
    pub(crate) usage_anim: std::cell::Cell<(u64, std::time::Instant)>,
    pub(crate) usage_refreshing: bool,
    /// The accounts are being read (one read at a time), and the refresh button asked for it (its spinner turns).
    pub(crate) accounts_refreshing: bool,
    pub(crate) accounts_asked: bool,
    /// Asked for while it couldn't be done (true: the saved accounts too), and the logins on disk as last read.
    pub(crate) accounts_again: Option<bool>,
    pub(crate) accounts_stamp: Option<[Option<std::time::SystemTime>; 2]>,
    /// The saved accounts whose details are opened in the limits view ("<tool>|<profile>").
    pub(crate) accounts_open: std::collections::HashSet<String>,
    /// Limits tab view: false the numbers, true the pace chart.
    pub(crate) usage_chart: bool,
    /// Plan limits over time (see `crate::limit_history`), for the pace chart.
    pub(crate) limit_history: crate::limit_history::History,
    /// Project page section: 0 Run, 1 Deploy, 2 Servers.
    pub(crate) home_page: usize,
    /// The activity row under the pointer and the last words of its agent, for the preview beside the list.
    pub(crate) activity_hover: Option<(usize, Option<String>)>,
    /// Where each activity row was last drawn, to place the preview beside it.
    pub(crate) activity_rows: std::rc::Rc<std::cell::RefCell<HashMap<usize, Bounds<Pixels>>>>,
    /// The file row under the pointer, and its card once it has been shown (see `file_hover`).
    pub(crate) file_hover: Option<file_hover::FileHover>,
    /// Counts hovers, so a card's pending load knows it's stale once the pointer has moved on.
    pub(crate) file_hover_seq: u64,
    /// Where each file row was last drawn, keyed by the row's key, so its card can sit beside it.
    pub(crate) file_rows: std::rc::Rc<std::cell::RefCell<HashMap<String, Bounds<Pixels>>>>,
    /// The welcome and setup screen fills the content area.
    pub(crate) welcome_open: bool,
    /// Which start page shows while `welcome_open`: 0 Welcome, 1 Dashboard.
    pub(crate) start_page: usize,
    /// Every project's git state for the Dashboard, read in the background (by folder).
    pub(crate) dash: HashMap<PathBuf, DashProject>,
    pub(crate) dash_loading: bool,
    /// The first-run setup (projects, servers, look, agents): on the first launch and from Settings.
    pub(crate) setup_open: bool,
    /// The tab that was active when it opened: any other tab opening takes its place.
    pub(crate) welcome_over: Option<u64>,
    /// The welcome page's scroll, so "Set up Parcel" can bring the steps to the top.
    pub(crate) welcome_scroll: ScrollHandle,
    pub(crate) activity_tab: u8,
    /// The agents list's last switch: when, and which way its content slides in (+1 from the right).
    pub(crate) activity_slide: Option<(std::time::Instant, f32)>,
    /// Folded folders in the Changes tree, as "scope:dir".
    pub(crate) changes_folded: HashSet<String>,
    changes_outline: std::cell::RefCell<Option<change_list::Cache>>,
    /// Changed files that contain invisible characters, with how many.
    pub(crate) hidden_counts: HashMap<PathBuf, usize>,
    /// Sidebar lists shown in full ("apps:<project>", "wt:<project>"); others stop at a few rows.
    pub(crate) sidebar_more: HashSet<String>,
    /// Room each project name has in the sidebar, measured last frame (for the hover scroll of long names).
    pub(crate) name_room: std::rc::Rc<std::cell::RefCell<HashMap<String, f32>>>,
    /// Project whose sidebar icon is hovered (grows), and the one last left (shrinks back).
    pub(crate) icon_hover: Option<String>,
    pub(crate) icon_unhover: Option<String>,
    /// Files waiting to be uploaded per server of the current project (see `upload_marks`), by upload key.
    pub(crate) pending_uploads: HashMap<String, PendingUpload>,
    /// The "upload what's waiting" in progress: on success the server's mark moves to this commit.
    upload_advance: Option<(String, String, usize)>,
    /// Builds started by an app's Deploy whose output goes to a server once they succeed: (folder, command)
    /// → the connection and its project root.
    upload_after: HashMap<(PathBuf, String), (Connection, PathBuf)>,
    /// Files changed by this branch's commits that the base branch (or the upstream) doesn't have yet.
    pub(crate) committed: Vec<git::CommitGroup>,
    /// Commits the branch it merges into has that this one doesn't (see `git::behind_base`).
    pub(crate) behind_base: usize,
    /// The branch is already in its base here (`git::merged_into`): its worktree can go, GitHub or not.
    pub(crate) branch_merged: bool,
    /// Added / removed lines per changed file: (working tree, staged), by path relative to the project.
    pub(crate) line_stats: (HashMap<String, (u32, u32)>, HashMap<String, (u32, u32)>),
    /// Branch picker in the bottom bar: picking the base branch (true) or switching (false), and its search box.
    pub(crate) branch_menu: Option<(bool, Entity<gpui_component::input::InputState>)>,
    /// When a click outside closed the branch picker: that same click on its button doesn't open it again.
    pub(crate) branch_closed: Option<(bool, std::time::Instant)>,
    /// The bottom bar's branch area: hovered or not and since when (the base branch slides out), the sliding
    /// part's natural width, and where the branch and base pills were drawn (their pickers open above them).
    pub(crate) branch_hover: Option<(bool, std::time::Instant)>,
    pub(crate) base_w: std::rc::Rc<std::cell::Cell<f32>>,
    pub(crate) branch_anchor: [std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>; 2],
    /// The global connection an edit form is open for, so a drag that renumbers connections closes it.
    pub(crate) form_conn: Option<String>,
    /// The "What's new" card: open, and the agents updated this session (key, name, from, to).
    pub(crate) whats_new_open: bool,
    pub(crate) cli_news: Vec<(String, String, String, String)>,
    /// A confirmation open in place (see `dialogs::confirm_here`).
    pub(crate) inline_confirm: Option<InlineConfirm>,
    /// Worktree work under way: project keys while one is created, worktree folders while one is deleted.
    pub(crate) worktree_busy: HashSet<String>,
    /// Worktrees being named from their first task: (a try is running, tries so far). Not saved: a worktree is
    /// only marked named once a name was found.
    naming: HashMap<String, (bool, u8)>,
    /// What a worktree being made is at, by project key ("Creating branch from main"), shown under the project.
    pub(crate) worktree_step: HashMap<String, String>,
    /// The worktree row whose menu is open (right-click): project key, folder, and where it was opened.
    pub(crate) worktree_menu: Option<(String, PathBuf, Pixels)>,
    /// An agent just finished a turn here: the ship card reads "Checking" until Git (and GitHub) are read again
    /// and it knows the next step.
    pub(crate) ship_checking: bool,
    /// What the ship button is doing now, named as the pill shows it ("Merging", "Updating",
    /// "Fixing"…). With `ship_agent`, an agent is doing it: it lasts until that agent's turn ends.
    pub(crate) ship_action: Option<&'static str>,
    pub(crate) ship_agent: bool,
    /// The click that started the next ship step held ⌘ (Ctrl elsewhere): it is routed by the step's ⌘-click
    /// mode (see `store::ActionRoute`).
    pub(crate) agent_cmd: bool,
    /// When that agent step began: one whose turn never reports back stops counting after half an hour.
    pub(crate) ship_agent_at: Option<std::time::Instant>,
    /// When the last check after an agent's turn found nothing to do: the card says "No changes" for a moment.
    pub(crate) ship_quiet: Option<std::time::Instant>,
    /// A drag in progress (see `reorder`).
    pub(crate) reorder_drag: Option<reorder::DragState>,
    /// When the last drag ended: the click and hover that follow a drop don't open anything.
    pub(crate) drag_ended: Option<std::time::Instant>,
    /// History's search box, while open (it takes the Today / Week / All row's place).
    pub(crate) history_search: Option<Entity<gpui_component::input::InputState>>,
    /// The Files tab's search box, while open (it takes the Recent row's place).
    pub(crate) files_search: Option<Entity<gpui_component::input::InputState>>,
    /// Every file of the project the Files search looks through: (project root, (path, lower-case relative
    /// path)), read once per project in the background.
    pub(crate) files_index: Option<(PathBuf, std::rc::Rc<Vec<(PathBuf, String)>>)>,
    pub(crate) files_indexing: bool,
    pub(crate) branch_list: Vec<String>,
    pub(crate) default_branch: Option<String>,
    /// Right panel tabs: where each one sits (x, width in window pixels), and the highlight's slide.
    pub(crate) seg_bounds: std::rc::Rc<std::cell::RefCell<[(f32, f32); 5]>>,
    pub(crate) seg_slide: std::cell::Cell<(RightTab, Option<(std::time::Instant, f32, f32)>)>,
    /// Right panel content slide after a tab change: (tab last drawn, start and direction).
    pub(crate) right_slide: std::cell::Cell<(RightTab, Option<(std::time::Instant, f32)>)>,
    pub(crate) app_update_open: bool,
    pub(crate) notes_kind: String,
    transfers_filter: u8,
    swipe: (f32, bool),
    swipe_right: Swipe,
    /// Sidebar swipe between workspaces: live offset while the fingers move, and the slide-in after a switch.
    swipe_ws: Swipe,
    /// A pointer drag let go past half the way: the switch it asks for, taken on the next frame.
    pub(crate) mouse_swipe_release: Option<i8>,
    ws_slide: Option<(std::time::Instant, f32)>,
    /// Deck strip under the pointer: its project, when it started rising or falling, and whether it is up.
    deck_hover: Option<(String, std::time::Instant, bool)>,
    /// The last switch through the deck: when, and the project that went back into it.
    deck_anim: Option<(std::time::Instant, String)>,
    /// The deck laid out as a grid of cards in place of the center card (⌥⌘O); the strips come back when it closes.
    deck_grid: bool,
    /// A terminal tab was just brought to the front: it takes the keyboard on the next draw, so typing works
    /// without a click after a tab switch, a deck switch or closing the grid.
    focus_terminal: std::cell::Cell<bool>,
    /// The same for an agent tab shown as chat: its composer takes the keyboard on the next draw.
    pub(crate) focus_chat: std::cell::Cell<bool>,
    /// The grid's measured width from the last frame, so its columns go by the room it really has.
    deck_grid_w: std::rc::Rc<std::cell::Cell<f32>>,
    /// Icon and stack logo of deck projects from other workspaces (loaded ones carry their own), found once
    /// in the background; the keys still being looked up, so a card asks only once.
    deck_icons: HashMap<String, (Option<PathBuf>, Option<PathBuf>)>,
    deck_icon_jobs: std::cell::RefCell<HashSet<String>>,
    /// Two-finger vertical swipe over the deck's strips: one card per gesture.
    swipe_deck: Swipe,
    /// Files just sent to a server, for their rows' short outward motion.
    pub(crate) departing: Vec<(PathBuf, std::time::Instant)>,
    /// Each project's goal file as last read (by project key), read on refresh rather than per frame.
    pub(crate) goals: HashMap<String, goals::GoalInfo>,
    goals_generation: u64,
    /// The goal row unfolded on the Goals page (one at a time).
    pub(crate) goal_open: Option<String>,
    /// The "Set goal" box and the project it is for.
    pub(crate) goal_input: Option<(String, Entity<gpui_component::input::InputState>)>,
    /// Each project's to-dos and notes (`.parcel/notes.md`), by project key.
    pub(crate) project_notes: HashMap<String, crate::notes::Notes>,
    notes_generation: u64,
    /// The Notes page's entry box, and whether it adds notes (else to-dos).
    pub(crate) note_input: Entity<gpui_component::input::InputState>,
    pub(crate) note_mode_note: bool,
    /// After switching workspace, show the selected project's page once the list is built.
    home_after_rebuild: bool,
    viewport_h: std::cell::Cell<Pixels>,
    /// Where the transfers pill was drawn, so its popover can center under it.
    pub(crate) transfers_btn: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    viewport_w: std::cell::Cell<Pixels>,
    ship_menu: bool,
    /// Where the ship card's target chooser was drawn, so its menu opens above it.
    pub(crate) ship_anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// Where each content tab was drawn, and the underline's move (from tab, to tab, since): it slides from
    /// the tab that was in front to the new one.
    pub(crate) tab_bounds: std::rc::Rc<std::cell::RefCell<HashMap<u64, Bounds<Pixels>>>>,
    /// The same for the bottom panel's terminal tabs, by their view's entity id (dragging them to reorder).
    pub(crate) bottom_bounds: std::rc::Rc<std::cell::RefCell<HashMap<u64, Bounds<Pixels>>>>,
    pub(crate) tab_line: std::cell::Cell<(Option<u64>, Option<u64>, std::time::Instant)>,
    /// Buttons that ease on hover: hovered or not and since when, by id (see `hover_t`).
    pub(crate) hover_anim: std::cell::RefCell<HashMap<&'static str, (bool, std::time::Instant)>>,
    /// The ship button's colours as last drawn (text, background), which its menu takes on.
    pub(crate) ship_colors: std::cell::Cell<(Hsla, Hsla)>,
    /// Files to upload once the connection in this tab is connected.
    pending_upload: Option<(u64, Vec<PathBuf>)>,
    /// Remote files to download once a connection opens (tab id, remote entries).
    pending_download: Option<(u64, Vec<Entry>)>,
    /// The last session's tabs have been reopened; until then the autosave leaves the saved session alone.
    session_restored: bool,
    pending_close: Option<CloseIntent>,
    /// Tabs still to close after the one in `pending_close` (Close Others / to the Right / All), last first.
    close_queue: Vec<u64>,
    /// Recently closed tabs with their project, newest last, for Reopen Closed Tab (⇧⌘T). At most 30.
    closed_tabs: Vec<(Option<String>, crate::store::SavedTab)>,
    close_discarded: HashMap<u64, u64>,
    close_prompt: bool,
    close_cancelling: bool,
}

impl Workspace {
    pub fn new(initial: Vec<PathBuf>, note: Option<crate::update::LaunchNote>, secondary: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let state = State::load();
        let welcome_again = state.session.welcome;
        // Opened on the version an update installed: its notes show once.
        let whats_new_open = state.whats_new.as_ref().is_some_and(|w| w.version == crate::update::VERSION);
        let connections_folded = state.connections_folded;
        // First launch with nothing to show: the welcome screen instead of an empty window.
        let first_launch = !state.settings.onboarded && state.projects.is_empty() && state.workspaces.iter().all(|w| w.folders.is_empty());
        let mut this = Self {
            left_panel: None,
            restarting: false,
            running_cmds: HashMap::new(),
            refresh_spin_until: None,
            right_panel: None,
            ticker: { icons::prewarm_open_in(); cx.new(|_| view::Ticker) },
            window: window.window_handle(),
            secondary,
            focus: cx.focus_handle(),
            graph_focus: cx.focus_handle(),
            manual: state.projects.clone(),
            state,
            ws_choice: None,
            import_sources: None,
            import_reading: false,
            import_picked: HashSet::new(),
            import_expanded: HashSet::new(),
            import_open: false,
            importing_workspaces: false,
            chat_tabs: HashMap::new(),
            renamed_tabs: HashSet::new(),
            companion_tx: None,
            companion_online: false,
            companion_error: String::new(),
            companion_watch: None,
            companion_last: (None, vec![]),
            companion_icons_sent: HashSet::new(),
            companion_chat: (None, vec![]),
            companion_chat_told: false,
            companion_chat_max: 60,
            wt_stamps: HashMap::new(),
            wt_pending: false,
            head_stamp: None,
            fs_watch: None,
            companion_icons: HashMap::new(),
            companion_icon_jobs: Default::default(),
            companion_qr: false,
            accounts: vec![],
            account_switching: false,
            account_switch_to: None,
            account_next: None,
            account_switches: 0,
            account_chosen: HashMap::new(),
            account_moved: HashMap::new(),
            restart_after_turn: HashSet::new(),
            account_pick: false,
            ws_menu: false,
            projects_collapsed: false,
            folder_prompt: false,
            sort_menu: false,
            filter_menu: false,
            sort_anchor: Default::default(),
            icon_menu: false,
            search: None,
            project_picker: None,
            picker_pinned: false,
            picker_hovered: false,
            project_menu: None,
            global_menu: None,
            projects: vec![],
            expanded: HashSet::new(),
            selected: None,
            globals: vec![],
            globals_error: None,
            globals_open: !connections_folded,
            tabs: vec![],
            active_tab: None,
            last_tab: HashMap::new(),
            project_cache: HashMap::new(),
            ws_fresh: HashMap::new(),
            ws_scroll: HashMap::new(),
            tab_scroll: ScrollHandle::new(),
            reveal_tab: std::cell::Cell::new(false),
            sidebar_scroll: ScrollHandle::new(),
            sidebar_rows: std::rc::Rc::new(std::cell::RefCell::new(HashMap::new())),
            reveal_sidebar: std::cell::Cell::new(None),
            tab_used: HashMap::new(),
            tab_talk: HashMap::new(),
            reviews: Vec::new(),
            turned: HashSet::new(),
            review_menu: None,
            session_rounds: 0,
            sidebar_drop: None,
            files_scroll: UniformListScrollHandle::new(),
            files_reveal: std::cell::RefCell::new(None),
            files_selected: None,
            files_clip: None,
            files_drag: Default::default(),
            front_seen: None,
            restoring: false,
            next_id: 1,
            right_tab: RightTab::Files,
            test_plans: HashMap::new(),
            tests: HashMap::new(),
            tests_ci: HashMap::new(),
            tests_open: HashSet::new(),
            tree: HashMap::new(),
            tree_open: HashSet::new(),
            picked: HashSet::new(),
            changes: vec![],
            git_status: None,
            git_busy: false,
            commits: vec![],
            commit_open: None,
            commit_files: vec![],
            commit_message: String::new(),
            unpushed: None,
            history_range: 0,
            history_more: 0,
            history_search: None,
            files_search: None,
            files_index: None,
            files_indexing: false,
            reorder_drag: None,
            inline_confirm: None,
            worktree_busy: HashSet::new(),
            naming: HashMap::new(),
            worktree_step: HashMap::new(),
            worktree_menu: None,
            ship_checking: false,
            ship_action: None,
            ship_agent: false,
            agent_cmd: false,
            ship_agent_at: None,
            ship_quiet: None,
            whats_new_open,
            cli_news: vec![],
            drag_ended: None,
            form_conn: None,
            branch_hover: None,
            base_w: Default::default(),
            branch_anchor: Default::default(),
            github: HashMap::new(),
            github_at: HashMap::new(),
            github_loading: HashSet::new(),
            branch_track: HashMap::new(),
            incoming_seen: HashMap::new(),
            incoming: vec![],
            remote_drop: None,
            project_refreshes: 0,
            projects_generation: 0,
            git_generation: 0,
            git_scan_active: false,
            git_scan_pending: false,
            tree_generation: 0,
            tree_loading: HashSet::new(),
            select_after_rebuild: None,
            known: vec![],
            known_cache: Default::default(),
            tab_homes: Default::default(),
            acts_cache: Default::default(),
            pending_select: None,
            transfers: vec![],
            drag: None,
            handle_hover: None,
            handle_bounds: Default::default(),
            left_peek: false,
            right_peek: false,
            peek_card: [false, false],
            drag_peek: false,
            peek_anim: [std::cell::Cell::new((false, std::time::Instant::now())), std::cell::Cell::new((false, std::time::Instant::now()))],
            terminal: None,
            bottom_terms: vec![],
            terminal_open: false,
            settings_page: None,
            notes: Default::default(),
            deploys: HashMap::new(),
            deploys_raw: HashMap::new(),
            update: UpdateStatus::Idle,
            cli_tools: vec![],
            cli_updates: vec![],
            cli_running: HashMap::new(),
            updates_open: false,
            new_menu: false,
            new_menu_at: None,
            view_menu: false,
            open_in_menu: false,
            new_menu_more: false,
            pops: Default::default(),
            frame: std::cell::Cell::new(0),
            row_click_guard: std::cell::Cell::new(false),
            mouse_swipe: None,
            mouse_swipe_locked: false,
            pop_pinned: None,
            pop_hover: HashSet::new(),
            transfers_open: false,
            activity_open: false,
            more_menu: false,
            usage: None,
            usage_open: false,
            accounts_saved_read: None,
            usage_range: 1,
            usage_anchor: Default::default(),
            activity_anchor: Default::default(),
            usage_page: 0,
            usage_tab: 0,
            usage_provider: 0,
            usage_details: false,
            usage_chart: true,
            usage_anim: std::cell::Cell::new((u64::MAX, std::time::Instant::now())),
            usage_refreshing: false,
            accounts_refreshing: false,
            accounts_asked: false,
            accounts_again: None,
            accounts_stamp: None,
            accounts_open: Default::default(),
            limit_history: Default::default(),
            home_page: 0,
            activity_hover: None,
            activity_rows: Default::default(),
            file_hover: None,
            file_hover_seq: 0,
            file_rows: Default::default(),
            // The first launch, or the welcome page was open when Parcel last closed.
            welcome_open: welcome_again && !first_launch,
            setup_open: first_launch,
            start_page: 0,
            dash: HashMap::new(),
            dash_loading: false,
            welcome_over: None,
            welcome_scroll: ScrollHandle::new(),
            activity_tab: 0,
            activity_slide: None,
            changes_folded: HashSet::new(),
            changes_outline: Default::default(),
            hidden_counts: HashMap::new(),
            sidebar_more: HashSet::new(),
            name_room: Default::default(),
            icon_hover: None,
            icon_unhover: None,
            line_stats: Default::default(),
            committed: vec![],
            behind_base: 0,
            branch_merged: false,
            pending_uploads: HashMap::new(),
            upload_advance: None,
            upload_after: HashMap::new(),
            branch_menu: None,
            branch_closed: None,
            branch_list: vec![],
            default_branch: None,
            seg_bounds: Default::default(),
            seg_slide: std::cell::Cell::new((RightTab::Files, None)),
            right_slide: std::cell::Cell::new((RightTab::Files, None)),
            app_update_open: false,
            notes_kind: "new".into(),
            transfers_filter: 0,
            swipe: (0., false),
            swipe_right: Swipe::default(),
            swipe_ws: Swipe::default(),
            mouse_swipe_release: None,
            ws_slide: None,
            deck_hover: None,
            deck_anim: None,
            deck_grid: false,
            deck_grid_w: Default::default(),
            focus_terminal: std::cell::Cell::new(false),
            focus_chat: std::cell::Cell::new(false),
            deck_icons: HashMap::new(),
            deck_icon_jobs: Default::default(),
            swipe_deck: Swipe::default(),
            departing: vec![],
            goals: HashMap::new(),
            goals_generation: 0,
            goal_open: None,
            goal_input: None,
            project_notes: HashMap::new(),
            notes_generation: 0,
            note_input: Self::make_note_input(window, cx),
            note_mode_note: false,
            home_after_rebuild: false,
            viewport_h: std::cell::Cell::new(px(800.)),
            transfers_btn: Default::default(),
            viewport_w: std::cell::Cell::new(px(1360.)),
            ship_menu: false,
            ship_anchor: Default::default(),
            ship_colors: std::cell::Cell::new((gpui::white(), gpui::black())),
            tab_bounds: Default::default(),
            bottom_bounds: Default::default(),
            hover_anim: Default::default(),
            tab_line: std::cell::Cell::new((None, None, std::time::Instant::now())),
            pending_upload: None,
            pending_download: None,
            session_restored: false,
            pending_close: None,
            close_queue: vec![],
            closed_tabs: vec![],
            close_discarded: HashMap::new(),
            close_prompt: false,
            close_cancelling: false,
        };
        this.apply_theme(window, cx);
        icon_theme::set_enabled(this.state.settings.file_icons == "symbols");
        crate::hooks::set_bypass_permissions(this.state.settings.bypass_permissions);
        { let hide = this.state.settings.hide_agent_credits; std::thread::spawn(move || crate::hooks::apply_agent_credits(hide)); }

        this.ws_choice = this.state.workspace.clone().filter(|c| c.strip_prefix("local:").is_some_and(|id| this.state.workspaces.iter().any(|w| w.id == id)));
        if crate::store::isolated() && this.ws_choice.is_none() { this.ws_choice = this.state.workspaces.first().map(|w| format!("local:{}", w.id)); }
        this.rebuild(cx);
        this.open_projects(initial, cx);
        if this.selected.is_none() { this.selected = this.projects.first().map(|p| p.key.clone()); }
        if let Some(k) = this.selected.clone() { this.expanded.insert(k); }
        // The last session's tabs come back first, ahead of every scan below (git, usage, accounts) that would
        // otherwise be sharing the machine with them. They don't wait for the CLI scan: the known tools are enough
        // to start an agent. Only the main window: a second one starts empty rather than with a copy of the same tabs.
        if !secondary { this.restore_session(window, cx); }
        this.refresh_project(cx);
        this.focus.focus(window, cx);
        this.start_notifications(window, cx);
        if !secondary { this.start_companion(cx); }
        this.refresh_accounts_with(true, cx);
        // Accounts and their limits again every two minutes: what is left shows, and the automatic switch
        // (when on) sees a limit coming. Every fifth time (ten minutes) the limits of the accounts not in use
        // are read too, which is a request to the provider for each of them.
        cx.spawn(async move |this, cx| {
            let mut round = 0u32;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(120)).await;
                round += 1;
                if this.update(cx, |ws, cx| ws.refresh_accounts_with(round % 5 == 0, cx)).is_err() { break; }
            }
        }).detach();
        // Signing in to an account again (in a terminal, with aisw or the agent itself) shows within seconds.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(8)).await;
                let stamp = cx.background_spawn(async { crate::accounts::stamp() }).await;
                if this.update(cx, |ws, cx| {
                    if ws.accounts_refreshing || ws.account_switching || ws.accounts_stamp.is_none_or(|s| s == stamp) { return; }
                    ws.accounts_stamp = Some(stamp);
                    ws.refresh_accounts_with(true, cx);
                }).is_err() { break; }
            }
        }).detach();
        // Nothing here yet, but workspaces imported from other apps before are read again: they come in by
        // themselves. "Keep in sync" reads imported sources again at each launch and every five minutes.
        let empty = this.state.workspaces.is_empty() && this.manual.is_empty();
        if empty && crate::ws_import::super_engineering_available() { this.state.imported_sources.insert("se".into()); this.import_workspaces(true, cx); }
        else if this.state.settings.sync_workspaces { this.import_workspaces(false, cx); }
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(300)).await;
                if this.update(cx, |ws, cx| if ws.state.settings.sync_workspaces { ws.import_workspaces(false, cx) }).is_err() { break; }
            }
        }).detach();
        match note {
            Some(crate::update::LaunchNote::Updated { from }) => crate::ui::toast(format!("Updated to Parcel {} (from {from})", crate::update::VERSION), cx),
            Some(crate::update::LaunchNote::RolledBack { version }) => crate::ui::toast(format!("Parcel {version} did not start correctly, so the previous version was restored."), cx),
            None => {}
        }
        let today = crate::update::today();
        // A local manifest (the demo update, or a release being tested) is checked on every launch.
        let local_manifest = crate::update::manifest_url(&this.state.settings.update_url).starts_with("file://");
        if this.state.settings.auto_update && (this.state.update_ping_day != today || local_manifest) && crate::update::managed_reason().is_none() {
            this.state.update_ping_day = today;
            this.save_state();
            this.check_updates(false, cx);
        }

        // CLI tools available in the login shell, for terminal tabs.
        cx.spawn(async move |this, cx| {
            // The login shell can take long at launch (the tabs coming back load the machine) and the look gives up
            // after a while: an empty answer is asked again, a little later each time, rather than leaving the New
            // menu without agents until the next launch.
            let mut tools = vec![];
            for wait in [0u64, 10, 30, 60, 120] {
                if wait > 0 { cx.background_executor().timer(std::time::Duration::from_secs(wait)).await; }
                tools = cx.background_spawn(async { crate::agents::installed(&crate::agents::cli_tools()) }).await;
                if !tools.is_empty() { break; }
            }
            let t2 = tools.clone();
            let _ = this.update(cx, |ws, cx| { ws.cli_tools = tools; cx.notify(); });
            let updates = cx.background_spawn(async move { crate::cliupdate::check(&t2) }).await;
            let _ = this.update(cx, |ws, cx| { ws.cli_updates = updates; cx.notify(); });
            // Again every few hours: a CLI released while Parcel stays open shows in Updates without a relaunch.
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(4 * 3600)).await;
                let Ok(tools) = this.update(cx, |ws, _| ws.cli_tools.clone()) else { break };
                let updates = cx.background_spawn(async move { crate::cliupdate::check(&tools) }).await;
                if this.update(cx, |ws, cx| { if ws.cli_updates != updates { ws.cli_updates = updates; cx.notify(); } }).is_err() { break; }
            }
        }).detach();


        // Agent spend: scanned in the background now and every two minutes (only changed logs are read).
        cx.spawn(async move |this, cx| {
            // Not while the tabs are coming back: reading every agent's logs would share the machine with them.
            cx.background_executor().timer(std::time::Duration::from_secs(6)).await;
            loop {
                // Codex's limits are recorded with each scan, so its pace chart fills in over the week.
                let (usage, history) = cx.background_spawn(async { crate::git::refresh_utc_offset(); let u = crate::usage::scan(); let h = crate::limit_history::record("codex", &u.codex_limits); (u, h) }).await;
                if this.update(cx, |ws, cx| {
                    ws.limit_history = history;
                    let codex = usage.codex_limits.clone();
                    ws.usage = Some(usage);
                    ws.note_limits("Codex", &codex, cx);
                    cx.notify();
                }).is_err() { break; }
                cx.background_executor().timer(std::time::Duration::from_secs(120)).await;
            }
        }).detach();

        // The current project's upstream is fetched quietly every five minutes, so History shows what is new there
        // without pressing Fetch. Remotes that ask for a password are skipped.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(300)).await;
                let Ok(root) = this.update(cx, |ws, _| ws.git_status.as_ref().filter(|s| s.upstream.is_some()).and(ws.current()).map(|p| p.root.clone())) else { break };
                let Some(root) = root else { continue };
                if cx.background_spawn(async move { let ok = git::fetch_quietly(&root); if ok { git::fast_forward_default(&root); } ok }).await {
                    if this.update(cx, |ws, cx| if !ws.git_busy { ws.refresh_git(cx) }).is_err() { break; }
                }
            }
        }).detach();

        // Worktrees made or removed outside Parcel, or a branch switched in any of them: each project's worktrees
        // folder and every worktree's HEAD are stat-ed every few seconds (no process, no reads), and a change
        // rebuilds the sidebar. The current project's own git state is watched the same way.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(3)).await;
                let alive = this.update(cx, |ws, cx| {
                    let mut changed = std::mem::take(&mut ws.wt_pending);
                    // A project's folder renamed or moved outside Parcel: its tabs go along before anything is listed again.
                    if ws.follow_moved_folders(cx) { changed = true; }
                    for root in ws.projects.iter().filter_map(|p| p.key.strip_prefix("dir:").map(PathBuf::from)).collect::<Vec<_>>() {
                        let now = git::worktrees_stamp(&root);
                        match ws.wt_stamps.insert(root, now.clone()) { Some(before) if before != now => changed = true, _ => {} }
                    }
                    // Not lost while another read is under way: tried again on the next tick.
                    if changed { if ws.project_refreshes == 0 { ws.rebuild(cx); } else { ws.wt_pending = true; } }
                    // The session in front moved to another worktree without a hook saying so.
                    ws.follow_active_tab(cx);
                    // Switch, commit, stage, fetch or push made outside Parcel: the bottom bar and the panels follow.
                    // While Parcel's own git job runs, the stamp is kept so the change is still noticed after it.
                    if let Some(root) = ws.current().map(|p| p.root.clone()) {
                        if !ws.git_busy {
                            let now = git::activity_stamp(&root);
                            let before = ws.head_stamp.replace((root.clone(), now.clone()));
                            if before.is_some_and(|(r, t)| r == root && t != now) { ws.refresh_git(cx); }
                        }
                    }
                });
                if alive.is_err() { break; }
            }
        }).detach();

        // GitHub (pull requests, checks, issues) for the current project: read in the background with gh when
        // it's due (every two minutes, every 20 seconds while checks run). See `refresh_github`.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(10)).await;
                if this.update(cx, |ws, cx| ws.refresh_github(false, cx)).is_err() { break; }
            }
        }).detach();

        // The open tabs are saved every few seconds when they change, so an abrupt exit still brings them back.
        cx.spawn(async move |this, cx| {
            let mut last = String::new();
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(4)).await;
                let alive = this.update(cx, |ws, cx| {
                    if !ws.session_restored { return; }
                    ws.find_agent_sessions(cx);
                    ws.save_session(cx);
                    let now = serde_json::to_string(&ws.state.session).unwrap_or_default();
                    if now != last { last = now; ws.save_state(); }
                });
                if alive.is_err() { break; }
            }
        }).detach();

        // Keep awake (Settings › General, the phone): the Mac stays awake with the lid closed while agents work, and
        // sleeps again a minute and a half after. Nothing runs while it is off and not holding.
        cx.spawn(async move |this, cx| {
            // A switch a crash left on is let go, and whether Parcel may flip it is looked up.
            cx.background_spawn(async { crate::awake::on_launch() }).await;
            loop {
                cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
                let Ok((enabled, working, waiting)) = this.update(cx, |ws, cx| { let (w, a) = ws.keep_awake_needed(cx); (ws.state.settings.keep_awake, w, a) }) else { break };
                // The permission is gone (removed by hand): the setting follows, so Settings never shows "on" for something that isn't working.
                if enabled && !crate::awake::ready() {
                    let _ = this.update(cx, |ws, cx| { ws.set_keep_awake(false, cx); crate::ui::toast("Keep awake is off: Parcel can no longer change the sleep setting. Turn it on in Settings to allow it again", cx); });
                    continue;
                }
                if !enabled && !crate::awake::holding() { continue; }
                if let Some(note) = cx.background_spawn(async move { crate::awake::tick(enabled, working, waiting) }).await {
                    let _ = cx.update(|cx| crate::ui::toast(note, cx));
                }
            }
        }).detach();

        // Live terminal & CLI agent hook events (zsh preexec/precmd/chpwd, Claude/Codex hooks, `parcel` CLI).
        let mut hook_rx = crate::hooks::subscribe();
        let hook_window = this.window;
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(ev) = hook_rx.next().await {
                upd(&this, hook_window, cx, move |ws, window, cx| ws.on_hook_event(ev, window, cx));
            }
        }).detach();

        this.reload_connections(cx);
        this
    }

    // ───────────────────────────── settings & layout ─────────────────────────────

    pub fn settings(&self) -> &Settings { &self.state.settings }
    pub fn projects(&self) -> &[Project] { &self.projects }
    pub fn globals(&self) -> &[Connection] { &self.globals }
    pub fn current_project(&self) -> Option<&Project> { self.current() }

    fn auto_hide(&self) -> bool { self.state.settings.auto_hide_sidebars }
    fn ui_size(&self) -> f32 { let size = self.state.settings.ui_font_size; if size.is_finite() { size.clamp(11., 18.) } else { 13. } }
    fn panel_widths(&self) -> (Pixels, Pixels) {
        let width = f32::from(self.viewport_w.get());
        let desired_left = self.state.layout.left_width.unwrap_or(220.).clamp(200., 600.);
        let desired_right = self.state.layout.right_width.unwrap_or(269.).clamp(220., 600.);
        let mut left = desired_left; let mut right = desired_right;
        let left_shown = !self.state.layout.left_hidden;
        let right_shown = !self.state.layout.right_hidden && self.settings_page.is_none();
        let available = (width - 320. - 8.).max(0.);
        if left_shown && right_shown && left + right > available {
            let spare = (available - 420.).max(0.);
            let demand = (left - 200.) + (right - 220.);
            let share = if demand > 0. { (left - 200.) / demand } else { 0.5 };
            left = 200. + spare * share; right = 220. + spare * (1. - share);
        } else {
            left = left.min(available.max(200.)); right = right.min(available.max(220.));
        }
        (px(left), px(right))
    }
    /// The right panel's text is one step smaller than the rest of the window.
    pub(crate) fn right_ui(&self) -> f32 { (self.ui_size() - 1.).max(11.) }
    fn left_w(&self) -> Pixels { self.panel_widths().0 }
    fn right_w(&self) -> Pixels { self.panel_widths().1 }
    /// Width of a hidden sidebar peeking over the content: its own, else the docked width.
    pub(crate) fn peek_w(&self, left: bool) -> Pixels {
        let own = if left { self.state.layout.left_peek_width } else { self.state.layout.right_peek_width };
        own.map(px).unwrap_or_else(|| if left { self.left_w() } else { self.right_w() })
    }
    pub(crate) fn terminal_font(&self, cx: &App) -> (Font, Pixels) {
        let (family, size) = (self.state.settings.terminal_font_family.clone(), self.state.settings.terminal_font_size);
        (terminal::resolve_font(&family, cx), px(size))
    }

    fn apply_theme(&self, window: &mut Window, cx: &mut App) {
        metrics::set_base_font(self.ui_size());
        match self.state.settings.theme_mode.as_str() {
            "light" => Theme::change(ThemeMode::Light, Some(window), cx),
            "dark" => Theme::change(ThemeMode::Dark, Some(window), cx),
            _ => Theme::sync_system_appearance(Some(window), cx),
        }
        dim_overlay(cx);
    }

    /// Light, dark or system appearance, from the title bar's ⋯ menu or Settings.
    pub fn set_theme_mode(&mut self, mode: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.state.settings.theme_mode = mode.to_string();
        self.save_state();
        self.more_menu = false;
        self.apply_theme(window, cx);
        cx.notify();
    }

    pub fn apply_settings(&mut self, settings: Settings, window: &mut Window, cx: &mut Context<Self>) {
        if settings.hide_agent_credits != self.state.settings.hide_agent_credits { let hide = settings.hide_agent_credits; std::thread::spawn(move || crate::hooks::apply_agent_credits(hide)); }
        icon_theme::set_enabled(settings.file_icons == "symbols");
        crate::hooks::set_bypass_permissions(settings.bypass_permissions);
        if settings.menu_bar_servers != self.state.settings.menu_bar_servers { servers::set_enabled(settings.menu_bar_servers, cx); }
        let relay_changed = settings.relay_url.trim() != self.state.settings.relay_url.trim();
        self.state.settings = settings;
        self.save_state();
        if relay_changed { self.restart_companion(cx); }
        self.apply_theme(window, cx);
        let (font, size) = self.terminal_font(cx);
        for t in self.bottom_terms.clone() { let font = font.clone(); t.update(cx, |t, cx| { t.font = font; t.font_size = size; cx.notify(); }); }
        cx.notify();
    }

    /// Whether the Mac has something to stay awake for: (an agent at work or a command running, an agent waiting
    /// for an answer the phone can give).
    fn keep_awake_needed(&self, cx: &App) -> (bool, bool) {
        if !self.state.settings.keep_awake { return (false, false); }
        let acts = self.activities_now(cx);
        (acts.iter().any(|a| a.state == 0), self.companion_tx.is_some() && acts.iter().any(|a| a.state == 1))
    }

    /// Switches "keep the Mac awake while agents work" (Settings, the phone) and remembers it. Switching it off lets
    /// the Mac sleep again at once. Turning it on needs the permission asked for in Settings first (`awake::allow`).
    pub fn set_keep_awake(&mut self, on: bool, cx: &mut Context<Self>) {
        if self.state.settings.keep_awake == on { return; }
        self.state.settings.keep_awake = on;
        self.save_state();
        if !on { cx.background_spawn(async { crate::awake::tick(false, false, false); }).detach(); }
        cx.notify();
    }

    /// Shows or removes the dev servers item in the menu bar right away, and remembers the choice.
    pub fn set_menu_bar_servers(&mut self, on: bool, cx: &mut Context<Self>) {
        servers::set_enabled(on, cx);
        if self.state.settings.menu_bar_servers == on { return; }
        self.state.settings.menu_bar_servers = on;
        self.save_state();
        cx.notify();
    }

    /// Shows or hides the CLI agents' icons on tabs.
    pub(crate) fn toggle_tab_agent_icons(&mut self, cx: &mut Context<Self>) {
        self.state.settings.tab_agent_icons = !self.state.settings.tab_agent_icons;
        self.save_state();
        cx.notify();
    }

    pub fn toggle_bypass_permissions(&mut self, cx: &mut Context<Self>) {
        self.state.settings.bypass_permissions = !self.state.settings.bypass_permissions;
        let on = self.state.settings.bypass_permissions;
        crate::hooks::set_bypass_permissions(on);
        self.save_state();
        crate::ui::toast(
            if on { "Bypass CLI permissions: on" } else { "Bypass CLI permissions: off" },
            cx,
        );
        cx.notify();
    }

    fn set_hidden(&mut self, left: bool, cx: &mut Context<Self>) {
        if left { self.state.layout.left_hidden = !self.state.layout.left_hidden; self.left_peek = false; } else { self.state.layout.right_hidden = !self.state.layout.right_hidden; self.right_peek = false; }
        self.peek_card = [false, false];
        self.save_state();
        cx.notify();
    }

    pub(crate) fn toggle_settings(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.settings_page.is_none() { self.ensure_import_sources(cx); }
        if self.settings_page.is_some() { self.settings_page = None; self.refocus(window, cx); } else { self.settings_page = Some(settings::SettingsPage::create(self, window, cx)); }
        cx.notify();
    }

    fn toggle_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.terminal_open = !self.terminal_open;
        if self.terminal_open {
            self.bottom_terms.retain(|t| !t.read(cx).exited);
            if self.terminal.as_ref().is_none_or(|t| !self.bottom_terms.contains(t)) { self.terminal = self.bottom_terms.last().cloned(); }
            if self.terminal.is_none() { self.new_bottom_terminal(window, cx); }
            if let Some(t) = self.terminal.clone() { t.update(cx, |t, cx| t.focus(window, cx)); }
        } else {
            self.refocus(window, cx);
        }
        cx.notify();
    }

    /// A new shell tab in the bottom panel, in the current project's folder.
    pub(crate) fn new_bottom_terminal(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cwd = self.current().map(|p| p.root.clone()).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
        let (font, size) = self.terminal_font(cx);
        match TerminalView::spawn(&cwd, &self.state.settings.shell, None) {
            Ok(spawned) => {
                let view = cx.new(|cx| TerminalView::new(spawned, font, size, cx));
                self.bottom_terms.push(view.clone());
                self.terminal = Some(view.clone());
                self.terminal_open = true;
                view.update(cx, |t, cx| t.focus(window, cx));
                self.sync_terminals(cx);
            }
            Err(e) => { if self.bottom_terms.is_empty() { self.terminal_open = false; } crate::ui::toast(format!("Could not start terminal: {e}"), cx); }
        }
        cx.notify();
    }

    pub(crate) fn select_bottom_terminal(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(t) = self.bottom_terms.get(i).cloned() { self.terminal = Some(t.clone()); t.update(cx, |t, cx| { t.needs_attention = false; t.ask = None; t.focus(window, cx); }); }
        cx.notify();
    }

    /// Closes a bottom terminal tab (its process ends); the panel closes with the last one.
    pub(crate) fn close_bottom_terminal(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        if i >= self.bottom_terms.len() { return; }
        let gone = self.bottom_terms.remove(i);
        self.running_cmds.retain(|_, w| w.upgrade().as_ref() != Some(&gone));
        if self.terminal.as_ref() == Some(&gone) { self.terminal = self.bottom_terms.get(i.min(self.bottom_terms.len().saturating_sub(1))).cloned(); }
        if self.terminal.is_none() { self.terminal_open = false; self.refocus(window, cx); }
        else if let Some(t) = self.terminal.clone() { t.update(cx, |t, cx| t.focus(window, cx)); }
        cx.notify();
    }

    pub(crate) fn on_drag_move(&mut self, ev: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        let Some(drag) = self.drag else { return };
        if !ev.dragging() { self.end_drag(cx); return; }
        self.handle_hover = Some((drag, ev.position));
        let vp = window.viewport_size();
        // A peeking sidebar keeps its own width: resizing it never moves the content or the docked width.
        if self.drag_peek {
            match drag {
                Drag::Left => self.state.layout.left_peek_width = Some(f32::from(ev.position.x).clamp(200., (f32::from(vp.width) - 120.).clamp(200., 440.))),
                Drag::Right => self.state.layout.right_peek_width = Some(f32::from(vp.width - ev.position.x - px(6.)).clamp(220., (f32::from(vp.width) - 120.).clamp(220., 600.))),
                Drag::Bottom => {}
            }
            cx.notify();
            return;
        }
        // A panel stops at its smallest size (dragging further never hides it) and at the size that still leaves
        // the content its room, so nothing is pushed out of the window.
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let right_shown = !self.state.layout.right_hidden && self.settings_page.is_none();
        match drag {
            Drag::Left => {
                let other = if right_shown { f32::from(self.right_w()) } else { 0. };
                let max = (vw - 328. - other).clamp(200., 440.);
                self.state.layout.left_width = Some(f32::from(ev.position.x).clamp(200., max));
            }
            Drag::Right => {
                let other = if self.state.layout.left_hidden { 0. } else { f32::from(self.left_w()) };
                let max = (vw - 328. - other).clamp(220., 600.);
                self.state.layout.right_width = Some(f32::from(vp.width - ev.position.x - px(8.)).clamp(220., max));
            }
            Drag::Bottom => {
                let max = (vh - 36. - 200.).max(120.).min(vh * 0.75).max(120.);
                self.state.layout.bottom_height = Some(f32::from(vp.height - ev.position.y - px(36.)).clamp(120., max));
            }
        }
        cx.notify();
    }

    pub(crate) fn end_drag(&mut self, cx: &mut Context<Self>) {
        self.drag_peek = false;
        if self.drag.take().is_some() { self.handle_hover = None; self.save_state(); cx.notify(); }
    }

    // ───────────────────────────── workspaces & projects ─────────────────────────────

    fn reload_globals(&mut self) {
        match config::load_global() { Ok(g) => { self.globals = g; self.globals_error = None; } Err(e) => self.globals_error = Some(e.to_string()) }
    }

    fn local_ws(&self) -> Option<&crate::store::LocalWorkspace> {
        let id = self.ws_choice.as_deref()?.strip_prefix("local:")?;
        self.state.workspaces.iter().find(|w| w.id == id)
    }

    fn workspace_title(&self) -> String {
        self.local_ws().map(|w| w.name.clone()).unwrap_or_else(|| "All folders".into())
    }

    /// Every workspace in switcher order: the loose folders first, then the named ones. (choice id, title, project count)
    pub fn workspace_list(&self) -> Vec<(Option<String>, String, usize)> {
        self.workspace_entries().into_iter().map(|(c, t, n, _)| (c, t, n)).collect()
    }

    /// Workspaces with their icons: (choice, title, project count, icon).
    pub fn workspace_entries(&self) -> Vec<(Option<String>, String, usize, Option<String>)> {
        let mut out = vec![(None, "All folders".to_string(), self.folders_of(None).len(), None)];
        out.extend(self.state.workspaces.iter().map(|w| (Some(format!("local:{}", w.id)), w.name.clone(), w.folders.len(), w.icon.clone())));
        out
    }

    /// The folders a workspace lists: a local workspace's own; "All folders" (None) every folder, the loose
    /// ones first and then each workspace's in order, once each.
    pub(crate) fn folders_of(&self, choice: Option<&str>) -> Vec<PathBuf> {
        if let Some(id) = choice.and_then(|c| c.strip_prefix("local:")) {
            return self.state.workspaces.iter().find(|w| w.id == id).map(|w| w.folders.clone()).unwrap_or_default();
        }
        let mut out: Vec<PathBuf> = vec![];
        for f in self.manual.iter().chain(self.state.workspaces.iter().flat_map(|w| w.folders.iter())) {
            if !out.contains(f) { out.push(f.clone()); }
        }
        out
    }

    /// Reads the sources that keep a workspace list and were imported before (other apps, site managers)
    /// again, in the background, and makes or updates Parcel workspaces for them; `announce` says what was done.
    pub(crate) fn import_workspaces(&mut self, announce: bool, cx: &mut Context<Self>) {
        if self.importing_workspaces { return; }
        let keys: Vec<String> = self.state.imported_sources.iter().cloned().collect();
        if keys.is_empty() { return; }
        self.importing_workspaces = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let found = cx.background_spawn(async move { keys.iter().filter_map(|k| crate::ws_import::source(k)).filter(|s| s.syncable).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.importing_workspaces = false;
                let (mut made, mut updated) = (0, 0);
                for src in &found { let (m, u) = ws.apply_imported(src, src.workspaces.clone(), cx); made += m; updated += u; }
                if made + updated > 0 { ws.save_state(); }
                if announce { crate::ui::toast(match (found.is_empty(), made, updated) {
                    (true, _, _) => "Couldn't read the workspaces: the app isn't running and nothing was read before".to_string(),
                    (_, 0, 0) => "Nothing new to import".to_string(),
                    (_, m, 0) => format!("Imported {m} workspace{}", if m == 1 { "" } else { "s" }),
                    (_, 0, u) => format!("Updated {u} workspace{}", if u == 1 { "" } else { "s" }),
                    (_, m, u) => format!("Imported {m}, updated {u} workspaces"),
                }, cx); }
                cx.notify();
            });
        }).detach();
    }

    /// Imported workspaces become Parcel's: a new one per workspace not seen before (its name, icon and each
    /// project's folders), and the ones seen before take the source's folders again, keeping any added here.
    /// Returns how many were made and how many changed. The caller saves.
    pub(crate) fn apply_imported(&mut self, src: &crate::ws_import::Source, list: Vec<crate::ws_import::ImportedWorkspace>, cx: &mut Context<Self>) -> (usize, usize) {
        let (mut made, mut updated) = (0, 0);
        let mut first_new: Option<String> = None;
        for iw in list {
            let folders: Vec<PathBuf> = iw.projects.iter().map(|p| p.path.clone()).filter(|p| p.is_dir()).map(|p| std::fs::canonicalize(&p).unwrap_or(p)).collect();
            let import_key = src.workspace_key(&iw);
            let local_id = self.state.imported_workspaces.get(&import_key).cloned().filter(|id| self.state.workspaces.iter().any(|w| &w.id == id));
            match local_id {
                Some(id) => {
                    let before: Vec<PathBuf> = self.state.imported_folders.get(&id).cloned().unwrap_or_default();
                    let w = self.state.workspaces.iter_mut().find(|w| w.id == id).unwrap();
                    let mut changed = false;
                    // What the source dropped goes (only what it had put here); what it added comes.
                    for gone in before.iter().filter(|b| !folders.contains(b)) { if let Some(i) = w.folders.iter().position(|f| f == gone) { w.folders.remove(i); changed = true; } }
                    for f in &folders { if !w.folders.contains(f) { w.folders.push(f.clone()); changed = true; } }
                    if w.icon.is_none() && iw.icon.is_some() { w.icon = iw.icon.clone(); changed = true; }
                    if changed { updated += 1; }
                    self.state.imported_folders.insert(id, folders);
                }
                None => {
                    let id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
                    let name = if iw.title.trim().is_empty() { format!("Workspace {}", self.state.workspaces.len() + 1) } else { iw.title.trim().to_string() };
                    self.state.workspaces.push(crate::store::LocalWorkspace { id: id.clone(), name, folders: folders.clone(), icon: iw.icon.clone() });
                    self.state.imported_workspaces.insert(import_key, id.clone());
                    self.state.imported_folders.insert(id.clone(), folders);
                    if first_new.is_none() { first_new = Some(id); }
                    made += 1;
                }
            }
        }
        if made + updated == 0 { return (0, 0); }
        // Nothing was shown yet: the first imported workspace comes up.
        match first_new.filter(|_| self.ws_choice.is_none() && self.manual.is_empty() && self.projects.is_empty()) {
            Some(id) => self.choose_workspace(Some(format!("local:{id}")), cx),
            None => { self.rebuild(cx); }
        }
        (made, updated)
    }

    pub fn add_workspace(&mut self, name: String, cx: &mut Context<Self>) {
        let id = uuid::Uuid::new_v4().simple().to_string()[..8].to_string();
        let name = if name.trim().is_empty() { format!("Workspace {}", self.state.workspaces.len() + 1) } else { name.trim().to_string() };
        self.state.workspaces.push(crate::store::LocalWorkspace { id: id.clone(), name, folders: vec![], icon: None });
        self.save_state();
        self.choose_workspace(Some(format!("local:{id}")), cx);
    }

    pub fn remove_workspace(&mut self, id: &str, cx: &mut Context<Self>) {
        self.state.workspaces.retain(|w| w.id != id);
        self.save_state();
        // Only the workspace shown going away changes what is shown.
        if self.ws_choice.as_deref() == Some(&format!("local:{id}")) { self.choose_workspace(None, cx); } else { self.rebuild(cx); }
    }

    /// Rebuilds the sidebar from the chosen workspace's folders (every folder in "All folders").
    fn rebuild(&mut self, cx: &mut Context<Self>) { self.rebuild_list(false, cx) }

    /// The list comes at once from what is known (each folder's name, and what was read of it before), and
    /// the slow part (git, connection files, logos, worktrees) is read in the background, several folders at
    /// a time, and replaces it when done. `switching`: the workspace was just chosen; one read in full a
    /// little while ago isn't read again, and the read waits a moment so swiping past a workspace costs nothing.
    fn rebuild_list(&mut self, switching: bool, cx: &mut Context<Self>) {
        self.follow_moved_folders(cx);
        self.projects_generation += 1; let generation = self.projects_generation;
        let wkey = self.order_key();
        // Something changed outside a switch: what other workspaces showed may be stale too.
        if !switching { self.ws_fresh.clear(); }
        let mut folders: Vec<PathBuf> = vec![];
        for f in self.folders_of(self.ws_choice.as_deref()) { if !folders.contains(&f) && f.is_dir() { folders.push(f); } }
        let quick: Vec<Project> = folders.iter().map(|f| self.quick_project(f)).collect();
        let fresh = switching && self.ws_fresh.get(&wkey).is_some_and(|t| t.elapsed().as_secs() < 30) && quick.iter().all(|p| self.project_cache.contains_key(&p.key));
        self.apply_projects(quick, fresh, cx);
        if fresh { return; }
        let wt_choice = self.state.worktree_choice.clone();
        let names = self.state.project_names.clone();
        self.project_refreshes += 1;
        cx.spawn(async move |this, cx| {
            if switching {
                cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                let gone = this.update(cx, |ws, _| { let gone = ws.projects_generation != generation; if gone { ws.project_refreshes = ws.project_refreshes.saturating_sub(1); } gone }).unwrap_or(true);
                if gone { return; }
            }
            let projects = cx.background_spawn(async move { load_projects(&folders, &names, &wt_choice) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.project_refreshes = ws.project_refreshes.saturating_sub(1);
                // Kept even when another list is shown by now: that workspace lists at once next time.
                for p in &projects {
                    if ws.project_cache.get(&p.key).is_none_or(|(g, _)| *g <= generation) { ws.project_cache.insert(p.key.clone(), (generation, p.clone())); }
                }
                // The icons found, for the next launch.
                let mut icons_changed = false;
                for p in &projects {
                    let icons = (p.app_icon.clone(), p.logo.clone());
                    if ws.state.project_icons.get(&p.key) != Some(&icons) { ws.state.project_icons.insert(p.key.clone(), icons); icons_changed = true; }
                }
                if icons_changed { ws.save_state(); }
                ws.ws_fresh.insert(wkey, std::time::Instant::now());
                if ws.projects_generation != generation { cx.notify(); return; }
                ws.apply_projects(projects, true, cx);
            });
        }).detach();
    }

    /// A folder as the sidebar can show it right away: what was read of it before, else its name and badge
    /// (the rest fills in when it has been read).
    fn quick_project(&self, path: &Path) -> Project {
        let key = format!("dir:{}", path.display());
        let name = self.state.project_names.get(&key).cloned().unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string()));
        let avatar = Avatar::Badge { text: name.chars().take(1).collect::<String>().to_uppercase(), hue: theme::hue_for(&name) };
        let chosen = self.state.worktree_choice.get(&key).filter(|c| c.is_dir()).cloned();
        let worktree_name = |root: &Path| if root == path { String::new() } else { root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
        if let Some((_, cached)) = self.project_cache.get(&key) {
            let mut p = cached.clone();
            let root = chosen.filter(|c| p.worktrees.iter().any(|w| &w.path == c)).unwrap_or_else(|| path.to_path_buf());
            if root != p.root { p.worktree = worktree_name(&root); p.branch = None; p.root = root; }
            p.name = name; p.avatar = avatar;
            return p;
        }
        let root = chosen.unwrap_or_else(|| path.to_path_buf());
        // Its icons as found last time, while the folder is read again (a file gone since isn't shown).
        let (app_icon, logo) = self.state.project_icons.get(&key).cloned().unwrap_or_default();
        let (app_icon, logo) = (app_icon.filter(|p| p.is_file()), logo.filter(|p| p.is_file()));
        Project { key, avatar, name, worktree: worktree_name(&root), root, branch: None, connections: vec![], error: None, logo, app_icon, worktrees: vec![], can_worktree: false }
    }

    /// Puts a list in the sidebar: sorted as the workspace sorts, then whatever waited for it (a project
    /// chosen before it was loaded, a folder just opened). `loaded`: read in full (not the quick list).
    fn apply_projects(&mut self, mut projects: Vec<Project>, loaded: bool, cx: &mut Context<Self>) {
        sort_projects(&mut projects, self.sort_mode(), &self.state.activity);
        // A hand-made order (dragged in the sidebar) for this workspace.
        self.apply_project_order(&mut projects);
        let before = self.current().map(|p| p.root.clone());
        // The project in front leaving the list (another workspace shown) stays known to `current` even when
        // it wasn't read in full yet.
        if let Some(p) = self.current().filter(|p| !projects.iter().any(|q| q.key == p.key)).cloned() { self.project_cache.entry(p.key.clone()).or_insert((0, p)); }
        self.projects = projects;
        self.rebuild_known();
        // A project of this workspace chosen from the deck or the activity list before it was loaded.
        let pending = self.pending_select.take().filter(|(k, _)| self.projects.iter().any(|p| &p.key == k));
        let prev = match &pending {
            Some((k, _)) => { self.home_after_rebuild = false; self.branch_menu = None; self.expanded.insert(k.clone()); self.selected.replace(k.clone()) }
            None => None,
        };
        if loaded { self.load_goals(cx); }
        // A home tab follows its project's worktree choice, so it never shows an empty page.
        let moved: Vec<(u64, PathBuf)> = self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Home { root, .. } => self.home_project(root).filter(|p| &p.root != root).map(|p| (t.id, p.root.clone())), _ => None }).collect();
        for (id, new_root) in moved { if let Some(TabKind::Home { root, .. }) = self.tabs.iter_mut().find(|t| t.id == id).map(|t| &mut t.kind) { *root = new_root; } }
        if let Some(root) = self.select_after_rebuild.take() {
            if let Some(project) = self.projects.iter().find(|p| p.root == root) { self.selected = Some(project.key.clone()); self.expanded.insert(project.key.clone()); }
        }
        // The project in front stays in front whichever workspace is shown (`current` still knows it); only
        // with none at all does the list's first one come up.
        if self.current().is_none() { self.selected = self.projects.first().map(|p| p.key.clone()); }
        if self.current().map(|p| p.root.clone()) != before { self.refresh_project(cx); }
        // A project that looks selected always has its page open.
        if std::mem::take(&mut self.home_after_rebuild) {
            if let Some((key, root, name)) = self.current().map(|p| (p.key.clone(), p.root.clone(), p.name.clone())) {
                self.expanded.insert(key);
                self.scan_deploys(root.clone(), cx);
                self.open_home(root, name, cx);
            }
        }
        if let Some((key, tab)) = pending { self.bring_to_front(key, tab, prev, cx); }
        cx.notify();
    }

    /// A project whose folder was renamed or moved (in Finder, a terminal, an agent) stays the same project: its place,
    /// name, settings, tabs and terminals go with it. Without this it would leave the list and its terminals would show
    /// in other projects. True when something moved.
    fn follow_moved_folders(&mut self, cx: &mut Context<Self>) -> bool {
        let (mut moves, mut learned): (Vec<(PathBuf, PathBuf)>, bool) = (vec![], false);
        for f in self.folders_of(None) {
            let key = f.display().to_string();
            match crate::moved::stamp(&f) {
                Some(s) => if self.state.folder_ids.get(&key) != Some(&s) { self.state.folder_ids.insert(key, s); learned = true; },
                None if f.exists() => {}
                None => if let Some(to) = self.state.folder_ids.get(&key).and_then(|s| crate::moved::find(&f, s)) { moves.push((f, to)); },
            }
        }
        if moves.is_empty() { if learned { self.save_state(); } return false; }
        // A folder before the ones inside it.
        moves.sort_by_key(|(f, _)| f.as_os_str().len());
        for (from, to) in &moves {
            self.state.projects = self.manual.clone();
            self.state.folder_moved(from, to);
            self.manual = self.state.projects.clone();
            let (a, b) = (from.to_string_lossy().to_string(), to.to_string_lossy().to_string());
            let key = |k: &str| crate::moved::retext(k, &a, &b).unwrap_or_else(|| k.to_string());
            let path = |p: &PathBuf| file_ops::rebase(p, from, to).unwrap_or_else(|| p.clone());
            for t in &mut self.tabs {
                match &mut t.kind {
                    TabKind::Terminal { view, .. } => { let new = path(&view.read(cx).cwd); view.update(cx, |v, _| v.cwd = new); }
                    TabKind::Home { root, .. } => *root = path(root),
                    TabKind::Changes(c) => c.root = path(&c.root),
                    TabKind::Graph(g) => g.root = path(&g.root),
                    TabKind::Diff { path: p, .. } => *p = path(p),
                    TabKind::Deploy(d) => d.dir = path(&d.dir),
                    TabKind::Remote(r) => r.project_root = r.project_root.as_ref().map(&path),
                    _ => {}
                }
            }
            for t in &self.bottom_terms { let new = path(&t.read(cx).cwd); t.update(cx, |v, _| v.cwd = new); }
            for (k, t) in &mut self.closed_tabs {
                *k = k.as_deref().map(&key);
                t.cwd = t.cwd.as_ref().map(&path);
                t.path = t.path.as_ref().map(&path);
                t.project = t.project.as_deref().map(&key);
            }
            for k in self.tab_homes.borrow_mut().values_mut() { *k = key(k); }
            self.last_tab = std::mem::take(&mut self.last_tab).into_iter().map(|(k, v)| (key(&k), v)).collect();
            self.expanded = std::mem::take(&mut self.expanded).iter().map(|k| key(k)).collect();
            self.selected = self.selected.as_deref().map(&key);
            self.project_cache = std::mem::take(&mut self.project_cache).into_iter().map(|(k, (g, mut p))| {
                p.key = key(&p.key);
                p.root = path(&p.root);
                for w in &mut p.worktrees { w.path = path(&w.path); }
                (key(&k), (g, p))
            }).collect();
            for p in &mut self.projects { p.key = key(&p.key); p.root = path(&p.root); for w in &mut p.worktrees { w.path = path(&w.path); } }
            self.running_cmds = std::mem::take(&mut self.running_cmds).into_iter().map(|((d, c), v)| ((path(&d), c), v)).collect();
        }
        // Open files and the tree, and everything saved.
        self.moved_paths(&moves, cx);
        self.known_cache.borrow_mut().clear();
        self.rebuild_known();
        if self.current().is_some_and(|p| moves.iter().any(|(_, to)| p.root.starts_with(to))) { self.refresh_project(cx); }
        true
    }

    /// The current workspace's own id, as in `KnownProject::ws_id`.
    pub(crate) fn current_ws_id(&self) -> String {
        self.local_ws().map(|w| format!("local:{}", w.id)).unwrap_or_default()
    }

    /// Rebuilds `known` from every workspace: the loose folders and the named workspaces. Keys and roots are worked out as `rebuild` does, without reading
    /// anything but whether folders exist; the current workspace's entries take the loaded projects' exact
    /// roots and worktrees, and come first so they win when a folder is in several workspaces.
    pub(crate) fn rebuild_known(&mut self) {
        let wt_choice = &self.state.worktree_choice;
        let cur = self.current_ws_id();
        let mut out: Vec<KnownProject> = vec![];
        let dir = |path: &PathBuf, ws: Option<String>, ws_id: &str, ws_name: &str| -> KnownProject {
            let name = self.state.project_names.get(&format!("dir:{}", path.display())).cloned().unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string()));
            let key = format!("dir:{}", path.display());
            let root = wt_choice.get(&key).filter(|c| c.is_dir()).cloned().unwrap_or_else(|| path.clone());
            let worktrees = if &root == path { vec![] } else { vec![path.clone()] };
            KnownProject { key, avatar: Avatar::Badge { text: name.chars().take(1).collect::<String>().to_uppercase(), hue: theme::hue_for(&name) }, name, root, worktrees, branch: None, ws, ws_id: ws_id.to_string(), ws_name: ws_name.to_string() }
        };
        // "All folders": the loose ones, and every folder while it is the one shown (it lists them all).
        let all = if cur.is_empty() { self.folders_of(None) } else { self.manual.clone() };
        for path in &all {
            if out.iter().any(|k| &k.root == path) || !path.is_dir() { continue; }
            out.push(dir(path, None, "", "All folders"));
        }
        for w in &self.state.workspaces {
            let (choice, start) = (format!("local:{}", w.id), out.len());
            for path in &w.folders {
                if out[start..].iter().any(|k| &k.root == path) || !path.is_dir() { continue; }
                out.push(dir(path, Some(choice.clone()), &choice, &w.name));
            }
        }
        // The loaded projects know their worktree and branch exactly, and the sidebar's order.
        for k in out.iter_mut().filter(|k| k.ws_id == cur) {
            if let Some(p) = self.projects.iter().find(|p| p.key == k.key) {
                k.root = p.root.clone();
                k.worktrees = p.worktrees.iter().map(|w| w.path.clone()).collect();
                k.branch = p.branch.clone();
                k.name = p.name.clone();
            }
        }
        let order = |k: &KnownProject| if k.ws_id != cur { usize::MAX } else { self.projects.iter().position(|p| p.key == k.key).unwrap_or(usize::MAX - 1) };
        out.sort_by_key(order);
        self.known = out;
        self.known_cache.borrow_mut().clear();
    }

    /// The known project containing `path`: the deepest root or worktree, the current workspace's on a tie.
    pub(crate) fn known_of(&self, path: &Path) -> Option<&KnownProject> {
        if let Some(i) = self.known_cache.borrow().get(path) { return i.and_then(|i| self.known.get(i)); }
        let mut best: Option<(usize, usize)> = None;
        for (i, k) in self.known.iter().enumerate() {
            for r in std::iter::once(&k.root).chain(k.worktrees.iter()) {
                let len = r.as_os_str().len();
                if path.starts_with(r) && best.is_none_or(|(b, _)| len > b) { best = Some((len, i)); }
            }
        }
        let i = best.map(|(_, i)| i);
        let mut cache = self.known_cache.borrow_mut();
        // Folders come and go (files opened, agents cd-ing): kept bounded.
        if cache.len() > 4096 { cache.clear(); }
        cache.insert(path.to_path_buf(), i);
        i.and_then(|i| self.known.get(i))
    }

    /// The workspace to switch to for `key`, when it is a project of another workspace only.
    pub(crate) fn other_ws_of(&self, key: &str) -> Option<Option<String>> {
        let cur = self.current_ws_id();
        if self.known.iter().any(|k| k.key == key && k.ws_id == cur) { return None; }
        self.known.iter().find(|k| k.key == key).map(|k| k.ws.clone())
    }

    /// History's All branches: every branch's commits in the graph, or only the checked-out one's.
    pub(crate) fn toggle_history_all(&mut self, cx: &mut Context<Self>) {
        self.state.history_all = !self.state.history_all;
        self.save_state();
        self.refresh_git(cx);
        cx.notify();
    }

    /// Sets the sort of the workspace shown (each keeps its own).
    pub fn set_sort(&mut self, mode: crate::store::SortMode, cx: &mut Context<Self>) {
        let key = self.order_key();
        self.state.ws_sort.insert(key, mode);
        self.sort_menu = false;
        self.save_state();
        self.rebuild(cx);
        cx.notify();
    }

    /// Records use of a project for "Recent activity" sorting.
    pub(crate) fn touch(&mut self, root: Option<PathBuf>) {
        if self.restoring { return; }
        if let Some(root) = root {
            let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
            let fresh = self.state.activity.insert(root.display().to_string(), now) != Some(now);
            self.save_state();
            // Last used: the project moves up now, in place (a sort of a few dozen rows, no rebuild).
            if fresh && self.sort_mode() == crate::store::SortMode::RecentActivity {
                let mut projects = std::mem::take(&mut self.projects);
                sort_projects(&mut projects, crate::store::SortMode::RecentActivity, &self.state.activity);
                self.projects = projects;
            }
        }
    }

    pub fn set_project_filter(&mut self, filter: crate::store::ProjectFilter, cx: &mut Context<Self>) {
        self.state.project_filter = filter;
        self.filter_menu = false;
        self.save_state();
        cx.notify();
    }

    /// Projects the filter keeps, by key; None when it keeps every one. Read once per frame from the tabs
    /// (a handful), never per row.
    pub(crate) fn project_filter_keys(&self, cx: &App) -> Option<HashSet<String>> {
        use crate::store::ProjectFilter;
        let filter = self.state.project_filter;
        let mut keys: HashSet<String> = match filter {
            ProjectFilter::All => return None,
            ProjectFilter::Servers => self.projects.iter().filter(|p| !p.connections.is_empty()).map(|p| p.key.clone()).collect(),
            ProjectFilter::Open | ProjectFilter::Agents => self.tabs.iter()
                .filter(|t| filter == ProjectFilter::Open || matches!(&t.kind, TabKind::Terminal { agent: Some(a), .. } if a != "ssh"))
                .filter_map(|t| self.tab_project(t, cx)).collect(),
        };
        if let Some(k) = &self.selected { keys.insert(k.clone()); }
        Some(keys)
    }

    /// The shown workspace's icon (an emoji chosen for it).
    pub fn workspace_icon(&self) -> Option<String> {
        self.local_ws().and_then(|w| w.icon.clone())
    }

    pub fn set_workspace_icon(&mut self, icon: Option<String>, cx: &mut Context<Self>) {
        let local = self.ws_choice.as_deref().and_then(|c| c.strip_prefix("local:")).map(String::from);
        if let Some(id) = local {
            if let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == id) { w.icon = icon; }
        }
        self.icon_menu = false;
        self.save_state();
        cx.notify();
    }

    pub fn choose_workspace(&mut self, id: Option<String>, cx: &mut Context<Self>) {
        if self.state.workspace != id { self.state.workspace = id.clone(); self.save_state(); }
        self.ws_menu = false;
        if id == self.ws_choice && self.pending_select.is_none() { cx.notify(); return; }
        // Switching keeps the user's place: the project and tab in front stay as they are (only picking a
        // project changes them), and each workspace's list comes back scrolled where it was left.
        self.ws_scroll.insert(self.order_key(), self.sidebar_scroll.offset());
        self.ws_choice = id;
        self.sidebar_scroll.set_offset(self.ws_scroll.get(&self.order_key()).copied().unwrap_or_default());
        self.rebuild_list(true, cx);
        cx.notify();
    }

    /// Opens folders (command line, Open In, Open Folder): adds them to the shown workspace, and selects the first.
    pub fn open_projects(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if paths.is_empty() { return; }
        for path in paths {
            let path = std::fs::canonicalize(&path).unwrap_or(path);
            let path = if path.is_file() { path.parent().map(Path::to_path_buf).unwrap_or(path) } else { path };
            if !path.is_dir() { continue; }
            if self.select_after_rebuild.is_none() { self.select_after_rebuild = Some(path.clone()); }
            let local = self.ws_choice.as_deref().and_then(|c| c.strip_prefix("local:")).map(String::from);
            if let Some(id) = local {
                if let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == id) { if !w.folders.contains(&path) { w.folders.push(path); } }
            } else if self.folders_of(None).contains(&path) {
            } else {
                self.manual.push(path);
                self.state.projects = self.manual.clone();
            }
        }
        self.save_state();
        self.rebuild(cx);
        cx.notify();
    }

    /// The project in front: the selected one. Switching workspaces keeps it in front, so when the workspace
    /// shown doesn't list it, it is still known from when it was loaded (as long as some workspace has it).
    fn current(&self) -> Option<&Project> {
        let k = self.selected.as_ref()?;
        self.projects.iter().find(|p| &p.key == k)
            .or_else(|| self.known.iter().any(|p| &p.key == k).then(|| self.project_cache.get(k).map(|(_, p)| p)).flatten())
    }

    fn refresh_project(&mut self, cx: &mut Context<Self>) {
        self.tree.clear();
        self.tree_loading.clear();
        self.tree_generation += 1;
        self.git_generation += 1;
        self.unpushed = None;
        self.incoming.clear();
        self.git_status = None;
        self.tree_open.clear();
        self.picked.clear();
        self.commit_open = None;
        self.changes.clear();
        self.commits.clear();
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        self.load_tree(root.clone(), cx);
        self.detect_tests(root.clone(), false, cx);
        self.scan_deploys(root.clone(), cx);
        self.watch_project(root, cx);
        self.refresh_git(cx);
    }

    /// Watches the current project's folder for file changes made outside Parcel's own actions (an agent in
    /// another terminal or app, an editor, a build): after a short burst settles, the open folders that changed
    /// are read again and Changes refreshed, at most about once a second. Git's own folder and dependency and
    /// build folders are left out (git's state is watched by `activity_stamp`).
    fn watch_project(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        use notify::Watcher as _;
        if self.fs_watch.as_ref().is_some_and(|(r, _)| *r == root) { return; }
        self.fs_watch = None;
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<PathBuf>();
        let base = root.clone();
        let handler = move |res: notify::Result<notify::Event>| {
            let Ok(ev) = res else { return };
            if matches!(ev.kind, notify::EventKind::Access(_)) { return; }
            for p in ev.paths { if watched_change(&base, &p) { let _ = tx.unbounded_send(p); } }
        };
        let Ok(mut watcher) = notify::recommended_watcher(handler) else { return };
        if watcher.watch(&root, notify::RecursiveMode::Recursive).is_err() { return; }
        self.fs_watch = Some((root.clone(), watcher));
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            while let Some(first) = rx.next().await {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let mut dirs: HashSet<PathBuf> = first.parent().map(Path::to_path_buf).into_iter().collect();
                while let Ok(p) = rx.try_recv() { if let Some(d) = p.parent() { dirs.insert(d.to_path_buf()); } }
                let alive = this.update(cx, |ws, cx| {
                    if ws.current().map(|p| &p.root) != Some(&root) { return; }
                    for d in dirs { if ws.tree.contains_key(&d) { ws.load_tree(d, cx); } }
                    // Parcel's own git job refreshes when it ends.
                    if !ws.git_busy { ws.refresh_git(cx); }
                });
                if alive.is_err() { break; }
                cx.background_executor().timer(std::time::Duration::from_millis(800)).await;
            }
        }).detach();
    }

    fn refresh_git(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        if self.git_scan_active { self.git_scan_pending = true; return; }
        self.git_scan_active = true;
        self.project_refreshes += 1;
        self.git_generation += 1; let generation = self.git_generation;
        // The branch commits are compared with: the one chosen in the bottom bar, else the default branch.
        let base_choice = self.state.base_branch.get(&root.display().to_string()).cloned();
        let all_branches = self.state.history_all;
        // The repository's main folder and the worktrees known now: a worktree added or removed from outside
        // (an agent's `git worktree add`) is noticed here and the sidebar rebuilt.
        let main_root = self.current().and_then(|p| p.key.strip_prefix("dir:").map(PathBuf::from)).unwrap_or_else(|| root.clone());
        // With their branches: a branch switched in a worktree (or in this folder) shows in the sidebar too.
        let known_wts: Vec<git::Worktree> = self.current().map(|p| p.worktrees.clone()).unwrap_or_default();
        let known_branch: Option<String> = self.current().and_then(|p| p.branch.clone());
        let known_conns: Vec<Connection> = self.current().map(|p| p.connections.clone()).unwrap_or_default();
        // Servers of this project that track uploads, to work out what each is missing.
        let marked: Vec<(String, Connection, crate::store::UploadMark)> = self.current().map(|p| p.connections.iter().filter_map(|c| {
            let key = upload_key(c, &root);
            self.state.upload_marks.get(&key).map(|m| (key, c.clone(), m.clone()))
        }).collect()).unwrap_or_default();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let base = base_choice;
            let (status_changes, commits, (unpushed, incoming), hidden, default, stats, (committed, behind, merged), pending, wts_changed) = cx.background_spawn(async move {
                let sc = git::status_and_changes(&r);
                let mut wts: Vec<git::Worktree> = git::worktrees(&main_root);
                if wts.len() < 2 { wts.clear(); }
                // Connection files edited from outside (an agent writing sftp.json) are noticed the same way.
                let conns_changed = load_connections(&r).0 != known_conns;
                let branch_now = sc.as_ref().ok().map(|(s, _)| s.branch.clone());
                let wts_changed = wts != known_wts || conns_changed || branch_now.is_some_and(|b| b != known_branch);
                let (stats, hidden) = sc.as_ref().map(|(_, changes)| git::line_stats_and_hidden(&r, changes)).unwrap_or_default();
                let default = git::default_branch(&r);
                let committed = git::committed_commits(&r, base.as_deref().unwrap_or(&default));
                let behind = git::behind_base(&r, base.as_deref().unwrap_or(&default));
                let merged = sc.as_ref().ok().and_then(|(s, _)| s.branch.clone()).is_some_and(|b| git::merged_into(&r, &b, base.as_deref().unwrap_or(&default)));
                let uncommitted: Vec<git::Change> = sc.as_ref().map(|(_, c)| c.clone()).unwrap_or_default();
                let pending: HashMap<String, PendingUpload> = marked.iter().map(|(k, c, m)| (k.clone(), pending_for(&r, c, m, &uncommitted))).collect();
                (sc, if all_branches { git::log_all(&r, 150) } else { git::log(&r, 100) }.unwrap_or_default(), (git::unpushed(&r), git::incoming(&r, 50)), hidden, default, stats, (committed, behind, merged), pending, wts_changed)
            }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.project_refreshes -= 1;
                ws.git_scan_active = false;
                // The check after an agent's turn is done: if nothing is left to ship, "No changes" shows briefly.
                if std::mem::take(&mut ws.ship_checking) {
                    ws.ship_quiet = Some(std::time::Instant::now());
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(3200)).await;
                        let _ = this.update(cx, |ws, cx| { ws.ship_quiet = None; cx.notify(); });
                    }).detach();
                }
                if ws.git_generation == generation && ws.current().map(|p| &p.root) == Some(&root) {
                    match status_changes { Ok((status, changes)) => { ws.git_status = Some(status); ws.changes = changes; }, Err(_) => { ws.git_status = None; ws.changes.clear(); } }
                    if ws.git_status.is_some() { ws.announce_incoming(&root, &incoming, cx); }
                    // The Commit Graph of this project follows a commit, reset, pull or push (not every file edit).
                    let moved = ws.commits.len() != commits.len() || ws.commits.iter().zip(&commits).any(|(a, b)| a.hash != b.hash || a.refs != b.refs) || ws.unpushed != unpushed;
                    if moved {
                        let graphs: Vec<u64> = ws.tabs.iter().filter(|t| matches!(&t.kind, TabKind::Graph(g) if g.root == root)).map(|t| t.id).collect();
                        for id in graphs { ws.load_graph(id, cx); }
                    }
                    ws.commits = commits; ws.unpushed = unpushed; ws.incoming = incoming; ws.hidden_counts = hidden; ws.default_branch = Some(default); ws.line_stats = stats; ws.committed = committed; ws.behind_base = behind; ws.branch_merged = merged; ws.pending_uploads = pending;
                    if wts_changed { ws.rebuild(cx); }
                    // A worktree still on its temporary branch whose first commits are in: named from them, so it gets
                    // named whatever agent works there (the first prompt names it sooner with Claude Code).
                    if !ws.committed.is_empty() {
                        let subjects: Vec<String> = ws.committed.iter().rev().take(5).map(|c| c.subject.clone()).collect();
                        ws.name_worktree(root.clone(), format!("The work so far, as commit messages:\n{}", subjects.join("\n")), String::new(), cx);
                    }
                    ws.reload_changes_tabs(cx);
                    ws.refresh_github(false, cx);
                }
                if std::mem::take(&mut ws.git_scan_pending) { ws.refresh_git(cx); }
                cx.notify();
            });
        }).detach();
    }

    /// Opens History's search box in place of its range picker; it closes when emptied and left, or with ✕.
    /// The Files tab's search: a box in place of the Recent row, looking through every file of the project
    /// (read once, in the background) by any part of its relative path.
    pub(crate) fn open_files_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.files_search { input.update(cx, |s, cx| s.focus(window, cx)); return; }
        let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder("Search files"));
        cx.subscribe_in(&input, window, |ws, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::Blur => if input.read(cx).value().is_empty() { ws.files_search = None; cx.notify(); },
            _ => {}
        }).detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        self.files_search = Some(input);
        self.index_files(cx);
        cx.notify();
    }

    /// Reads the project's file list for the Files search, unless this project's is already there.
    fn index_files(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        if self.files_indexing || self.files_index.as_ref().is_some_and(|(r, _)| *r == root) { return; }
        self.files_indexing = true;
        cx.spawn(async move |this, cx| {
            let scan_root = root.clone();
            let files = cx.background_spawn(async move {
                let mut v: Vec<(PathBuf, String)> = crate::local::walk(&scan_root, 20000).into_iter()
                    .map(|p| { let rel = p.strip_prefix(&scan_root).unwrap_or(&p).display().to_string().to_lowercase(); (p, rel) }).collect();
                v.sort_by(|a, b| a.1.cmp(&b.1));
                v
            }).await;
            let _ = this.update(cx, |ws, cx| { ws.files_index = Some((root, std::rc::Rc::new(files))); ws.files_indexing = false; cx.notify(); });
        }).detach();
    }

    /// The files the Files search matches: every word of the query somewhere in the relative path, up to 300.
    pub(crate) fn files_search_hits(&self, query: &str) -> Vec<PathBuf> {
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_owned).collect();
        let root = self.current().map(|p| p.root.clone());
        let Some((_, index)) = self.files_index.as_ref().filter(|(r, _)| Some(r) == root.as_ref()) else { return vec![] };
        // Matches in the name itself come first, then those only in the folder.
        let mut hits: Vec<(bool, &PathBuf)> = index.iter().filter(|(_, rel)| words.iter().all(|w| rel.contains(w.as_str())))
            .map(|(p, rel)| { let name = rel.rsplit('/').next().unwrap_or(rel); (words.iter().any(|w| name.contains(w.as_str())), p) }).collect();
        hits.sort_by_key(|(in_name, _)| !*in_name);
        hits.into_iter().take(300).map(|(_, p)| p.clone()).collect()
    }

    /// Remembers a file opened in this project for the Files tab's Recent section.
    fn note_recent_file(&mut self, path: &Path) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        if !path.starts_with(&root) { return; }
        let list = self.state.recent_files.entry(root.display().to_string()).or_default();
        let s = path.display().to_string();
        list.retain(|p| *p != s);
        list.insert(0, s);
        list.truncate(12);
        self.save_state();
    }

    /// The project's recently opened files that still exist, newest first.
    pub(crate) fn recent_files(&self) -> Vec<PathBuf> {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return vec![] };
        self.state.recent_files.get(&root.display().to_string()).into_iter().flatten().map(PathBuf::from).filter(|p| p.is_file()).collect()
    }

    pub(crate) fn open_history_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(input) = &self.history_search { input.update(cx, |s, cx| s.focus(window, cx)); return; }
        let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder("Search commits"));
        cx.subscribe_in(&input, window, |ws, input, ev: &InputEvent, _, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::Blur => if input.read(cx).value().is_empty() { ws.history_search = None; cx.notify(); },
            _ => {}
        }).detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        self.history_search = Some(input);
        cx.notify();
    }

    /// A short toast when a fetch brings commits on the upstream that this project hadn't seen yet (not on the
    /// first look at a project: those are in History's "new on" group already).
    fn announce_incoming(&mut self, root: &Path, incoming: &[Commit], cx: &mut Context<Self>) {
        // Per upstream: switching to a branch that is behind isn't news. No status, nothing recorded.
        let Some(upstream) = self.git_status.as_ref().and_then(|s| s.upstream.clone()) else { return };
        let hashes: HashSet<String> = incoming.iter().map(|c| c.hash.clone()).collect();
        let Some(seen) = self.incoming_seen.insert(format!("{}|{upstream}", root.display()), hashes.clone()) else { return };
        let new = hashes.difference(&seen).count();
        if new == 0 { return; }
        crate::ui::toast(format!("{new} new commit{} on {upstream}. Pull them from History.", if new == 1 { "" } else { "s" }), cx);
    }

    /// Clicking a project selects it and toggles its connection list sidebar.
    /// Clicking a project selects it and expands it; clicking it again collapses it.
    /// Asks the sidebar to scroll to a project's row, or to the row of the worktree `cwd` is in.
    pub(crate) fn reveal_in_sidebar(&mut self, key: &str, cwd: Option<&Path>) {
        // A project folded on purpose stays folded: its worktrees' rows aren't there, so its own row is shown.
        let wt = cwd.filter(|_| self.expanded.contains(key)).and_then(|c| self.projects.iter().find(|p| p.key == key)
            .and_then(|p| p.worktrees.iter().filter(|w| !w.main && c.starts_with(&w.path)).max_by_key(|w| w.path.as_os_str().len()))
            .map(|w| format!("wt:{}", w.path.display())));
        self.reveal_sidebar.set(Some((wt.unwrap_or_else(|| format!("project:{key}")), 4)));
    }

    pub fn select_project(&mut self, key: String, cx: &mut Context<Self>) {
        let changed = self.selected.as_ref() != Some(&key);
        if changed { self.reveal_in_sidebar(&key, None); }
        // Choosing a project in the sidebar leaves the grid: the project's page comes up, as it would without it.
        if self.deck_grid { self.deck_grid = false; self.focus_terminal.set(true); }
        if let Some((root, name)) = self.projects.iter().find(|p| p.key == key).map(|p| (p.root.clone(), p.name.clone())) {
            self.scan_deploys(root.clone(), cx);
            // Back to the project's own tab when it has one, so its agent terminal isn't lost behind the home page.
            let visible = self.tabs_of(Some(&key), cx);
            let back = if !changed { None }
                else if self.active_tab.is_some_and(|id| visible.contains(&id)) { self.active_tab }
                else { self.front_tab_of(&key, &visible, cx) };
            match back {
                Some(id) => { self.welcome_open = false; self.settings_page = None; self.active_tab = Some(id); self.last_tab.insert(key.clone(), id); self.reveal_tab.set(true); }
                None => self.open_home(root, name, cx),
            }
        }
        if !changed {
            if !self.expanded.remove(&key) { if let Some(root) = self.projects.iter().find(|p| p.key == key).map(|p| p.root.clone()) { self.scan_deploys(root, cx); } self.expanded.insert(key); }
        } else {
            self.expanded.insert(key.clone());
            self.selected = Some(key);
            self.branch_menu = None;
            self.refresh_project(cx);
        }
        cx.notify();
    }

    fn toggle_expanded(&mut self, key: String, cx: &mut Context<Self>) {
        if !self.expanded.remove(&key) {
            if let Some(root) = self.projects.iter().find(|p| p.key == key).map(|p| p.root.clone()) { self.scan_deploys(root, cx); }
            self.expanded.insert(key);
        }
        cx.notify();
    }

    pub fn reload_connections(&mut self, cx: &mut Context<Self>) {
        self.reload_projects_impl(cx);
    }

    fn reload_projects(&mut self, cx: &mut Context<Self>) {
        // Keep the spinner up long enough to be seen; a refresh often finishes in a few milliseconds.
        self.refresh_spin_until = Some(std::time::Instant::now() + std::time::Duration::from_millis(800));
        cx.notify();
        if self.project_refreshes == 0 { self.reload_projects_impl(cx); }
    }

    fn reload_projects_impl(&mut self, cx: &mut Context<Self>) {
        self.project_refreshes += 1;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let globals = cx.background_spawn(async { config::load_global() }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.project_refreshes = ws.project_refreshes.saturating_sub(1);
                match globals {
                    Ok(globals) => { ws.globals = globals; ws.globals_error = None; }
                    Err(error) => ws.globals_error = Some(error.to_string()),
                }
                ws.rebuild(cx);
                ws.refresh_project(cx);
                cx.notify();
            });
        }).detach();
    }

    fn open_folder(&mut self, cx: &mut Context<Self>) { self.prompt_folders(false, "Open Project", cx); }

    /// Opens the system folder picker and adds what it returns. The picker takes a moment to appear, so the
    /// button that asked shows a spinner until it comes back, and a second click meanwhile is ignored.
    pub(crate) fn prompt_folders(&mut self, multiple: bool, title: &str, cx: &mut Context<Self>) {
        if self.folder_prompt { return; }
        self.folder_prompt = true;
        cx.notify();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple, prompt: Some(title.into()) });
        cx.spawn(async move |this, cx| {
            let picked = rx.await;
            let _ = this.update(cx, |ws, cx| {
                ws.folder_prompt = false;
                cx.notify();
                if let Ok(Ok(Some(paths))) = picked { ws.open_projects(paths, cx); }
            });
        }).detach();
    }

    fn load_tree(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !self.tree_loading.insert(dir.clone()) { return; }
        let generation = self.tree_generation;
        cx.spawn(async move |this, cx| {
            let d = dir.clone(); let entries = cx.background_spawn(async move { local::list(&d) }).await;
            let _ = this.update(cx, |ws, cx| {
                if ws.tree_generation != generation { return; }
                ws.tree_loading.remove(&dir); ws.tree.insert(dir, entries); cx.notify();
            });
        }).detach();
    }

    /// Moves local files or folders to the Trash (Recycle Bin on Windows), together with the other picked
    /// items when the clicked one is picked, then reloads their folders. Recoverable, so no confirmation.
    pub(crate) fn trash_local(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let mut paths = paths;
        if paths.iter().any(|p| self.picked.contains(p)) { paths = self.picked.iter().cloned().collect(); }
        cx.spawn(async move |this, cx| {
            let p2 = paths.clone();
            let result = cx.background_spawn(async move { trash::delete_all(&p2) }).await;
            let _ = this.update(cx, |ws, cx| {
                match result {
                    Ok(()) => {
                        let n = paths.len();
                        crate::ui::toast(if n == 1 { format!("Moved \"{}\" to the Trash", paths[0].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default()) } else { format!("Moved {n} items to the Trash") }, cx);
                        for p in &paths { ws.picked.remove(p); }
                        let parents: HashSet<PathBuf> = paths.iter().filter_map(|p| p.parent().map(Path::to_path_buf)).collect();
                        // The rows go at once; the folder is read again behind them (it never shows empty meanwhile).
                        for dir in parents { if let Some(list) = ws.tree.get_mut(&dir) { list.retain(|e| !paths.contains(&e.path)); } ws.load_tree(dir, cx); }
                        ws.files_index = None;
                        ws.refresh_git(cx);
                    }
                    Err(e) => crate::ui::toast(format!("Couldn't move to the Trash: {e}"), cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Shows a file or folder in the Files tab: the panel and the tab come up, every folder above it opens
    /// (read if needed), and its row scrolls into view.
    pub(crate) fn reveal_in_files(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        if !path.starts_with(&root) { return; }
        self.settings_page = None;
        if self.state.layout.right_hidden { self.state.layout.right_hidden = false; self.right_peek = false; self.save_state(); }
        self.right_tab = RightTab::Files;
        self.files_search = None;
        let mut dir = path.parent().map(Path::to_path_buf);
        while let Some(d) = dir {
            if !d.starts_with(&root) || d == root { break; }
            if !self.tree.contains_key(&d) { self.load_tree(d.clone(), cx); }
            self.tree_open.insert(d.clone());
            dir = d.parent().map(Path::to_path_buf);
        }
        if path.is_dir() { if !self.tree.contains_key(&path) { self.load_tree(path.clone(), cx); } self.tree_open.insert(path.clone()); }
        self.files_selected = Some(path.clone());
        *self.files_reveal.borrow_mut() = Some((path.clone(), None));
        // A few frames to settle in; a row that never shows (an ignored file) stops being looked for.
        cx.spawn(async move |this, cx| {
            for ms in [60u64, 160, 350, 5000] {
                cx.background_executor().timer(std::time::Duration::from_millis(ms)).await;
                let gone = this.update(cx, |ws, cx| {
                    if ms == 5000 && ws.files_reveal.borrow().as_ref().is_some_and(|(p, _)| *p == path) { *ws.files_reveal.borrow_mut() = None; }
                    cx.notify();
                }).is_err();
                if gone { break; }
            }
        }).detach();
        cx.notify();
    }

    pub(crate) fn toggle_dir(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        if !self.tree_open.remove(&dir) {
            if !self.tree.contains_key(&dir) { self.load_tree(dir.clone(), cx); }
            self.tree_open.insert(dir);
        }
        cx.notify();
    }

    fn toggle_pick(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        if !self.picked.remove(&path) { self.picked.insert(path); }
        cx.notify();
    }

    fn toggle_commit(&mut self, hash: String, cx: &mut Context<Self>) {
        if self.commit_open.as_ref() == Some(&hash) { self.commit_open = None; cx.notify(); return; }
        self.commit_open = Some(hash.clone());
        self.commit_files.clear();
        self.commit_message.clear();
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        cx.spawn(async move |this, cx| {
            let h = hash.clone();
            let (files, message) = cx.background_spawn(async move { (git::commit_files(&root, &h).unwrap_or_default(), git::commit_message(&root, &h).unwrap_or_default()) }).await;
            let _ = this.update(cx, |ws, cx| { if ws.commit_open.as_ref() == Some(&hash) { ws.commit_files = files; ws.commit_message = message; cx.notify(); } });
        }).detach();
        cx.notify();
    }

    // ───────────────────────────── tabs ─────────────────────────────

    fn tab(&self, id: u64) -> Option<&Tab> { self.tabs.iter().find(|t| t.id == id) }
    fn active(&self) -> Option<&Tab> { self.active_tab.and_then(|id| self.tab(id)) }

    /// Escape at the workspace: closes the topmost thing open over the window (the deck grid, a menu or popup,
    /// the settings page) and says whether it did. When nothing was open the key belongs to whatever has focus,
    /// a terminal above all: Esc interrupts Claude Code and Codex, leaves insert mode in vim, and a second Esc
    /// clears Claude Code's input, so the caller lets it go on (`cx.propagate()`) instead of swallowing it.
    pub(crate) fn close_overlay(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.deck_grid { self.deck_grid = false; self.refocus(window, cx); return true; }
        let menus = self.ws_menu || self.sort_menu || self.icon_menu || self.project_menu.is_some() || self.worktree_menu.is_some() || self.global_menu.is_some()
            || self.updates_open || self.app_update_open || self.new_menu || self.view_menu || self.open_in_menu || self.transfers_open || self.activity_open
            || self.more_menu || self.usage_open || self.branch_menu.is_some() || self.ship_menu || (self.project_picker.is_some() && self.picker_pinned);
        if menus {
            // Menus leave focus where it was; the branch menu and the pinned project picker hold a text field,
            // so closing those hands the keyboard back.
            let had_input = self.branch_menu.is_some() || (self.project_picker.is_some() && self.picker_pinned);
            self.ws_menu = false; self.sort_menu = false; self.icon_menu = false; self.project_menu = None; self.worktree_menu = None; self.global_menu = None;
            self.updates_open = false; self.app_update_open = false; self.new_menu = false; self.view_menu = false; self.open_in_menu = false; self.transfers_open = false;
            self.activity_open = false; self.more_menu = false; self.usage_open = false; self.branch_menu = None; self.ship_menu = false;
            if self.picker_pinned { self.project_picker = None; }
            if had_input { self.refocus(window, cx); } else { cx.notify(); }
            return true;
        }
        if self.settings_page.is_some() { self.toggle_settings(window, cx); return true; }
        false
    }

    /// Gives the keyboard back after a popup, palette, menu or page closes: the workspace takes focus, and when
    /// the active tab is a terminal shown as such (not as chat), the terminal gets it on the next frame, so the
    /// next key typed reaches the program running there.
    pub(crate) fn refocus(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.focus.focus(window, cx);
        if let Some(Tab { id, kind: TabKind::Terminal { .. } }) = self.active() { if self.chat_tabs.contains_key(id) { self.focus_chat.set(true); } else { self.focus_terminal.set(true); } }
        cx.notify();
    }
    fn remote_mut(&mut self, id: u64) -> Option<&mut RemoteTab> { self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| match &mut t.kind { TabKind::Remote(r) => Some(r), _ => None }) }
    fn remote(&self, id: u64) -> Option<&RemoteTab> { self.tab(id).and_then(|t| match &t.kind { TabKind::Remote(r) => Some(r), _ => None }) }

    /// The connected remote tab that uploads go to: the active one, else the last connected remote tab.
    /// Only a server of the current project: never another project's open connection.
    fn upload_target(&self) -> Option<u64> {
        let root = self.current().map(|p| p.root.clone())?;
        let ours = |r: &RemoteTab| r.project_root.as_ref() == Some(&root);
        if let Some(Tab { id, kind: TabKind::Remote(r) }) = self.active() { if r.status == Status::Connected && ours(r) { return Some(*id); } }
        if let Some(Tab { kind: TabKind::File(FileTab { origin: FileOrigin::Remote { tab, .. }, .. }), .. }) = self.active() { if self.remote(*tab).is_some_and(|r| ours(r)) { return Some(*tab); } }
        self.tabs.iter().rev().find(|t| matches!(&t.kind, TabKind::Remote(r) if r.status == Status::Connected && ours(r))).map(|t| t.id)
    }

    /// The current project has somewhere to upload to: servers of its own, or a connection opened for it.
    pub(crate) fn can_upload(&self) -> bool {
        let Some(project) = self.current() else { return false };
        !project.connections.is_empty() || self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Remote(r) if r.project_root.as_ref() == Some(&project.root)))
    }

    pub fn open_tab(&mut self, conn: Connection, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Remote(r) if r.conn.id == conn.id)).map(|t| t.id) {
            self.reveal_tab.set(true);
            self.settings_page = None;
            self.activate_tab(id, cx);
            return;
        }
        let project_root = match &conn.source { config::Source::Project { root, .. } => Some(root.clone()), _ => self.current().map(|p| p.root.clone()) };
        if let Some(root) = &project_root { self.select_root(root, cx); }
        self.touch(project_root.clone());
        let id = self.next_id;
        self.next_id += 1;
        let cwd = conn.remote_path.clone();
        self.tabs.push(Tab { id, kind: TabKind::Remote(RemoteTab { conn, project_root, status: Status::Connecting, connect_generation: 0, list_generation: 0, search_generation: 0, session: None, creds: Credentials::default(), cwd, entries: vec![], selected: HashSet::new(), anchor: None, loading: false, list_error: None, sort: (0, true), filter: None, filter_open: false, search: None }) });
        self.active_tab = Some(id); self.reveal_tab.set(true);
        self.settings_page = None;
        self.connect(id, cx);
        cx.notify();
    }

    /// The tabs that live in a worktree's folder (a terminal started there, a file, diff, changes or home page of
    /// it): what is left without a home once the folder is deleted.
    fn tabs_under(&self, dirs: &[PathBuf], cx: &App) -> Vec<u64> {
        self.tabs.iter().filter(|t| self.tab_root(t, cx).is_some_and(|r| under_any(&r, dirs))).map(|t| t.id).collect()
    }

    /// What deleting a worktree would end among its open tabs: how many there are, how many agents are at work in
    /// them and how many files have edits not yet saved. Said in the question before it is asked.
    fn worktree_tab_summary(&self, dirs: &[PathBuf], cx: &App) -> (usize, usize, usize) {
        let ids = self.tabs_under(dirs, cx);
        let (mut working, mut unsaved) = (0, 0);
        for t in self.tabs.iter().filter(|t| ids.contains(&t.id)) {
            match &t.kind {
                TabKind::Terminal { view, agent, .. } if agent.is_some() && view.read(cx).busy => working += 1,
                TabKind::File(f) if f.save.dirty() => unsaved += 1,
                _ => {}
            }
        }
        (ids.len(), working, unsaved)
    }

    /// Closes the tabs of a worktree that was just deleted. They would otherwise fall into the main folder's row,
    /// mixed with its own tabs, with their terminals in a folder that no longer exists. No questions asked here (the
    /// deletion's own said what closes, and saving into the deleted folder would only recreate it), and they are not
    /// offered back by "Reopen closed tab": there is no folder to reopen them in.
    fn close_tabs_under(&mut self, dirs: &[PathBuf], cx: &mut Context<Self>) {
        for id in self.tabs_under(dirs, cx) { self.close_tab(id, cx); }
        self.closed_tabs.retain(|(_, t)| !t.cwd.iter().chain(t.path.iter()).any(|p| under_any(p, dirs)));
        let tabs: HashSet<u64> = self.tabs.iter().map(|t| t.id).collect();
        self.last_tab.retain(|_, id| tabs.contains(id));
    }

    fn close_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(pos) = self.tabs.iter().position(|t| t.id == id) {
            if let Some(saved) = self.saved_tab(&self.tabs[pos], cx) {
                let project = self.tab_project(&self.tabs[pos], cx);
                self.closed_tabs.push((project, saved));
                if self.closed_tabs.len() > 30 { self.closed_tabs.remove(0); }
            }
            let tab = self.tabs.remove(pos);
            self.forget_reviews(id);
            if let TabKind::Remote(RemoteTab { session: Some(s), .. }) = tab.kind { cx.background_spawn(remote::run(async move { s.close().await; Ok(()) })).detach(); }
            // The next tab comes from the ones this project shows, not from other projects' tabs.
            if self.active_tab == Some(id) {
                let visible = self.visible_tabs(cx);
                let vpos = visible.iter().position(|v| self.tabs.iter().position(|t| t.id == *v).unwrap_or(0) >= pos).unwrap_or(visible.len());
                self.active_tab = visible.get(vpos.min(visible.len().saturating_sub(1))).copied();
            }
        }
        self.sync_terminals(cx);
        cx.notify();
    }

    /// Moves an agent's tab to another project: its conversation goes along (see `resume::move_conversation`)
    /// and the agent continues it there, in a tab of that project, which comes to the front.
    pub(crate) fn move_tab_to_project(&mut self, id: u64, to: PathBuf, cx: &mut Context<Self>) {
        let Some(tab) = self.tab(id) else { return };
        let TabKind::Terminal { view, .. } = &tab.kind else { return };
        if view.read(cx).busy { crate::ui::toast("The agent is working · move it once it has finished", cx); return; }
        let Some(saved) = self.saved_tab(tab, cx) else { return };
        let Some(agent) = saved_agent(&saved).map(String::from) else { return };
        self.close_tab(id, cx);
        // Not offered back where it was: the conversation lives in the other project now.
        self.closed_tabs.pop();
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let (agent2, session, dest) = (agent.clone(), saved.session.clone(), to.clone());
            let moved = cx.background_spawn(async move {
                // The agent writes its last lines as it exits.
                std::thread::sleep(std::time::Duration::from_millis(400));
                match &session { Some(id) => crate::resume::move_conversation(&agent2, id, &dest), None => Ok(false) }
            }).await;
            upd(&this, handle, cx, move |ws, window, cx| {
                let resume = |id: String, cwd: PathBuf| ResumePlan { args: vec!["--resume".into(), id.clone()], session: Some(id), cwd };
                let plan = match moved {
                    Ok(true) => saved.session.clone().map(|id| resume(id, to.clone())),
                    // No conversation yet: the agent starts there afresh.
                    Ok(false) => None,
                    // It stays where it was, continuing as before.
                    Err(e) => {
                        crate::ui::toast(format!("Could not move the conversation: {e}"), cx);
                        let from = saved.cwd.clone().unwrap_or_else(|| to.clone());
                        saved.session.clone().map(|id| resume(id, from))
                    }
                };
                let mut saved = saved;
                let at = match &plan { Some(p) => p.cwd.clone(), None => to.clone() };
                saved.cwd = Some(at.clone());
                ws.select_root(&at, cx);
                ws.restore_tab_inner(&saved, plan, window, cx);
                cx.notify();
            });
        }).detach();
    }

    /// Whether this project has a closed tab to reopen.
    pub(crate) fn can_reopen_tab(&self) -> bool { self.closed_tabs.iter().any(|(k, _)| k.is_none() || k == &self.selected) }

    /// Opens the project's most recently closed tab again: a file, page or connection as it was, a shell in its
    /// folder, an agent continuing its conversation.
    pub(crate) fn reopen_closed_tab(&mut self, cx: &mut Context<Self>) {
        let Some(i) = self.closed_tabs.iter().rposition(|(k, _)| k.is_none() || k == &self.selected) else { return };
        let (_, saved) = self.closed_tabs.remove(i);
        let jobs = resume_jobs(std::iter::once(&saved));
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let plans = cx.background_spawn(async move { plan_resumes(jobs) }).await;
            upd(&this, handle, cx, move |ws, window, cx| {
                let (before, active) = (ws.tabs.len(), ws.active_tab);
                ws.restore_tab(&saved, plans.into_iter().next().flatten(), window, cx);
                // A connection comes back idle and in the background: bring it to the front like the others.
                if ws.tabs.len() > before && ws.active_tab == active { if let Some(id) = ws.tabs.last().map(|t| t.id) { ws.activate_tab(id, cx); } }
                if ws.tabs.len() == before && ws.active_tab == active { crate::ui::toast("That tab's file or folder is gone.", cx); }
                cx.notify();
            });
        }).detach();
    }

    pub fn connect(&mut self, id: u64, cx: &mut Context<Self>) {
        let handle = self.window;
        let trusted_for = |c: &Connection, s: &State| s.known_hosts.get(&remote::host_id(c)).cloned();
        let Some(tab) = self.remote(id) else { return };
        let trusted = trusted_for(&tab.conn, &self.state);
        let Some(tab) = self.remote_mut(id) else { return };
        tab.status = Status::Connecting;
        tab.connect_generation += 1; let generation = tab.connect_generation;
        tab.list_generation += 1; tab.search_generation += 1;
        tab.loading = false; tab.search = None;
        let (conn, creds) = (tab.conn.clone(), tab.creds.clone());
        cx.spawn(async move |this, cx| {
            let result = remote::run(async move { Ok(remote::connect(conn, creds, trusted).await) }).await;
            let _ = upd(&this, handle, cx, move |ws, window, cx| {
                if ws.remote(id).is_some_and(|t| t.connect_generation == generation) { ws.on_connected(id, result, window, cx); }
                else if let Ok(Ok(session)) = result { cx.background_spawn(remote::run(async move { session.close().await; Ok(()) })).detach(); }
            });
        }).detach();
        cx.notify();
    }

    fn on_connected(&mut self, id: u64, result: anyhow::Result<Result<Session, ConnectError>>, window: &mut Window, cx: &mut Context<Self>) {
        let result = result.unwrap_or_else(|e| Err(ConnectError::Failed(e.to_string())));
        let Some(tab) = self.remote_mut(id) else { return };
        match result {
            Ok(session) => {
                tab.status = Status::Connected;
                if tab.cwd.is_empty() || tab.cwd == "." { tab.cwd = session.home.clone(); }
                if let Some(old) = tab.session.replace(session) { cx.background_spawn(remote::run(async move { old.close().await; Ok(()) })).detach(); }
                let cwd = tab.cwd.clone();
                self.navigate(id, cwd, cx);
                if let Some((tab_id, files)) = self.pending_upload.take() {
                    if tab_id == id { self.active_tab = Some(id); self.reveal_tab.set(true); self.start_upload(files, window, cx); } else { self.pending_upload = Some((tab_id, files)); }
                }
                if let Some((tab_id, entries)) = self.pending_download.take() {
                    if tab_id == id { self.download_entries(id, entries, window, cx); } else { self.pending_download = Some((tab_id, entries)); }
                }
            }
            Err(ConnectError::UnknownHostKey { host, fingerprint }) => { tab.status = Status::Failed("Host key not trusted yet".into()); dialogs::host_key(self, id, host, fingerprint, window, cx); }
            Err(ConnectError::NeedPassword) => { tab.status = Status::Failed("Password required".into()); dialogs::secret(self, id, false, window, cx); }
            Err(ConnectError::NeedPassphrase) => { tab.status = Status::Failed("Key passphrase required".into()); dialogs::secret(self, id, true, window, cx); }
            Err(e) => tab.status = Status::Failed(e.to_string()),
        }
        cx.notify();
    }

    pub fn trust_host(&mut self, id: u64, host: String, fingerprint: String, cx: &mut Context<Self>) {
        self.state.known_hosts.insert(host, fingerprint);
        self.save_state();
        self.connect(id, cx);
    }

    pub fn forget_host(&mut self, id: u64, cx: &mut Context<Self>) {
        if let Some(t) = self.remote(id) { let h = remote::host_id(&t.conn); self.state.known_hosts.remove(&h); self.save_state(); }
        self.connect(id, cx);
    }

    pub fn set_secret(&mut self, id: u64, passphrase: bool, value: String, cx: &mut Context<Self>) {
        if let Some(t) = self.remote_mut(id) { if passphrase { t.creds.passphrase = Some(value); } else { t.creds.password = Some(value); } }
        self.connect(id, cx);
    }

    pub fn navigate(&mut self, id: u64, path: String, cx: &mut Context<Self>) {
        let Some(tab) = self.remote_mut(id) else { return };
        let Some(session) = tab.session.clone() else { return };
        tab.loading = true;
        tab.list_error = None;
        tab.list_generation += 1; let generation = tab.list_generation;
        tab.search_generation += 1; tab.search = None;
        let p = path.clone();
        cx.spawn(async move |this, cx| {
            let result = remote::run(async move { session.list(p).await }).await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(tab) = ws.remote_mut(id) {
                    if tab.list_generation != generation { return; }
                    tab.loading = false;
                    match result {
                        Ok(entries) => { tab.cwd = path; tab.entries = entries; tab.selected.clear(); tab.anchor = None; }
                        Err(e) => tab.list_error = Some(format!("{e:#}")),
                    }
                }
                let folders_first = ws.state.settings.browser_folders_first;
                if let Some(tab) = ws.remote_mut(id) { sort_entries(tab, folders_first); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn click_entry(&mut self, id: u64, index: usize, ev: &ClickEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = ev.modifiers();
        let Some(tab) = self.remote_mut(id) else { return };
        let Some(entry) = tab.entries.get(index).cloned() else { return };
        if ev.click_count() >= 2 {
            if entry.is_dir { self.navigate(id, entry.path, cx); } else { self.open_remote_file(id, entry, window, cx); }
            return;
        }
        if m.shift && tab.anchor.is_some() {
            let a = tab.anchor.unwrap_or(index);
            let (lo, hi) = (a.min(index), a.max(index));
            tab.selected = tab.entries[lo..=hi].iter().map(|e| e.path.clone()).collect();
        } else if m.secondary() {
            if !tab.selected.remove(&entry.path) { tab.selected.insert(entry.path.clone()); }
            tab.anchor = Some(index);
        } else {
            tab.selected = HashSet::from([entry.path.clone()]);
            tab.anchor = Some(index);
        }
        cx.notify();
    }

    // ───────────────────────────── self-update ─────────────────────────────

    pub fn check_updates(&mut self, manual: bool, cx: &mut Context<Self>) {
        if matches!(self.update, UpdateStatus::Checking | UpdateStatus::Downloading(..)) { return; }
        self.update = UpdateStatus::Checking;
        let url = crate::update::manifest_url(&self.state.settings.update_url);
        let channel = self.state.settings.update_channel.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move { crate::update::check(&url, &channel) }).await;
            let _ = this.update(cx, |ws, cx| {
                ws.update = match result {
                    Ok(Some(rel)) => UpdateStatus::Available(rel),
                    Ok(None) => UpdateStatus::UpToDate,
                    Err(e) if manual => UpdateStatus::Failed(format!("{e:#}")),
                    Err(_) => UpdateStatus::Idle,
                };
                // Automatic checks download right away.
                if !manual { if let UpdateStatus::Available(rel) = ws.update.clone() { ws.download_update(rel, cx); } }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub fn download_update(&mut self, rel: crate::update::Release, cx: &mut Context<Self>) {
        self.update = UpdateStatus::Downloading(rel.clone(), 0.);
        let (tx, mut rx) = futures::channel::mpsc::unbounded::<f32>();
        cx.spawn(async move |this, cx| {
            use futures::StreamExt;
            let r2 = rel.clone();
            let work = cx.background_spawn(async move {
                let file = crate::update::download(&r2, |done, total| { if total > 0 { let _ = tx.unbounded_send(done as f32 / total as f32); } })?;
                crate::update::stage(&file, &r2.version)
            });
            let progress = async { while let Some(f) = rx.next().await { let _ = this.update(cx, |ws, cx| { if let UpdateStatus::Downloading(r, _) = &ws.update { ws.update = UpdateStatus::Downloading(r.clone(), f); cx.notify(); } }); } };
            let (result, _) = futures::join!(work, progress);
            let _ = this.update(cx, |ws, cx| {
                ws.update = match result { Ok(path) => UpdateStatus::Ready(rel, path), Err(e) => UpdateStatus::Failed(format!("{e:#}")) };
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Changes the editor text size by `delta` points (0 resets to the default), within 9–24.
    pub fn set_editor_size(&mut self, delta: f32, cx: &mut Context<Self>) {
        let s = &mut self.state.settings.editor_font_size;
        *s = if delta == 0. { 12. } else { (*s + delta).clamp(9., 24.) };
        self.save_state();
        cx.notify();
    }

    /// Shows the spinner for a moment so the click is visibly acknowledged, then restarts.
    pub fn begin_restart(&mut self, cx: &mut Context<Self>) {
        if self.restarting { return; }
        self.restarting = true;
        self.app_update_open = false;
        cx.notify();
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(900)).await;
            let _ = upd(&this, handle, cx, |ws, window, cx| ws.restart_to_update(window, cx));
        }).detach();
    }

    pub fn restart_to_update(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.request_close(CloseIntent::Update, window, cx);
    }

    fn install_ready_update(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let UpdateStatus::Ready(rel, path) = &self.update else { return };
        // Its notes wait for the new version to start, which shows them once.
        self.state.whats_new = Some(crate::store::WhatsNew { version: rel.version.clone(), changes: rel.all_changes() });
        self.save_state();
        match crate::update::install_on_quit(path) {
            Ok(()) => quit_app(cx),
            Err(e) => { self.update = UpdateStatus::Failed(format!("{e:#}")); crate::ui::toast(format!("Update failed: {e:#}"), cx); cx.notify(); }
        }
    }

    /// Pending updates not skipped: CLI tools, and Parcel itself when a version is available.
    pub fn pending_cli_updates(&self) -> Vec<crate::cliupdate::CliUpdate> {
        self.cli_updates.iter().filter(|u| self.state.skipped_updates.get(&u.key) != Some(&u.latest)).cloned().collect()
    }

    pub fn pending_app_update(&self) -> Option<crate::update::Release> {
        match &self.update {
            UpdateStatus::Available(r) | UpdateStatus::Downloading(r, _) | UpdateStatus::Ready(r, _) if self.state.skipped_updates.get("app") != Some(&r.version) => Some(r.clone()),
            _ => None,
        }
    }

    pub fn skip_updates(&mut self, cx: &mut Context<Self>) {
        for u in self.pending_cli_updates() { self.state.skipped_updates.insert(u.key, u.latest); }
        if let Some(r) = self.pending_app_update() { self.state.skipped_updates.insert("app".into(), r.version); }
        self.save_state();
        self.updates_open = false;
        cx.notify();
    }

    /// Installs CLI updates in the background (open sessions keep their version) and updates the app,
    /// showing progress in the popover and the title bar.
    pub fn apply_updates(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        for u in self.pending_cli_updates() {
            if self.cli_running.get(&u.key).is_some_and(|s| s.is_none()) { continue; }
            self.cli_running.insert(u.key.clone(), None);
            let (key, command) = (u.key.clone(), u.command.clone());
            let news = (u.key.clone(), u.name.clone(), u.current.clone(), u.latest.clone());
            cx.spawn(async move |this, cx| {
                let result = cx.background_spawn(async move {
                    let shell = std::env::var("SHELL").unwrap_or_else(|_| "/bin/zsh".into());
                    match std::process::Command::new(shell).args(["-lc", &command]).stdin(std::process::Stdio::null()).output() {
                        Ok(o) if o.status.success() => None,
                        Ok(o) => Some(String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("Update failed").to_string()),
                        Err(e) => Some(e.to_string()),
                    }
                }).await;
                let _ = this.update(cx, |ws, cx| {
                    if result.is_none() { ws.cli_updates.retain(|u| u.key != key); ws.cli_news.push(news.clone()); }
                    ws.cli_running.insert(key, Some(result));
                    // When the last one finishes, say what was updated.
                    if !ws.cli_running.values().any(|s| s.is_none()) && !ws.cli_news.is_empty() { ws.whats_new_open = true; ws.updates_open = false; }
                    cx.notify();
                });
            }).detach();
        }
        if let UpdateStatus::Available(r) = self.update.clone() { self.download_update(r, cx); }
        cx.notify();
    }

    fn set_pop(&mut self, which: &'static str, open: bool) {
        match which { "app" => self.app_update_open = open, _ => self.updates_open = open }
        if open { match which { "app" => self.updates_open = false, _ => self.app_update_open = false } }
    }

    /// Hover over a popover's button or body. Leaving both closes a hover-opened popover after a short grace period.
    pub(crate) fn hover_pop(&mut self, which: &'static str, part: &'static str, hovered: bool, cx: &mut Context<Self>) {
        if hovered {
            self.pop_hover.insert((which, part));
            if part == "btn" && self.pop_pinned.is_none() { self.set_pop(which, true); cx.notify(); }
            return;
        }
        self.pop_hover.remove(&(which, part));
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            let _ = this.update(cx, |ws, cx| {
                let still = ws.pop_hover.iter().any(|(w, _)| *w == which);
                if !still && ws.pop_pinned != Some(which) { ws.set_pop(which, false); cx.notify(); }
            });
        }).detach();
    }

    /// A click on the button pins the popover open, or closes it when already pinned.
    pub(crate) fn click_pop(&mut self, which: &'static str, cx: &mut Context<Self>) {
        if self.pop_pinned == Some(which) { self.pop_pinned = None; self.set_pop(which, false); } else { self.pop_pinned = Some(which); self.set_pop(which, true); }
        cx.notify();
    }

    /// Horizontal swipe on a trackpad or Magic Mouse switches tabs, one tab per gesture.
    fn on_swipe(&mut self, ev: &ScrollWheelEvent, _window: &mut Window, cx: &mut Context<Self>) {
        let ScrollDelta::Pixels(d) = ev.delta else { return };
        if ev.touch_phase == TouchPhase::Started { self.swipe = (0., false); }
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if !self.swipe.1 && dx.abs() > dy.abs() * 1.5 {
            self.swipe.0 += dx;
            let visible = self.visible_tabs(cx);
            if self.swipe.0.abs() > 90. && visible.len() > 1 {
                if let Some(i) = visible.iter().position(|id| Some(*id) == self.active_tab) {
                    let next = if self.swipe.0 < 0. { (i + 1).min(visible.len() - 1) } else { i.saturating_sub(1) };
                    if next != i { let id = visible[next]; self.reveal_tab.set(true); self.activate_tab(id, cx); }
                }
                self.swipe.1 = true;
            }
        }
        if ev.touch_phase == TouchPhase::Ended { self.swipe = (0., false); }
    }

    // ───────────────────────────── ship changes ─────────────────────────────

    /// Where the project's changes go: Git (Commit and push), a project connection (upload), or a deploy target.
    pub fn ship_targets(&self) -> Vec<(String, String, bool)> {
        let Some(project) = self.current() else { return vec![] };
        let mut out: Vec<(String, String, bool)> = vec![];
        if let Some(st) = &self.git_status {
            let label = if st.has_remote { "Commit and push" } else { "Commit" };
            out.push(("git".into(), label.into(), false));
        }
        out.extend(project.connections.iter().map(|c| (format!("conn:{}", c.id), c.name.clone(), false)));
        out.extend(self.deploy_targets(&project.root).iter().filter(|t| t.commands.iter().any(|c| c.primary)).map(|t| (format!("deploy:{}", t.id), t.name.clone(), true)));
        out
    }

    pub fn ship_choice(&self) -> Option<(String, String, bool)> {
        let targets = self.ship_targets();
        let root = self.current()?.root.display().to_string();
        let saved = self.state.ship_target.get(&root);
        targets.iter().find(|t| Some(&t.0) == saved).cloned().or_else(|| targets.first().cloned())
    }

    /// Reads Git and GitHub again now (after an agent's turn), showing "Checking" on the ship card meanwhile.
    pub(crate) fn check_ship(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        // The agent's part of a step ("Fixing", "Resolving") ends with its turn.
        if self.ship_agent { self.ship_agent = false; self.ship_action = None; }
        self.ship_checking = true;
        self.refresh_git(cx);
        self.github_due(&root, cx);
        self.refresh_github(true, cx);
        cx.notify();
    }

    /// Brings the ship card into view: Changes in the right panel, shown if it was hidden.
    pub(crate) fn show_ship_card(&mut self, cx: &mut Context<Self>) {
        self.settings_page = None;
        if self.state.layout.right_hidden { self.state.layout.right_hidden = false; self.right_peek = false; self.save_state(); }
        self.right_tab = RightTab::Changes;
        cx.notify();
    }

    pub fn set_ship_target(&mut self, key: String, cx: &mut Context<Self>) {
        if let Some(root) = self.current().map(|p| p.root.display().to_string()) { self.state.ship_target.insert(root, key); self.save_state(); }
        self.ship_menu = false;
        cx.notify();
    }

    /// Commits & pushes via Git, uploads the changed files to the chosen connection, or runs the chosen deploy.
    pub fn ship(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.ship_menu = false;
        let Some((key, _, _)) = self.ship_choice() else { return };
        let Some(project) = self.current().cloned() else { return };
        if key == "git" {
            if !self.changes.is_empty() {
                let push = self.git_status.as_ref().is_some_and(|s| s.has_remote);
                // Routed like Commit and push: Parcel's dialog, or an agent.
                let mode = self.action_route(if push { "commit_push" } else { "commit" }).mode(self.agent_cmd).to_string();
                if mode == "dialog" { self.agent_cmd = false; self.git_commit_dialog(project.root, push, window, cx); }
                else { self.agent_step(if push { "Committing and pushing" } else { "Committing" }); self.agent_commit(push, window, cx); }
            } else if let Some(st) = &self.git_status {
                if st.ahead > 0 && st.behind > 0 {
                    self.run_git(project.root, |root| crate::git::remote_action(root, crate::git::RemoteAction::PullAndPush).map(|_| "Pulled and pushed".into()), cx);
                } else if st.ahead > 0 {
                    self.run_git(project.root, |root| crate::git::remote_action(root, crate::git::RemoteAction::Push).map(|_| "Push complete".into()), cx);
                } else if st.behind > 0 {
                    self.run_git(project.root, |root| crate::git::remote_action(root, crate::git::RemoteAction::Pull).map(|_| "Pull complete".into()), cx);
                }
            }
            return;
        }
        if let Some(id) = key.strip_prefix("deploy:") {
            if let Some(t) = self.deploy_targets(&project.root).iter().find(|t| t.id == id).cloned() {
                if let Some(cmd) = t.commands.iter().find(|c| c.primary).cloned() { self.run_command(t.dir.clone(), cmd, t.name.clone(), window, cx); }
            }
            return;
        }
        let Some(conn_id) = key.strip_prefix("conn:") else { return };
        let Some(conn) = project.connections.iter().find(|c| c.id == conn_id).cloned() else { return };
        let files: Vec<PathBuf> = self.changes.iter().filter(|c| c.status != 'D').map(|c| project.root.join(&c.path)).filter(|p| p.is_file()).collect();
        if files.is_empty() { crate::ui::toast("No changed files to upload.", cx); return; }
        self.upload_to_conn(conn, files, window, cx);
    }

    /// Ships merged work where the project deploys: the step after a merge. A
    /// deploy's main command runs in the main folder once its default branch is brought up to date (a worktree's
    /// copy may miss what else was merged); when the main folder is on another branch or has changes, in the
    /// worktree itself. A server gets what it is still missing. Remembered, so cleaning up comes next.
    pub(crate) fn deploy_merged(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.current().cloned() else { return };
        let branch = self.git_status.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
        self.state.merge_deployed.insert(view::merge_key(&project, &branch));
        self.save_state();
        if let Some(id) = key.strip_prefix("deploy:") {
            let Some(t) = self.deploy_targets(&project.root).iter().find(|t| t.id == id).cloned() else { return };
            let Some(cmd) = t.commands.iter().find(|c| c.primary).cloned() else { return };
            let main = project.worktrees.iter().find(|w| w.main).map(|w| w.path.clone()).unwrap_or_else(|| project.root.clone());
            if main == project.root { self.run_command(t.dir.clone(), cmd, t.name.clone(), window, cx); return; }
            let main_dir = main.join(t.dir.strip_prefix(&project.root).unwrap_or(Path::new("")));
            let handle = window.window_handle();
            cx.spawn(async move |this, cx| {
                let m = main.clone();
                let use_main = cx.background_spawn(async move {
                    if git::fetch_quietly(&m) { git::fast_forward_default(&m); }
                    git::branch(&m).as_deref() == Some(git::default_branch(&m).as_str()) && git::changes(&m).is_ok_and(|c| c.is_empty())
                }).await;
                let dir = if use_main && main_dir.is_dir() { main_dir } else { t.dir.clone() };
                upd(&this, handle, cx, move |ws, window, cx| ws.run_command(dir, cmd, t.name.clone(), window, cx));
            }).detach();
        } else if let Some(id) = key.strip_prefix("conn:") {
            if let Some(conn) = project.connections.iter().find(|c| c.id == id).cloned() { self.upload_pending(conn, window, cx); }
        }
        cx.notify();
    }

    /// Goes past the deploy after a merge, straight to cleaning up.
    pub(crate) fn skip_merge_deploy(&mut self, cx: &mut Context<Self>) {
        let Some(project) = self.current().cloned() else { return };
        let branch = self.git_status.as_ref().and_then(|s| s.branch.clone()).unwrap_or_default();
        self.state.merge_deployed.insert(view::merge_key(&project, &branch));
        self.save_state();
        cx.notify();
    }

    /// Uploads local files with a connection: in its open tab, after connecting when needed.
    pub(crate) fn upload_to_conn(&mut self, conn: Connection, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        self.mark_departing(&files);
        let existing = self.tabs.iter().find_map(|t| match &t.kind { TabKind::Remote(r) if r.conn.id == conn.id => Some((t.id, r.status.clone())), _ => None });
        match existing {
            Some((id, Status::Connected)) => { self.active_tab = Some(id); self.reveal_tab.set(true); self.start_upload(files, window, cx); }
            Some((id, _)) => { self.pending_upload = Some((id, files)); self.active_tab = Some(id); self.reveal_tab.set(true); self.connect(id, cx); }
            None => { self.open_tab(conn, cx); if let Some(id) = self.active_tab { self.pending_upload = Some((id, files)); } }
        }
        cx.notify();
    }

    /// Downloads the server's copy of local files (to compare, or to undo a local change), with a connection.
    pub(crate) fn download_from_conn(&mut self, conn: Connection, files: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.current().map(|p| p.root.clone()) else { return };
        let root = match crate::transfer::local_root(&project, &conn) { Ok(r) => r, Err(e) => { crate::ui::toast(e.to_string(), cx); return; } };
        let base = conn.remote_path.trim_end_matches('/').to_string();
        let entries: Vec<Entry> = files.iter().filter_map(|f| {
            let rel = f.strip_prefix(&root).ok()?.to_string_lossy().replace('\\', "/");
            Some(Entry { name: f.file_name()?.to_string_lossy().to_string(), path: format!("{base}/{rel}"), is_dir: false, is_symlink: false, size: 0, modified: None })
        }).collect();
        if entries.is_empty() { crate::ui::toast(format!("These files are outside {}'s local folder.", conn.name), cx); return; }
        let existing = self.tabs.iter().find_map(|t| match &t.kind { TabKind::Remote(r) if r.conn.id == conn.id => Some((t.id, r.status.clone())), _ => None });
        match existing {
            Some((id, Status::Connected)) => self.download_entries(id, entries, window, cx),
            Some((id, _)) => { self.pending_download = Some((id, entries)); self.connect(id, cx); }
            None => { self.open_tab(conn, cx); if let Some(id) = self.active_tab { self.pending_download = Some((id, entries)); } }
        }
        cx.notify();
    }

    fn download_entries(&mut self, id: u64, entries: Vec<Entry>, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.remote(id) else { return };
        let Some(project) = tab.project_root.clone().or_else(|| self.current().map(|p| p.root.clone())) else { return };
        let Some(session) = tab.session.clone() else { return };
        let conn = tab.conn.clone(); let handle = self.window;
        cx.spawn(async move |this, cx| {
            let result = remote::run(transfer::plan_download(session, conn, project, entries)).await;
            upd(&this, handle, cx, move |ws, window, cx| match result {
                Ok(plan) => ws.review_plan(id, plan, window, cx),
                Err(e) => crate::ui::toast(format!("{e:#}"), cx),
            });
        }).detach();
    }

    /// The workspace `dir` steps away from the shown one (1 next, -1 previous), around the ends: after the last
    /// comes the first again. None when there is no other workspace.
    fn workspace_step(&self, dir: i8) -> Option<Option<String>> {
        let entries = self.workspace_entries();
        let n = entries.len();
        if n < 2 { return None; }
        let i = entries.iter().position(|e| e.0 == self.ws_choice).unwrap_or(0);
        let next = if dir > 0 { (i + 1) % n } else { (i + n - 1) % n };
        entries.get(next).map(|e| e.0.clone())
    }

    /// Switches to the workspace `dir` away and slides the list in from that side.
    fn swipe_to_workspace(&mut self, dir: i8, cx: &mut Context<Self>) {
        if let Some(choice) = self.workspace_step(dir) {
            self.choose_workspace(choice, cx);
            self.ws_slide = Some((std::time::Instant::now(), dir as f32));
        }
    }

    /// Two-finger swipe over the sidebar moves to the previous or next workspace. Returns whether the
    /// event belongs to the swipe (then the list must not scroll).
    pub(crate) fn swipe_sidebar(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let before = self.swipe_ws.live();
        let (block, fired) = self.swipe_ws.feed(ev, WS_SWIPE);
        if let Some(dir) = fired { self.swipe_to_workspace(dir, cx); }
        // Redrawn only when the list moves (momentum after a swipe is swallowed without a frame each).
        if fired.is_some() || ev.touch_phase == TouchPhase::Ended || self.swipe_ws.live() != before { cx.notify(); }
        block
    }

    /// Two-finger vertical swipe over the deck's strips riffles it: down brings the next project (as ⌥⌘↓), up the
    /// previous one; one card per gesture.
    pub(crate) fn riffle_deck(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let (block, fired) = self.swipe_deck.feed_vertical(ev, 90.);
        if let Some(dir) = fired { self.cycle_deck(dir as i32, cx); }
        block
    }

    /// Dragging the project list sideways with a regular mouse switches workspaces, like a two-finger swipe.
    /// The first 8 px decide: mostly sideways is a swipe (a row lifted for reordering by then is put back),
    /// anything else is left alone (reordering, scrolling, selecting).
    pub(crate) fn mouse_swipe_move(&mut self, pos: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some((start, _, fired)) = self.mouse_swipe else { return };
        let (dx, dy) = (f32::from(pos.x - start.x), f32::from(pos.y - start.y));
        if !self.mouse_swipe_locked {
            if dx.abs() + dy.abs() <= 8. { return; }
            if dx.abs() <= dy.abs() * 1.5 { self.mouse_swipe = None; return; }
            self.mouse_swipe_locked = true;
            if self.reorder_drag.is_some() || cx.has_active_drag() { self.cancel_drag(window, cx); }
        }
        self.mouse_swipe = Some((start, dx, fired));
        if !fired && dx.abs() > WS_SWIPE {
            // Dragging left shows the next workspace, as the content follows the pointer.
            self.swipe_to_workspace(if dx < 0. { 1 } else { -1 }, cx);
            self.mouse_swipe = Some((start, dx, true));
        }
        cx.notify();
    }

    /// The mouse button was let go after a press on the project list: a drag that moved the list but didn't
    /// switch eases back. Returns whether the list was dragged (then the release is no click).
    pub(crate) fn end_mouse_swipe(&mut self) -> bool {
        self.mouse_swipe_locked = false;
        let Some((_, dx, fired)) = self.mouse_swipe.take() else { return false };
        // Let go past half the way: it switches, as with the fingers.
        if !fired && dx.abs() > WS_SWIPE * 0.45 { self.mouse_swipe_release = Some(if dx < 0. { 1 } else { -1 }); }
        else if !fired { self.swipe_ws.release(dx.clamp(-WS_SWIPE, WS_SWIPE)); }
        dx.abs() > 8.
    }

    /// Sidebar offset and opacity for the swipe: following the fingers, or easing in after a switch.
    /// Takes a switch asked for by a pointer drag let go past half the way.
    pub(crate) fn take_mouse_swipe_release(&mut self, cx: &mut Context<Self>) {
        if let Some(dir) = self.mouse_swipe_release.take() { self.swipe_to_workspace(dir, cx); }
    }

    pub(crate) fn ws_swipe_offset(&self, window: &mut Window) -> (f32, f32) {
        if let Some((at, dir)) = self.ws_slide {
            let t = (at.elapsed().as_secs_f32() / 0.26).min(1.);
            if t < 1. {
                window.request_animation_frame();
                let e = 1. - (1. - t).powi(3);
                return (dir * 48. * (1. - e), 0.35 + 0.65 * e);
            }
        }
        if self.swipe_ws.settling() { window.request_animation_frame(); }
        let mouse = self.mouse_swipe.filter(|(_, dx, fired)| !fired && dx.abs() > 0.).map(|(_, dx, _)| dx);
        // The content follows the fingers (or the pointer) to the switch point; with no other workspace it only
        // gives a little, and springs back.
        let give = if self.workspace_entries().len() < 2 { 0.12 } else { 0.45 };
        match self.swipe_ws.live().or(mouse) {
            Some(x) => { let x = x.clamp(-WS_SWIPE, WS_SWIPE); (x * give, 1. - x.abs() / WS_SWIPE * give) }
            None => (0., 1.),
        }
    }

    /// Opens or closes the peeking sidebars from the pointer's position: a hidden sidebar opens when the pointer
    /// reaches its window edge (below the title bar) and stays open while the pointer is over it, its edge, or
    /// a menu opened from it, or while it is being resized.
    pub(crate) fn peek_track(&mut self, pos: Point<Pixels>, vp: Size<Pixels>, cx: &mut Context<Self>) {
        let (x, y) = (f32::from(pos.x), f32::from(pos.y));
        let menus = self.project_picker.is_some() || self.project_menu.is_some() || self.ws_menu || self.sort_menu || self.icon_menu;
        for side in 0..2 {
            let hidden = if side == 0 { self.state.layout.left_hidden } else { self.state.layout.right_hidden };
            if !hidden { continue; }
            let open = if side == 0 { self.left_peek } else { self.right_peek };
            let reach = f32::from(self.peek_w(side == 0)) + 16.;
            let from_edge = if side == 0 { x } else { f32::from(vp.width) - x };
            let dragging = self.drag == Some(if side == 0 { Drag::Left } else { Drag::Right });
            let want = if open { from_edge <= reach || dragging || (side == 0 && menus) } else { from_edge <= 6. && y > view::TITLE_H };
            if want != open {
                if side == 0 { self.left_peek = want; } else { self.right_peek = want; }
                cx.notify();
            }
        }
    }

    /// Progress (0–1) of a sidebar's peek card (0 left, 1 right), or None when it is fully hidden.
    pub(crate) fn peek_progress(&self, side: usize, window: &mut Window) -> Option<f32> {
        // Open while the pointer is on the edge zone or the card, or while the card's edge is being dragged.
        let dragging = self.drag == Some(if side == 0 { Drag::Left } else { Drag::Right });
        let target = (if side == 0 { self.left_peek } else { self.right_peek }) || self.peek_card[side] || dragging;
        let cell = &self.peek_anim[side];
        let (last, at) = cell.get();
        let at = if last != target { let now = std::time::Instant::now(); cell.set((target, now)); now } else { at };
        let dur = if target { 0.18 } else { 0.14 };
        let t = (at.elapsed().as_secs_f32() / dur).min(1.);
        if t < 1. { window.request_animation_frame(); }
        let e = 1. - (1. - t).powi(3);
        let v = if target { e } else { 1. - e };
        (v > 0.).then_some(v)
    }

    /// Right panel content offset and opacity: following the fingers during a swipe, then sliding in from
    /// the side of the new tab, as the sidebar does between workspaces. Works for clicks and swipes alike.
    pub(crate) fn right_swipe_offset(&self, window: &mut Window) -> (f32, f32) {
        let tabs = self.right_tabs();
        let tab = self.shown_right_tab();
        let order = |t: RightTab| tabs.iter().position(|x| *x == t).unwrap_or(0) as f32;
        let (last, slide) = self.right_slide.get();
        let slide = if last != tab {
            let s = Some((std::time::Instant::now(), (order(tab) - order(last)).signum()));
            self.right_slide.set((tab, s));
            s
        } else { slide };
        if let Some((at, dir)) = slide {
            let t = (at.elapsed().as_secs_f32() / 0.24).min(1.);
            if t < 1. {
                window.request_animation_frame();
                let e = 1. - (1. - t).powi(3);
                return (dir * 40. * (1. - e), 0.35 + 0.65 * e);
            }
            self.right_slide.set((tab, None));
        }
        if self.swipe_right.settling() { window.request_animation_frame(); }
        match self.swipe_right.live() {
            // No tab that way: stay put instead of springing back.
            Some(x) if (x < 0. && Some(&tab) == tabs.last()) || (x > 0. && Some(&tab) == tabs.first()) => (0., 1.),
            Some(x) => { let x = x.clamp(-70., 70.); (x * 0.45, 1. - x.abs() / 70. * 0.4) }
            None => (0., 1.),
        }
    }

    /// The right panel's tabs: Tests joins when there is something to run or read.
    pub(crate) fn right_tabs(&self) -> Vec<RightTab> {
        let mut tabs = vec![RightTab::Files, RightTab::Changes, RightTab::History];
        if self.tests_visible() { tabs.push(RightTab::Tests); }
        tabs
    }

    /// The tab in front: the chosen one, or Files when Tests was chosen where it isn't offered (another project).
    pub(crate) fn shown_right_tab(&self) -> RightTab {
        if self.right_tab == RightTab::Tests && !self.tests_visible() { RightTab::Files } else { self.right_tab }
    }

    /// Two-finger swipe over the right panel switches Files / Changes / History (and Tests).
    pub(crate) fn swipe_right_panel(&mut self, ev: &ScrollWheelEvent, cx: &mut Context<Self>) -> bool {
        let (block, fired) = self.swipe_right.feed(ev, 70.);
        if let Some(dir) = fired {
            let order = self.right_tabs();
            let i = order.iter().position(|t| *t == self.shown_right_tab()).unwrap_or(0);
            let next = if dir > 0 { (i + 1).min(order.len() - 1) } else { i.saturating_sub(1) };
            if next != i { self.set_right_tab(order[next], cx); }
        }
        if block { cx.notify(); }
        block
    }

    // ───────────────────────────── terminal tabs ─────────────────────────────

    /// Opens a terminal tab in the current project, optionally starting a CLI tool (Claude Code, Codex…).
    pub fn open_terminal_tab(&mut self, tool: Option<crate::agents::CliTool>, window: &mut Window, cx: &mut Context<Self>) { self.open_terminal_tab_env(tool, Default::default(), window, cx) }

    /// The agent the tab bar's + starts with one click: the one opened last, when it is still installed.
    /// None means a plain terminal.
    pub(crate) fn quick_new_tool(&self) -> Option<crate::agents::CliTool> {
        let key = &self.state.settings.last_new_tab;
        if key.is_empty() { return None; }
        self.cli_tools.iter().find(|t| &t.key == key).cloned()
    }

    /// The + button's and ⌘T's one-click tab: the kind opened last.
    pub fn open_quick_tab(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let tool = self.quick_new_tool();
        self.open_terminal_tab(tool, window, cx);
    }

    pub fn open_terminal_tab_env(&mut self, tool: Option<crate::agents::CliTool>, mut env: HashMap<String, String>, window: &mut Window, cx: &mut Context<Self>) {
        let bypass = self.state.settings.bypass_permissions;
        let tool = tool.map(|t| {
            if t.key == "ssh" {
                t
            } else {
                let (t_with_bypass, extra_env) = t.with_bypass(bypass);
                for (k, v) in extra_env {
                    env.entry(k).or_insert(v);
                }
                t_with_bypass
            }
        });
        // Remember the kind for the + button's one-click start (SSH tabs come from connections, not here).
        let last = tool.as_ref().map(|t| t.key.clone()).unwrap_or_default();
        if last != "ssh" && self.state.settings.last_new_tab != last { self.state.settings.last_new_tab = last; self.save_state(); }
        let cwd = self.current().map(|p| p.root.clone()).or_else(dirs::home_dir).unwrap_or_else(|| PathBuf::from("/"));
        let title = tool.as_ref().map(|t| t.name.clone()).unwrap_or_else(|| cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Terminal".into()));
        let line = tool.as_ref().map(|t| t.line_for_shell(&self.state.settings.shell));
        self.launch_terminal(cwd, title, tool.as_ref().map(|t| t.command.clone()), line, env, window, cx);
    }

    /// Works in another worktree of a project: files, changes and terminals follow it. Remembered per project.
    /// The worktree's tab that was in front last comes back (else its first, else the project's page).
    pub(crate) fn choose_worktree(&mut self, key: String, path: PathBuf, cx: &mut Context<Self>) {
        self.use_worktree(key.clone(), path.clone(), cx);
        if self.project_by_key(&key).is_none_or(|p| p.root != path) { return; }
        let visible = self.tabs_of(Some(&key), cx);
        let own = |id: &u64| self.tab(*id).is_some_and(|t| self.tab_project(t, cx).as_ref() == Some(&key));
        let back = self.active_tab.filter(|id| visible.contains(id) && own(id))
            .or_else(|| self.last_tab.get(&format!("wt:{}", path.display())).copied().filter(|id| visible.contains(id)))
            .or_else(|| self.latest_used(visible.iter().copied().filter(|id| own(id) && !matches!(self.tab(*id).map(|t| &t.kind), Some(TabKind::Home { .. })))));
        match back {
            Some(id) => { self.welcome_open = false; self.settings_page = None; self.active_tab = Some(id); self.reveal_tab.set(true); }
            None => if let Some(name) = self.project_by_key(&key).map(|p| p.name.clone()) { self.open_home(path, name, cx); },
        }
        cx.notify();
    }

    /// Puts a worktree of a project in use (files, changes, history and new terminals follow it), remembered per
    /// project. The sidebar's quick list applies it at once; the full read follows in the background.
    fn use_worktree(&mut self, key: String, path: PathBuf, cx: &mut Context<Self>) {
        self.state.worktree_choice.insert(key.clone(), path.clone());
        self.save_state();
        // The worktree in use is a row under its project: the project opens to show it.
        self.expanded.insert(key.clone());
        self.selected = Some(key);
        self.select_after_rebuild = Some(path);
        self.rebuild(cx);
        cx.notify();
    }

    /// New worktree for a project, made at once and then worked in: a generated name and branch from the default
    /// branch, in `~/.parcel/worktrees/<project>`, `.worktreeinclude` copied, and the repository's setup scripts
    /// run in a terminal. Nothing is asked first. The project row's button spins meanwhile.
    pub(crate) fn new_worktree(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) { self.new_worktree_from(key, None, window, cx); }

    /// Adds a worktree just made to its project as listed now and as last read, so it can be chosen at once.
    /// (A project with a single folder lists no worktrees; its main folder joins the list with the new one.)
    fn note_worktree(&mut self, key: &str, path: &Path, branch: Option<String>) {
        let Some(main_dir) = key.strip_prefix("dir:").map(PathBuf::from) else { return };
        let add = |p: &mut Project| {
            if p.worktrees.iter().any(|w| w.path == path) { return; }
            if p.worktrees.is_empty() { p.worktrees.push(git::Worktree { path: main_dir.clone(), branch: if p.root == main_dir { p.branch.clone() } else { None }, main: true }); }
            p.worktrees.push(git::Worktree { path: path.to_path_buf(), branch: branch.clone(), main: false });
        };
        if let Some(p) = self.projects.iter_mut().find(|p| p.key == key) { add(p); }
        if let Some((_, p)) = self.project_cache.get_mut(key) { add(p); }
        self.rebuild_known();
    }

    /// "New worktree from…": asks for an existing branch, or a pull request as #123, and makes a worktree on it.
    pub(crate) fn new_worktree_from_prompt(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        self.project_menu = None;
        dialogs::prompt(self, "New worktree from", "An existing branch (here or on origin), or a pull request as #123.".into(), String::new(), "Create",
            move |ws, from, cx| {
                // The prompt answers without a window: start in the workspace's own.
                let (key, handle) = (key.clone(), ws.window);
                cx.spawn(async move |this, cx| upd(&this, handle, cx, move |ws, window, cx| ws.new_worktree_from(key, Some(from), window, cx))).detach();
            }, window, cx);
    }

    /// Makes the worktree (see `new_worktree`); `from` puts it on an existing branch or a pull request's branch.
    /// The sidebar says what it is doing under the project ("Creating branch…", "Checking out …").
    pub(crate) fn new_worktree_from(&mut self, key: String, from: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.projects.iter().find(|p| p.key == key) else { return };
        if !project.can_worktree || self.worktree_busy.contains(&key) { return; }
        // A branch that already has a folder is opened there (Git allows a branch in one worktree only).
        if let Some(f) = from.as_deref().filter(|f| !f.starts_with('#')) {
            let short = f.trim().trim_start_matches("origin/");
            if let Some(w) = project.worktrees.iter().find(|w| w.branch.as_deref() == Some(short)) {
                let path = w.path.clone();
                self.project_menu = None;
                crate::ui::toast(format!("{short} is already open in its own folder"), cx);
                self.choose_worktree(key, path, cx);
                return;
            }
        }
        let (root, name) = (project.root.clone(), project.name.clone());
        self.branch_menu = None;
        self.project_menu = None;
        self.worktree_busy.insert(key.clone());
        let step = match &from {
            Some(f) if f.starts_with('#') => format!("Checking out pull request {f}"),
            Some(f) => format!("Checking out {f}"),
            None => format!("Creating branch from {}", self.default_branch.clone().unwrap_or_else(|| "the default branch".into())),
        };
        self.worktree_step.insert(key.clone(), step);
        cx.notify();
        let handle = window.window_handle();
        // A branch that already exists (or a pull request's) keeps its name: it is the user's or a colleague's, and may
        // be pushed already. Only a branch made up here, from the default branch, is named from its first task.
        let existing_branch = from.is_some();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                let home = git::worktree_home(&name);
                let path = match from {
                    Some(f) if f.starts_with('#') => {
                        let n: u64 = f.trim_start_matches('#').trim().parse().map_err(|_| anyhow::anyhow!("{f} isn't a pull request number"))?;
                        let branch = crate::github::pr_branch(&root, n).map_err(|e| anyhow::anyhow!(e))?;
                        git::create_worktree_from(&root, &home, &branch)?
                    }
                    Some(f) => git::create_worktree_from(&root, &home, &f)?,
                    None => git::create_worktree(&root, &home)?,
                };
                let branch = git::branch(&path);
                anyhow::Ok((path, branch))
            }).await;
            upd(&this, handle, cx, move |ws, window, cx| {
                ws.worktree_busy.remove(&key);
                ws.worktree_step.remove(&key);
                match result {
                    Ok((path, branch)) => {
                        if existing_branch { ws.state.named_worktrees.insert(path.display().to_string()); ws.save_state(); }
                        let label = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                        crate::ui::toast(format!("Worktree {label} ready"), cx);
                        // The sidebar's list doesn't have it until the next full read; without it the project stays
                        // on the main folder for a moment (its tabs and page not switched), and the session in front
                        // then pulled the project back there.
                        ws.note_worktree(&key, &path, branch);
                        ws.choose_worktree(key.clone(), path.clone(), cx);
                        // The repository's setup scripts run in a terminal of their own.
                        let main = ws.projects.iter().find(|p| p.key == key).and_then(|p| p.worktrees.iter().find(|w| w.main).map(|w| w.path.clone())).unwrap_or_else(|| path.clone());
                        let scripts = git::worktree_scripts(&path);
                        if !scripts.setup.is_empty() {
                            let env: HashMap<String, String> = git::worktree_env(&main, &path).into_iter().collect();
                            ws.launch_terminal(path, "Setup".into(), None, Some(scripts.setup.join(" && ")), env, window, cx);
                        }
                    }
                    Err(e) => crate::ui::toast(format!("Couldn't create a worktree: {e}"), cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Names a worktree from the first prompt an agent got there: while its branch still has the temporary name it
    /// was made with (its folder's), the agent that writes commit messages turns the request into a branch
    /// (`feat/…`, on its fast model), a label for the sidebar row and a title for the terminal's tab. The branch is
    /// renamed (the folder keeps its name). Once per worktree; a branch picked by hand is never renamed.
    pub(crate) fn name_worktree(&mut self, cwd: PathBuf, prompt: String, terminal_id: String, cx: &mut Context<Self>) {
        let agent = self.state.settings.commit_agent.clone();
        if agent == "off" || prompt.trim().is_empty() { return; }
        let Some(wt) = self.projects.iter().flat_map(|p| p.worktrees.iter()).filter(|w| !w.main && cwd.starts_with(&w.path)).max_by_key(|w| w.path.as_os_str().len()).cloned() else { return };
        let folder = wt.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if wt.branch.as_deref() != Some(folder.as_str()) { return; }
        let id = wt.path.display().to_string();
        if self.state.named_worktrees.contains(&id) { return; }
        // One try at a time. A try that fails (the agent was slow, offline, over its limit) used to end the naming for
        // good, the pass from the first commits included; now it is tried again, up to three times in all.
        let (busy, tries) = self.naming.get(&id).copied().unwrap_or((false, 0));
        if busy || tries >= 3 { return; }
        self.naming.insert(id.clone(), (true, tries + 1));
        self.worktree_step.insert(id.clone(), "Naming it from your task".into());
        cx.notify();
        let path = wt.path.clone();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async move {
                let names = crate::ai::worktree_names(&agent, &path, &prompt).map_err(|e| anyhow::anyhow!(e))?;
                let branch = git::rename_worktree_branch(&path, &names.branch)?;
                anyhow::Ok((names, branch, path))
            }).await;
            let _ = this.update(cx, |ws, cx| {
                if let Ok((_, _, p)) = &result { ws.worktree_step.remove(&p.display().to_string()); } else { ws.worktree_step.retain(|_, v| v.as_str() != "Naming it from your task"); }
                match result {
                    Ok((names, _branch, path)) => {
                        let id = path.display().to_string();
                        ws.naming.remove(&id);
                        ws.state.named_worktrees.insert(id.clone());
                        ws.state.worktree_labels.insert(id, names.label.clone());
                        ws.save_state();
                        for t in ws.tabs.iter_mut() {
                            if let TabKind::Terminal { view, title, .. } = &mut t.kind { if view.read(cx).id == terminal_id { *title = names.title.clone(); } }
                        }
                        ws.rebuild(cx);
                        if ws.current().is_some_and(|p| p.root == path) { ws.refresh_git(cx); }
                    }
                    Err(e) => {
                        if let Some(t) = ws.naming.get_mut(&id) { t.0 = false; }
                        crate::ui::toast(format!("Couldn't name the worktree: {e}"), cx);
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    /// Renames a worktree's feature label (the sidebar's name for it). The branch and folder keep their names.
    pub(crate) fn rename_worktree_label(&mut self, key: String, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wt) = self.projects.iter().find(|p| p.key == key).and_then(|p| p.worktrees.iter().find(|w| w.path == path)).cloned() else { return };
        let id = path.display().to_string();
        let current = self.state.worktree_labels.get(&id).cloned().or(wt.branch.clone()).unwrap_or_default();
        dialogs::prompt(self, "Rename feature label", "How this worktree is named in the sidebar. Its branch and folder stay as they are.".into(), current, "Rename", move |ws, label, cx| {
            ws.state.worktree_labels.insert(id.clone(), label.clone());
            ws.state.named_worktrees.insert(id.clone());
            ws.save_state();
            ws.rebuild(cx);
            cx.notify();
        }, window, cx);
    }

    /// Renames the branch checked out in a worktree (its folder keeps its name); it won't be renamed again
    /// from a first prompt.
    pub(crate) fn rename_worktree_branch(&mut self, key: String, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(wt) = self.projects.iter().find(|p| p.key == key).and_then(|p| p.worktrees.iter().find(|w| w.path == path)).cloned() else { return };
        let Some(branch) = wt.branch.clone() else { crate::ui::toast("This worktree has no branch checked out", cx); return };
        dialogs::prompt(self, "Rename branch", format!("{branch} gets a new name; pushed copies on the remote keep the old one."), branch, "Rename", move |ws, name, cx| {
            let p = path.clone();
            ws.state.named_worktrees.insert(p.display().to_string());
            ws.save_state();
            ws.run_git(p.clone(), move |root| git::rename_worktree_branch(root, &name).map(|b| format!("Branch renamed to {b}")), cx);
            ws.rebuild(cx);
        }, window, cx);
    }

    /// Deletes a worktree after asking: the question says what would be lost (uncommitted changes, commits no
    /// other branch has). The repository's cleanup scripts run, and the branch can go along ("Delete branch too",
    /// on by default, off while it holds commits nothing else has). Never the main one.
    pub(crate) fn delete_worktree(&mut self, key: String, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let Some(project) = self.projects.iter().find(|p| p.key == key) else { return };
        let Some(wt) = project.worktrees.iter().find(|w| w.path == path).cloned() else { return };
        if wt.main || self.worktree_busy.contains(&path.display().to_string()) { return; }
        let root = project.root.clone();
        let handle = window.window_handle();
        cx.spawn(async move |this, cx| {
            // What would be lost, read off the UI thread.
            let risk = { let p = wt.path.clone(); cx.background_spawn(async move { git::worktree_risk(&p) }).await };
            upd(&this, handle, cx, move |ws, window, cx| {
                let plural = |n: usize, one: &str, many: &str| format!("{n} {}", if n == 1 { one } else { many });
                let mut lost = vec![];
                if risk.uncommitted > 0 { lost.push(plural(risk.uncommitted, "uncommitted change", "uncommitted changes")); }
                // On a detached HEAD no branch keeps its commits.
                if risk.unpushed > 0 && wt.branch.is_none() { lost.push(plural(risk.unpushed, "commit no branch has", "commits no branch has")); }
                let dirs: Vec<PathBuf> = std::iter::once(wt.path.clone()).chain(std::fs::canonicalize(&wt.path).ok()).collect();
                let (open_tabs, working, unsaved) = ws.worktree_tab_summary(&dirs, cx);
                if working > 0 { lost.push(plural(working, "agent still at work there", "agents still at work there")); }
                if unsaved > 0 { lost.push(plural(unsaved, "open file with unsaved edits", "open files with unsaved edits")); }
                let mut message = if lost.is_empty() { "Its folder is removed from disk.".to_string() }
                    else { format!("Its folder is removed from disk, along with work that exists nowhere else: {}.", lost.join(" and ")) };
                // Commits only its branch has are not lost with the folder: they stay on the branch, so the branch is kept
                // unless asked for ("Delete branch too" is off then, on otherwise).
                if risk.unpushed > 0 && wt.branch.is_some() {
                    message.push_str(&format!(" Its {} stay on the branch unless you delete it too.", plural(risk.unpushed, "commit no other branch has", "commits no other branch has")));
                }
                if open_tabs > 0 { message.push_str(&format!(" Its {} close{}.", plural(open_tabs, "open tab", "open tabs"), if open_tabs == 1 { "s" } else { "" })); }
                let branch_too = wt.branch.is_some().then(|| std::rc::Rc::new(std::cell::Cell::new(risk.unpushed == 0)));
                let option = branch_too.clone().map(|c| ("Delete branch too", c));
                let (key, path, root) = (key.clone(), path.clone(), root.clone());
                dialogs::confirm_here_with(ws, "Delete this worktree?".into(), message, "Delete", option, move |ws, _, cx| {
                    let busy = path.display().to_string();
                    ws.worktree_busy.insert(busy.clone());
                    cx.notify();
                    let (path, root, key) = (path.clone(), root.clone(), key.clone());
                    let dirs = dirs.clone();
                    let delete_branch = branch_too.as_ref().is_some_and(|c| c.get());
                    cx.spawn(async move |this, cx| {
                        let p2 = path.clone();
                        let result = cx.background_spawn(async move { git::delete_worktree(&root, &p2, delete_branch) }).await;
                        let _ = this.update(cx, |ws, cx| {
                            ws.worktree_busy.remove(&busy);
                            match result {
                                Ok(note) => {
                                    // Its tabs go with it; the project moves to its main folder with that folder's own tabs.
                                    ws.close_tabs_under(&dirs, cx);
                                    ws.last_tab.remove(&format!("wt:{}", path.display()));
                                    ws.naming.remove(&busy);
                                    if ws.state.worktree_choice.get(&key) == Some(&path) { ws.state.worktree_choice.remove(&key); }
                                    ws.state.worktree_labels.remove(&busy); ws.state.named_worktrees.remove(&busy);
                                    ws.save_state();
                                    crate::ui::toast(note.map(|n| format!("Worktree deleted. {n}")).unwrap_or_else(|| "Worktree deleted".into()), cx);
                                    // The project moves to its main folder when this one was in use (`rebuild` refreshes it).
                                    ws.rebuild(cx);
                                }
                                Err(e) => crate::ui::toast(format!("Couldn't delete the worktree: {e}"), cx),
                            }
                            cx.notify();
                        });
                    }).detach();
                }, window, cx);
            });
        }).detach();
    }

    /// Rich (rendered) or Source view of the active Markdown / HTML file.
    pub(crate) fn set_rich_view(&mut self, rich: bool, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab { if let Some(Tab { kind: TabKind::File(f), .. }) = self.tabs.iter_mut().find(|t| t.id == id) { f.rich = rich; } }
        cx.notify();
    }

    /// Notes what a finished upload sent, for the server's mark: each uploaded file with its stamp, and, when this
    /// was "upload what's waiting" and nothing failed, the mark moves to the commit it started from.
    fn record_upload(&mut self, tab: u64, transfer: u64, complete: bool, cx: &mut Context<Self>) {
        let Some((conn, root)) = self.remote(tab).and_then(|t| Some((t.conn.clone(), t.project_root.clone()?))) else { return };
        let key = upload_key(&conn, &root);
        // Only the transfer that carried all the waiting files moves the mark (not a later, smaller upload).
        let carried = self.transfers.iter().find(|t| t.id == transfer).map(|t| t.plan.items.len() + t.plan.skipped.len()).unwrap_or(0);
        let advance = self.upload_advance.take_if(|(k, _, n)| k == &key && carried >= *n).map(|(_, c, _)| c);
        let Some(mark) = self.state.upload_marks.get_mut(&key) else { return };
        if let (true, Some(commit)) = (complete, advance) { mark.commit = commit; mark.files.clear(); }
        else if let Some(t) = self.transfers.iter().find(|t| t.id == transfer) {
            for item in t.plan.items.iter().filter(|i| !t.remaining.iter().any(|r| r.remote == i.remote)) {
                if let (Ok(rel), Some(stamp)) = (item.local.strip_prefix(&root), file_stamp(&item.local)) {
                    mark.files.insert(rel.to_string_lossy().replace('\\', "/"), stamp);
                }
            }
        }
        self.save_state();
        self.refresh_git(cx);
    }

    /// Starts tracking what a server has of the current project: since `commit`, or as it is now (None).
    pub(crate) fn track_uploads(&mut self, conn: Connection, commit: Option<String>, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let commit = commit.or_else(|| git::head(&root)).unwrap_or_default();
        if commit.is_empty() { crate::ui::toast("This folder has no commits yet.", cx); return; }
        self.state.upload_marks.insert(upload_key(&conn, &root), crate::store::UploadMark { commit, files: Default::default() });
        self.save_state();
        self.refresh_git(cx);
    }

    /// Uploads everything a server is missing; when it all goes through, the server is up to date with HEAD.
    pub(crate) fn upload_pending(&mut self, conn: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let key = upload_key(&conn, &root);
        let files = self.pending_uploads.get(&key).map(|p| p.files.clone()).unwrap_or_default();
        if files.is_empty() { crate::ui::toast(format!("{} is up to date.", conn.name), cx); return; }
        if let Some(head) = git::head(&root) { self.upload_advance = Some((key, head, files.len())); }
        self.upload_to_conn(conn, files, window, cx);
    }

    /// An app's Deploy when a server is how it ships: with `build`, runs it and uploads the connection's whole
    /// local folder (the build output) once it succeeds; without, uploads what the server is missing.
    pub(crate) fn deploy_upload(&mut self, conn: Connection, root: PathBuf, build: Option<(PathBuf, crate::deploy::Command, String)>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((dir, command, name)) = build {
            self.upload_after.insert((dir.clone(), command.command.clone()), (conn, root));
            self.run_command(dir, command, name, window, cx);
            return;
        }
        let key = upload_key(&conn, &root);
        let current = self.current().map(|p| p.root.clone()) == Some(root.clone());
        self.select_root(&root, cx);
        let Some(mark) = self.state.upload_marks.get(&key).cloned() else {
            // Not tracked yet: ask what the server has, as the server row's Track uploads does.
            self.track_uploads_panel(conn, window, cx);
            return;
        };
        if current { self.upload_pending(conn, window, cx); return; }
        // Another project: its waiting files aren't counted yet, so work them out here.
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let (c, m) = (conn.clone(), mark);
            let (pending, head) = cx.background_spawn(async move {
                let uncommitted = git::status_and_changes(&r).map(|(_, c)| c).unwrap_or_default();
                (pending_for(&r, &c, &m, &uncommitted), git::head(&r))
            }).await;
            upd(&this, handle, cx, move |ws, window, cx| {
                if pending.files.is_empty() { crate::ui::toast(format!("{} is up to date.", conn.name), cx); return; }
                if let Some(head) = head { ws.upload_advance = Some((key, head, pending.files.len())); }
                ws.upload_to_conn(conn, pending.files, window, cx);
            });
        }).detach();
    }

    /// After a successful build for `deploy_upload`: sends the connection's local folder (the build output).
    fn upload_output(&mut self, conn: Connection, root: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        match transfer::local_root(&root, &conn) {
            Ok(local) if local.is_dir() => self.upload_to_conn(conn, vec![local], window, cx),
            Ok(local) => crate::ui::toast(format!("The build didn't create {}.", local.display()), cx),
            Err(e) => crate::ui::toast(e.to_string(), cx),
        }
    }

    /// A server tab from the last session: there, but not connected until asked (no password prompts on launch).
    fn open_tab_idle(&mut self, conn: Connection, project_root: Option<PathBuf>) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        let cwd = conn.remote_path.clone();
        self.tabs.push(Tab { id, kind: TabKind::Remote(RemoteTab { conn, project_root, status: Status::Idle, connect_generation: 0, list_generation: 0, search_generation: 0, session: None, creds: Credentials::default(), cwd, entries: vec![], selected: HashSet::new(), anchor: None, loading: false, list_error: None, sort: (0, true), filter: None, filter_open: false, search: None }) });
        id
    }

    /// Remembers the open tabs for the next launch (see `restore_session`).
    /// A tab as the session remembers it, to open it again (next launch, or Reopen Closed Tab). None for tabs
    /// that can't come back (SSH terminals, server files, diffs).
    fn saved_tab(&self, t: &Tab, cx: &App) -> Option<crate::store::SavedTab> {
        let mut saved = self.saved_tab_kind(t, cx)?;
        saved.project = self.tab_project(t, cx);
        Some(saved)
    }

    fn saved_tab_kind(&self, t: &Tab, cx: &App) -> Option<crate::store::SavedTab> {
        match &t.kind {
            TabKind::Terminal { view, title, agent } if agent.as_deref() != Some("ssh") => {
                let renamed = self.renamed_tabs.contains(&t.id);
                let r = view.read(cx);
                // What the tab reads: the name given to it, else the title its agent gave the session, so a tab
                // brought back before it starts still says what it is (not just "Claude Code").
                let name = if renamed { title.clone() } else { agent_title(r).unwrap_or_else(|| title.clone()) };
                Some(crate::store::SavedTab { chat: self.chat_tabs.contains_key(&t.id), renamed, used: self.tab_recency(t.id) as u64, ..saved_terminal(r, agent.clone(), Some(name)) })
            }
            TabKind::File(FileTab { origin: FileOrigin::Local(path), .. }) => Some(crate::store::SavedTab { kind: "file".into(), path: Some(path.clone()), ..Default::default() }),
            TabKind::Preview(v) if v.remote.is_none() => Some(crate::store::SavedTab { kind: "file".into(), path: Some(v.path.clone()), ..Default::default() }),
            TabKind::Home { root, name } => Some(crate::store::SavedTab { kind: "home".into(), path: Some(root.clone()), name: Some(name.clone()), ..Default::default() }),
            TabKind::Remote(r) => Some(crate::store::SavedTab { kind: "remote".into(), path: r.project_root.clone(), name: Some(r.conn.id.clone()), ..Default::default() }),
            TabKind::Changes(c) => Some(crate::store::SavedTab { kind: "changes".into(), path: Some(c.root.clone()), scope: Some(c.scope).filter(|s| *s != 0), commit: c.commit.clone(), ..Default::default() }),
            TabKind::Deploy(d) => Some(crate::store::SavedTab { kind: "deploy".into(), path: Some(d.dir.clone()), name: Some(d.id.clone()), ..Default::default() }),
            TabKind::Goals => Some(crate::store::SavedTab { kind: "goals".into(), ..Default::default() }),
            TabKind::Disk(_) => Some(crate::store::SavedTab { kind: "disk".into(), ..Default::default() }),
            TabKind::Graph(g) => Some(crate::store::SavedTab { kind: "graph".into(), path: Some(g.root.clone()), ..Default::default() }),
            _ => None,
        }
    }

    /// Writes state.json, except from a secondary window (see `secondary`).
    pub(crate) fn save_state(&self) { if !self.secondary { self.state.save(); } }

    /// Every terminal (a tab or the bottom panel) with the agent running in it: the tab's own, or the one typed in.
    fn agent_terminals(&self, cx: &App) -> Vec<(Entity<TerminalView>, String)> {
        let tabs = self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Terminal { view, agent, .. } => Some((view.clone(), agent.clone())), _ => None });
        let bottom = self.bottom_terms.iter().map(|v| (v.clone(), None));
        tabs.chain(bottom).filter_map(|(view, own)| {
            let agent = view.read(cx).active_agent.clone().or(own).filter(|a| a != "ssh")?;
            Some((view, agent))
        }).collect()
    }

    /// The terminals whose agent never says which conversation it is in (Antigravity, Copilot, OpenCode, Cursor,
    /// Kimi, Qwen, Droid), or Codex when its hook didn't say, and that have none yet: they are found by the agent's folder and the time it started.
    /// `all` looks at every one; otherwise a terminal whose agent has run for a while is looked at only now and then.
    fn session_looks(&self, all: bool, cx: &App) -> Vec<SessionLook> {
        let terms = self.agent_terminals(cx);
        let round = self.session_rounds;
        terms.iter().filter(|(_, a)| crate::resume::found_by_folder(a)).filter_map(|(view, agent)| {
            let r = view.read(cx);
            // An agent Parcel hasn't seen start has no start time to tell its conversation from older ones.
            let since = r.agent_started.filter(|_| r.agent_session.is_none())?;
            let fresh = since.elapsed().is_ok_and(|e| e < std::time::Duration::from_secs(180));
            if !(all || fresh || round % 5 == 0) { return None; }
            // Every other terminal's conversation is theirs, even one of the same CLI in the same folder.
            let taken = terms.iter().filter(|(o, _)| o != view).filter_map(|(o, _)| o.read(cx).agent_session.clone()).collect();
            Some(SessionLook { view: view.downgrade(), agent: agent.clone(), cwd: r.cwd.clone(), since: Some(since), taken })
        }).collect()
    }

    /// Gives each terminal the conversation found for it, unless it moved on while the folder was being read
    /// (the agent started again, or said which conversation it is in).
    fn apply_session_looks(&mut self, found: Vec<(SessionLook, Option<String>)>, cx: &mut Context<Self>) {
        let mut any = false;
        for (look, id) in found {
            let (Some(id), Some(view)) = (id, look.view.upgrade()) else { continue };
            view.update(cx, |t, cx| {
                if t.agent_session.is_none() && t.agent_started == look.since { t.agent_session = Some(id); any = true; cx.notify(); }
            });
        }
        // `parcel read --reply` reads the conversation it now knows.
        if any { self.sync_terminals(cx); }
    }

    /// Looks, in the background, for the conversation of every agent tab whose CLI never says which one it is, so the
    /// session saved with the tab brings it back when Parcel opens again (the CLI is told to continue it).
    fn find_agent_sessions(&mut self, cx: &mut Context<Self>) {
        if self.secondary { return; }
        self.session_rounds = self.session_rounds.wrapping_add(1);
        let looks = self.session_looks(false, cx);
        if looks.is_empty() { return; }
        let queries: Vec<SessionQuery> = looks.iter().map(SessionLook::query).collect();
        cx.spawn(async move |this, cx| {
            let ids = cx.background_spawn(async move { queries.iter().map(SessionLook::find).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |ws, cx| ws.apply_session_looks(looks.into_iter().zip(ids).collect(), cx));
        }).detach();
    }

    /// Before the session is saved for good (quitting, updating): the conversations not found yet, found now
    /// instead of at the next round.
    pub(crate) fn settle_agent_sessions(&mut self, cx: &mut Context<Self>) {
        if self.secondary { return; }
        let found = self.session_looks(true, cx).into_iter().map(|l| { let id = SessionLook::find(&l.query()); (l, id) }).collect();
        self.apply_session_looks(found, cx);
    }

    pub(crate) fn save_session(&mut self, cx: &App) {
        if self.secondary { return; }
        let mut tabs = vec![];
        let mut active = None;
        let mut place: HashMap<u64, usize> = HashMap::new();
        for t in &self.tabs {
            let saved = self.saved_tab(t, cx);
            if let Some(s) = saved { if self.active_tab == Some(t.id) { active = Some(tabs.len()); } place.insert(t.id, tabs.len()); tabs.push(s); }
        }
        // A second opinion stays linked to the agent it reviewed.
        for r in &self.reviews {
            if let (Some(&from), Some(&of)) = (place.get(&r.reviewer), place.get(&r.source)) {
                tabs[from].review_of = Some(of);
                tabs[from].review_sent = r.state == review::ReviewState::Sent;
            }
        }
        let bottom_tabs = self.bottom_terms.iter().map(|t| t.read(cx)).filter(|t| !t.exited).map(|t| saved_terminal(t, None, None)).collect();
        let mut fronts: Vec<(String, usize)> = self.last_tab.iter().filter_map(|(k, id)| place.get(id).map(|i| (k.clone(), *i))).collect();
        fronts.sort();
        self.state.session = crate::store::Session { tabs, active, fronts, welcome: self.welcome_open, bottom: vec![], bottom_tabs, bottom_open: self.terminal_open };
    }

    /// Reopens the last session's tabs: shells in their folders, CLI agents resuming their conversation
    /// (with the same permission mode as now), files and project pages. Remote connections are not
    /// reconnected on their own. Runs once the installed CLI tools are known. Which conversation each agent
    /// continues is worked out in the background first (it reads the CLIs' own folders), so launch never stalls.
    pub(crate) fn restore_session(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        // Kept (not taken): if Parcel is closed abruptly before the next save, the same tabs come back.
        let session = self.state.session.clone();
        if !self.state.settings.restore_session { self.session_restored = true; return; }
        // Older versions saved only the bottom terminals' folders.
        let bottom: Vec<crate::store::SavedTab> = if session.bottom_tabs.is_empty() {
            session.bottom.iter().map(|c| crate::store::SavedTab { kind: "terminal".into(), cwd: Some(c.clone()), ..Default::default() }).collect()
        } else { session.bottom_tabs.clone() };
        let handle = self.window;
        let mut folders: Vec<PathBuf> = self.manual.clone();
        for w in &self.state.workspaces { folders.extend(w.folders.iter().cloned()); }
        cx.spawn(async move |this, cx| {
            let (session, bottom, plans) = cx.background_spawn(async move {
                let mut session = session;
                // A terminal whose folder is gone (its worktree was deleted) comes back in its project's main
                // folder, its agent's conversation moved along so it continues there.
                for t in session.tabs.iter_mut() { rehome_saved_terminal(t, &folders); }
                let jobs = resume_jobs(session.tabs.iter().chain(&bottom));
                (session, bottom, plan_resumes(jobs))
            }).await;
            upd(&this, handle, cx, move |ws, window, cx| ws.restore_session_with(session, bottom, plans, window, cx));
        }).detach();
    }

    fn restore_session_with(&mut self, session: crate::store::Session, bottom: Vec<crate::store::SavedTab>, plans: Vec<Option<ResumePlan>>, window: &mut Window, cx: &mut Context<Self>) {
        // From now on the autosave may overwrite the saved session (not before it has been used).
        self.session_restored = true;
        let mut plans = plans.into_iter();
        let mut active = None;
        let mut made: HashMap<usize, u64> = HashMap::new();
        for (i, t) in session.tabs.iter().enumerate() {
            let plan = plans.next().flatten();
            let before = self.tabs.len();
            self.restore_tab(t, plan, window, cx);
            if self.tabs.len() > before { if let Some(tab) = self.tabs.last() { made.insert(i, tab.id); } }
            if self.tabs.len() > before { if let (Some(k), Some(tab)) = (&t.project, self.tabs.last()) { self.tab_homes.borrow_mut().insert(tab.id, k.clone()); } }
            if session.active == Some(i) && self.tabs.len() > before { active = self.tabs.last().map(|t| t.id); }
        }
        for (i, t) in session.tabs.iter().enumerate() {
            if let (Some(&reviewer), Some(&source)) = (made.get(&i), t.review_of.and_then(|of| made.get(&of))) {
                let state = if t.review_sent { review::ReviewState::Sent } else { review::ReviewState::Ready };
                self.reviews.push(review::Review::new(source, reviewer, state, false, self.state.settings.review_rounds, true));
            }
        }
        for (key, i) in &session.fronts { if let Some(&id) = made.get(i) { self.last_tab.insert(key.clone(), id); } }
        for t in &bottom {
            let plan = plans.next().flatten();
            let Some(cwd) = t.cwd.clone().filter(|c| c.is_dir()) else { continue };
            let (font, size) = self.terminal_font(cx);
            let (line, env, session) = match self.agent_launch(t, plan.as_ref()) { Some((_, line, env, _, session)) => (Some(line), env, session), None => (None, HashMap::new(), None) };
            let cwd = plan.as_ref().map(|p| p.cwd.clone()).filter(|c| c.is_dir() && line.is_some()).unwrap_or(cwd);
            if let Ok(spawned) = TerminalView::spawn_with(&cwd, &self.state.settings.shell, line.as_deref(), env) {
                let waiting = t.waiting;
                let view = cx.new(|cx| { let mut v = TerminalView::new(spawned, font, size, cx); v.agent_session = session; v.awaiting = waiting; v.keep_waiting = waiting; v });
                self.bottom_terms.push(view.clone());
                self.terminal = Some(view);
            }
        }
        self.terminal_open = session.bottom_open && !self.bottom_terms.is_empty();
        self.sync_terminals(cx);
        if let Some(id) = active { self.activate_tab(id, cx); }
        self.start_held_terminals(cx);
        // Which conversation was last spoken in only orders lists: read after the tabs are up, not beside them.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_secs(5)).await;
            let _ = this.update(cx, |ws, cx| ws.scan_tab_talk(cx));
        }).detach();
        cx.notify();
    }

    /// Agents come back held (see `TerminalView::held_with`): each one that runs holds its whole conversation in
    /// memory (a couple of hundred MB), and twenty at once push a laptop into swap, Parcel itself included. So
    /// only what is shown starts: the tab in front at once (any tab that is drawn starts by itself, see its
    /// `render`), then the other tabs of the shown project one after another, each when the one before has come
    /// up. A tab of another project starts when it is first shown.
    fn start_held_terminals(&mut self, cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            // The project list may still be loading: wait for it for a while.
            for _ in 0..80 {
                match this.update(cx, |ws, cx| ws.start_next_held(cx)) { Ok(true) => {} _ => break }
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            }
        }).detach();
    }

    /// One step of `start_held_terminals`: false once the shown tabs are all up.
    fn start_next_held(&mut self, cx: &mut Context<Self>) -> bool {
        let term_of = |t: &Tab| match &t.kind { TabKind::Terminal { view, .. } => Some(view.clone()), _ => None };
        if let Some(v) = self.active_tab.and_then(|id| self.tab(id)).and_then(term_of).filter(|v| v.read(cx).held()) { v.update(cx, |v, cx| { v.start(); cx.notify(); }); }
        let mut shown: Vec<(u128, usize, Entity<TerminalView>)> = self.visible_tabs(cx).into_iter()
            .filter_map(|id| { let i = self.tabs.iter().position(|t| t.id == id)?; Some((self.tab_recency(id), i, term_of(&self.tabs[i])?)) }).collect();
        if shown.is_empty() { return true; }
        shown.sort_by_key(|(used, i, _)| (std::cmp::Reverse(*used), *i));
        if shown.iter().any(|(_, _, v)| v.read(cx).starting()) { return true; }
        match shown.into_iter().find(|(_, _, v)| v.read(cx).held()) {
            Some((_, _, v)) => { v.update(cx, |v, cx| { v.start(); cx.notify(); }); true }
            None => false,
        }
    }

    /// How a saved terminal's agent starts again: its command, the shell line (continuing its conversation as
    /// `plan` says, with the current permission mode), environment, name and conversation. None for a shell.
    fn agent_launch(&self, t: &crate::store::SavedTab, plan: Option<&ResumePlan>) -> Option<(String, String, HashMap<String, String>, String, Option<String>)> {
        let agent = saved_agent(t)?;
        let base = crate::resume::base(agent);
        let known = crate::agents::cli_tools();
        let mut tool = self.cli_tools.iter().chain(&known).find(|c| c.command == agent).or_else(|| self.cli_tools.iter().chain(&known).find(|c| crate::resume::base(&c.command) == base)).cloned()
            // An agent started by typing its name in a shell, not one of the New menu's tools.
            .unwrap_or_else(|| crate::agents::CliTool { key: base.clone(), name: base.clone(), command: agent.to_string(), args: vec![] });
        if let Some(plan) = plan { tool.args.splice(0..0, plan.args.iter().cloned()); }
        let (tool, env) = tool.with_bypass(self.state.settings.bypass_permissions);
        let line = tool.line_for_shell(&self.state.settings.shell);
        Some((tool.command.clone(), line, env, tool.name.clone(), plan.and_then(|p| p.session.clone())))
    }

    fn launch_terminal(&mut self, cwd: PathBuf, title: String, agent: Option<String>, command: Option<String>, env: HashMap<String, String>, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        self.launch_terminal_as(cwd, title, agent, command, env, false, window, cx)
    }

    /// `launch_terminal`; `held` opens the tab with its process waiting its turn (see `start_held_terminals`).
    #[allow(clippy::too_many_arguments)]
    fn launch_terminal_as(&mut self, cwd: PathBuf, title: String, agent: Option<String>, command: Option<String>, env: HashMap<String, String>, held: bool, window: &mut Window, cx: &mut Context<Self>) -> Option<Entity<TerminalView>> {
        self.new_menu = false;
        let (font, size) = self.terminal_font(cx);
        let spawned = if held { TerminalView::held_with(&cwd, &self.state.settings.shell, command.as_deref(), env) } else {
            match TerminalView::spawn_with(&cwd, &self.state.settings.shell, command.as_deref(), env) {
                Ok(s) => s,
                Err(e) => { crate::ui::toast(format!("Could not start terminal: {e}"), cx); return None; }
            }
        };
        let view = self.terminal_view(spawned, agent.as_deref(), font, size, window, cx);
        let id = self.next_id; self.next_id += 1;
        self.touch(Some(cwd));
        self.tabs.push(Tab { id, kind: TabKind::Terminal { view: view.clone(), title, agent } });
        self.active_tab = Some(id); self.reveal_tab.set(true); self.settings_page = None;
        view.update(cx, |v, cx| v.focus(window, cx));
        self.sync_terminals(cx);
        cx.notify();
        Some(view)
    }

    /// The view of a terminal just spawned, wired to the workspace.
    fn terminal_view(&mut self, spawned: terminal::Spawned, agent: Option<&str>, font: Font, size: Pixels, window: &mut Window, cx: &mut Context<Self>) -> Entity<TerminalView> {
        let view = cx.new(|cx| { let mut terminal = TerminalView::new(spawned, font, size, cx); terminal.local_files = agent != Some("ssh"); terminal.agent = agent.is_some_and(|a| a != "ssh"); terminal });
        cx.subscribe(&view, |_, _, _: &terminal::TerminalReady, cx| cx.notify()).detach();
        // An agent with no Stop hook: its screen going quiet is its turn ending.
        cx.subscribe_in(&view, window, |ws, view, _: &terminal::TurnQuiet, window, cx| {
            let (id, agent) = { let v = view.read(cx); (v.id.clone(), v.active_agent.clone()) };
            if agent.as_deref().is_some_and(|a| !crate::hooks::reports_turns(a)) { ws.review_turn_ended(&id, window, cx); }
            // An agent with hooks went quiet without a Stop: a turn the person stopped (Esc sends none).
            else { ws.review_went_quiet(&id, cx); }
            // `parcel ls` shows it idle now.
            ws.sync_terminals(cx);
        }).detach();
        view
    }

    /// Starts the agent of terminal tab `tab` again, in place and in its own conversation: a CLI that reads its
    /// login only when it starts (Codex) moves to the account just switched to. Not an agent at work (it would be cut
    /// short) nor one whose conversation isn't known (it would start over); false when it wasn't restarted.
    pub(crate) fn restart_agent_tab(&mut self, tab: u64, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some((old, own)) = self.tabs.iter().find(|t| t.id == tab).and_then(|t| match &t.kind { TabKind::Terminal { view, agent, .. } => Some((view.clone(), agent.clone())), _ => None }) else { return false };
        let saved = {
            let r = old.read(cx);
            if r.busy || r.exited || r.agent_session.is_none() { return false; }
            saved_terminal(r, own, None)
        };
        let (Some(agent), Some(cwd)) = (saved.agent.clone(), saved.cwd.clone().filter(|c| c.is_dir())) else { return false };
        let (args, session) = crate::resume::args(&agent, saved.session.as_deref(), &cwd, &mut crate::resume::Claims::default());
        if session.is_none() { return false; }
        let plan = ResumePlan { args, session, cwd: cwd.clone() };
        let Some((_, line, env, _, session)) = self.agent_launch(&saved, Some(&plan)) else { return false };
        let Ok(spawned) = TerminalView::spawn_with(&cwd, &self.state.settings.shell, Some(&line), env) else { return false };
        let (font, size) = self.terminal_font(cx);
        let view = self.terminal_view(spawned, Some(&agent), font, size, window, cx);
        view.update(cx, |v, _| v.agent_session = session);
        let chat = self.chat_tabs.contains_key(&tab);
        if chat { self.set_chat(tab, false, window, cx); }
        if let Some(Tab { kind: TabKind::Terminal { view: v, .. }, .. }) = self.tabs.iter_mut().find(|t| t.id == tab) { *v = view; }
        // The old process ends with its view (nothing else holds it now).
        if chat { self.set_chat(tab, true, window, cx); }
        drop(old);
        self.sync_terminals(cx);
        cx.notify();
        true
    }

    /// After a switch of `tool`'s account: its agent tabs that read the login only when they start (Codex) start
    /// again in their conversations, the ones at work when their turn ends. Claude Code moves by itself.
    pub(crate) fn restart_after_switch(&mut self, tool: &str, window: &mut Window, cx: &mut Context<Self>) -> (usize, usize) {
        if tool != "codex" { return (0, 0); }
        let tabs: Vec<(u64, Entity<TerminalView>)> = self.tabs.iter().filter_map(|t| match &t.kind {
            TabKind::Terminal { view, agent, .. } => {
                let a = view.read(cx).active_agent.clone().or(agent.clone())?;
                (crate::resume::base(&a) == tool && !view.read(cx).exited).then(|| (t.id, view.clone()))
            }
            _ => None,
        }).collect();
        let (mut now, mut later) = (0, 0);
        for (id, view) in tabs {
            if view.read(cx).busy { self.restart_after_turn.insert(view.read(cx).id.clone()); later += 1; }
            else if self.restart_agent_tab(id, window, cx) { now += 1; }
        }
        (now, later)
    }

    /// Opens one remembered tab (see `saved_tab`); `plan` resumes an agent terminal's conversation.
    fn restore_tab(&mut self, t: &crate::store::SavedTab, plan: Option<ResumePlan>, window: &mut Window, cx: &mut Context<Self>) {
        // Bringing back a tab isn't using its project: its last use stays what it was.
        self.restoring = true;
        self.restore_tab_inner(t, plan, window, cx);
        self.restoring = false;
    }

    fn restore_tab_inner(&mut self, t: &crate::store::SavedTab, plan: Option<ResumePlan>, window: &mut Window, cx: &mut Context<Self>) {
        match t.kind.as_str() {
            "terminal" => {
                let Some(cwd) = t.cwd.clone().filter(|c| c.is_dir()) else { return };
                match self.agent_launch(t, plan.as_ref()) {
                    Some((command, line, env, name, session)) => {
                        let cwd = plan.as_ref().map(|p| p.cwd.clone()).filter(|c| c.is_dir()).unwrap_or(cwd);
                        let title = t.name.clone().unwrap_or(name);
                        // Agents come back held and start a few at a time, the one in front first.
                        let view = self.launch_terminal_as(cwd, title, Some(command), Some(line), env, true, window, cx);
                        let Some(view) = view else { return };
                        if let Some(id) = session { view.update(cx, |v, _| v.agent_session = Some(id)); }
                        if t.waiting { view.update(cx, |v, _| { v.awaiting = true; v.keep_waiting = true; }); }
                        if t.renamed { if let Some(id) = self.tabs.last().map(|x| x.id) { self.renamed_tabs.insert(id); } }
                        // Its place among the sessions is where it was: the last time it was used.
                        if t.used > 0 { if let Some(id) = self.tabs.last().map(|x| x.id) { self.tab_used.insert(id, t.used as u128); } }
                        // It was shown as chat when the session was saved.
                        if t.chat {
                            let tab = self.tabs.iter().find(|x| matches!(&x.kind, TabKind::Terminal { view: v, .. } if *v == view)).map(|x| x.id);
                            if let Some(tab) = tab { self.set_chat(tab, true, window, cx); }
                        }
                    }
                    None => { let title = t.name.clone().unwrap_or_else(|| "Terminal".into()); self.launch_terminal(cwd, title, None, t.command.clone().filter(|c| !c.trim().is_empty()), HashMap::new(), window, cx); }
                }
            }
            "file" => { if let Some(p) = t.path.clone().filter(|p| p.is_file()) { self.open_local_file(p, window, cx); } }
            "home" => { if let Some(p) = t.path.clone().filter(|p| p.is_dir()) { let name = t.name.clone().unwrap_or_default(); self.open_home(p, name, cx); } }
            "goals" => self.open_goals(cx),
            "disk" => self.open_disk(cx),
            "graph" => { if let Some(p) = t.path.clone().filter(|p| p.is_dir()) { self.open_graph(p, cx); } }
            "remote" => {
                let Some(conn_id) = t.name.clone() else { return };
                let conns = t.path.as_ref().and_then(|r| config::load_project(r).ok()).unwrap_or_default().into_iter().chain(self.globals.iter().cloned());
                if let Some(conn) = conns.into_iter().find(|c| c.id == conn_id) { self.open_tab_idle(conn, t.path.clone()); }
            }
            "changes" => {
                let Some(p) = t.path.clone().filter(|p| p.is_dir()) else { return };
                self.select_root(&p, cx);
                match t.commit.clone() {
                    Some((hash, short, subject)) => self.open_commit_changes(hash, short, subject, None, cx),
                    None => self.open_changes_in(None, t.scope, cx),
                }
            }
            "deploy" => {
                let (Some(dir), Some(tid)) = (t.path.clone(), t.name.clone()) else { return };
                let target = self.deploys.values().flatten().find(|x| x.id == tid).cloned()
                    .or_else(|| crate::deploy::detect(&dir).into_iter().find(|x| x.id == tid));
                if let Some(target) = target { self.open_deploy(target, cx); }
            }
            _ => {}
        }
    }

    /// The terminal (bottom panel or tab) whose process is one of `ancestors` (a server's parent chain):
    /// its tab id (0 for the bottom terminal), title, and the folder and command it was started with.
    pub fn terminal_for(&self, ancestors: &[u32], cx: &App) -> Option<(u64, String, Option<(PathBuf, String)>)> {
        for view in &self.bottom_terms {
            if view.read(cx).pid().is_some_and(|pid| ancestors.contains(&pid)) {
                let command = self.running_cmds.iter().find(|(_, w)| w.upgrade().as_ref() == Some(view)).map(|(k, _)| k.clone());
                let title = view.read(cx).title.clone().unwrap_or_else(|| "Terminal".into());
                return Some((0, title, command));
            }
        }
        self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::Terminal { view, title, .. } if view.read(cx).pid().is_some_and(|pid| ancestors.contains(&pid)) => {
                let command = self.running_cmds.iter().find(|(_, w)| w.upgrade().as_ref() == Some(view)).map(|(k, _)| k.clone());
                Some((t.id, title.clone(), command))
            }
            _ => None,
        })
    }

    /// The terminal running `command` in `dir`, while it is still active.
    pub(crate) fn running_command(&self, dir: &Path, command: &str, _cx: &App) -> Option<Entity<TerminalView>> {
        self.running_cmds.get(&(dir.to_path_buf(), command.to_string())).and_then(|w| w.upgrade())
    }

    fn reload_open_trees(&mut self, cx: &mut Context<Self>) {
        let dirs: Vec<PathBuf> = self.tree.keys().cloned().collect();
        for d in dirs {
            self.load_tree(d, cx);
        }
        self.refresh_git(cx);
    }

    fn on_hook_event(&mut self, ev: crate::hooks::HookEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.event.as_str() {
            "cli_open" => {
                if let Some(arg) = ev.arg {
                    let path = PathBuf::from(arg);
                    if path.is_dir() {
                        self.open_projects(vec![path], cx);
                    } else if path.exists() {
                        self.select_root(&path, cx);
                        self.open_local_file(path, window, cx);
                    } else {
                        crate::ui::toast(format!("File not found: {}", path.display()), cx);
                    }
                    cx.activate(true);
                }
                return;
            }
            "cli_diff" => {
                if let Some(arg) = ev.arg {
                    let path = PathBuf::from(arg);
                    self.select_root(&path, cx);
                    self.open_diff(path, cx);
                    cx.activate(true);
                }
                return;
            }
            "cli_project" => {
                if let Some(arg) = ev.arg {
                    self.open_projects(vec![PathBuf::from(arg)], cx);
                    cx.activate(true);
                }
                return;
            }
            "cli_ship" => {
                self.ship(window, cx);
                cx.activate(true);
                return;
            }
            "cli_refresh" => {
                self.reload_open_trees(cx);
                return;
            }
            "cli_toast" => {
                if let Some(msg) = ev.arg.filter(|s| !s.is_empty()) {
                    crate::ui::toast(msg, cx);
                }
                return;
            }
            "cli_bypass" => {
                if let Some(arg) = ev.arg {
                    let on = matches!(arg.trim(), "1" | "on" | "true");
                    self.state.settings.bypass_permissions = on;
                    crate::hooks::set_bypass_permissions(on);
                    self.save_state();
                    cx.notify();
                }
                return;
            }
            _ => {}
        }

        let target_view = self
            .bottom_terms
            .iter()
            .chain(self.tabs.iter().filter_map(|t| match &t.kind {
                TabKind::Terminal { view, .. } => Some(view),
                _ => None,
            }))
            .find(|v| v.read(cx).id == ev.terminal_id)
            .cloned();

        // The first thing asked in a new worktree names it (branch, label, tab title).
        if ev.event == "UserPromptSubmit" {
            let tab = target_view.as_ref().and_then(|v| self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view, .. } if view == v)).map(|t| t.id));
            if let Some(id) = tab {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                self.tab_talk.insert(id, now);
            }
        }
        if target_view.is_some() && ev.event == "UserPromptSubmit" {
            if let (Some(cwd), Some(prompt)) = (ev.cwd.clone(), ev.prompt.clone()) { self.name_worktree(PathBuf::from(cwd), prompt, ev.terminal_id.clone(), cx); }
        }

        let mut should_refresh = false;
        // What this event means for a notification: (kind, the tab's title, what happened, conversation).
        let mut noted: Option<(notifications::NoteKind, String, String, Option<String>)> = None;
        let tab_id = self.tab_of_terminal(&ev.terminal_id, cx);
        // A conversation id replaces the tab's only once its transcript exists: a session that never got a
        // message (a /clear left empty, a second start) would otherwise take the real conversation's place.
        let kept_session = ev.session_id.clone().filter(|_| crate::resume::transcript_written(ev.transcript_path.as_deref()));
        let ask = ev.ask();
        if let Some(view) = target_view {
            {
                let r = view.read(cx);
                let agent = ev.agent.clone().or_else(|| r.active_agent.clone()).map(|a| notifications::agent_name(&a));
                let title = r.title.as_deref().map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()).filter(|t| !t.is_empty())
                    .or_else(|| r.cwd.file_name().map(|n| n.to_string_lossy().to_string())).unwrap_or_else(|| "Terminal".into());
                let session = kept_session.clone().or_else(|| r.agent_session.clone());
                let took = self.notes.started.get(&ev.terminal_id).map(|t| t.elapsed().as_secs()).unwrap_or(0);
                let asks = matches!(ev.tool_name.as_deref(), Some("permission_prompt" | "approval_required" | "elicitation_dialog"));
                // An agent asking the person a question (Claude Code's AskUserQuestion, a plan to approve) waits for them.
                let question = ev.event == "PreToolUse" && matches!(ev.tool_name.as_deref(), Some("AskUserQuestion" | "ExitPlanMode"));
                // What it asks, said in the notification ("Claude Code: Which database? · Postgres / SQLite"), so
                // each one tells something new rather than repeating the tab's name.
                let waiting = |fallback: &str| {
                    let who = agent.clone().unwrap_or_else(|| "The agent".into());
                    match &ask { Some(a) => format!("{who}: {a}"), None => format!("{who} {fallback}") }
                };
                match ev.event.as_str() {
                    _ if question => noted = Some((notifications::NoteKind::Waiting, title, waiting("is asking you something"), None)),
                    "PermissionRequest" => noted = Some((notifications::NoteKind::Waiting, title, waiting("needs your approval"), None)),
                    "Notification" | "notification" if asks => noted = Some((notifications::NoteKind::Waiting, title, waiting("is asking you something"), None)),
                    // A turn worth hearing about: one that ran for a while.
                    "Stop" if agent.is_some() && took >= 15 => noted = Some((notifications::NoteKind::Done, title, format!("{} finished", agent.unwrap_or_default()), session)),
                    "shell_end" if agent.is_none() && took >= 30 && ev.exit_code.is_some_and(|c| c != 0) =>
                        noted = Some((notifications::NoteKind::Failed, r.active_command.clone().unwrap_or(title), format!("Failed with status {} after {}", ev.exit_code.unwrap_or(1), crate::ui::notifications::duration(took)), None)),
                    _ => {}
                }
            }
            match ev.event.as_str() {
                "UserPromptSubmit" | "shell_start" => { self.notes.started.insert(ev.terminal_id.clone(), std::time::Instant::now()); }
                "Stop" | "shell_end" | "session_end" => { self.notes.started.remove(&ev.terminal_id); }
                _ => {}
            }
            // An agent finished a turn: a second opinion it gave is ready, one waiting for it goes in.
            if ev.event == "Stop" { self.review_turn_ended(&ev.terminal_id, window, cx); }
            // Its account was switched while it worked: it starts again in its conversation now that the turn is over.
            if ev.event == "Stop" && self.restart_after_turn.remove(&ev.terminal_id) {
                if let Some(tab) = tab_id { cx.defer_in(window, move |ws, window, cx| { ws.restart_agent_tab(tab, window, cx); }); }
            }
            if matches!(ev.event.as_str(), "Interrupt" | "interrupt" | "StopCancelled" | "stop_cancelled" | "session_end") { self.review_cut_short(&ev.terminal_id, cx); }
            // An agent finished a turn in this project: work out the next step right away.
            if ev.event == "Stop" {
                let cwd = ev.cwd.as_deref().map(PathBuf::from).unwrap_or_else(|| view.read(cx).cwd.clone());
                if self.current().is_some_and(|p| cwd.starts_with(&p.root)) { self.check_ship(cx); }
            }
            view.update(cx, |term, cx| {
                if let Some(id) = kept_session.clone() { term.agent_session = Some(id); }
                if let Some(cwd) = ev.cwd.as_deref().map(PathBuf::from).filter(|p| p.is_dir()) {
                    if term.cwd != cwd {
                        term.cwd = cwd;
                        should_refresh = true;
                    }
                }
                match ev.event.as_str() {
                    "agent_start" => {
                        // Interactive CLI agent TUI has launched: waiting at its prompt, or working on the one it
                        // was started with.
                        term.agent_came_up();
                        // A tab that came back waiting stays so: its conversation still waits for the person.
                        term.needs_attention = false;
                        term.ask = None;
                        if !std::mem::take(&mut term.keep_waiting) { term.awaiting = false; }
                        term.last_command_exit = None;
                        term.active_tool = None;
                        if !term.ready {
                            term.ready = true;
                            cx.emit(terminal::TerminalReady);
                        }
                        if let Some(agent) = ev.agent.clone() {
                            term.agent_started = Some(std::time::SystemTime::now() - std::time::Duration::from_secs(2));
                            // An agent that never says its conversation: a new start is a new one, unless it was
                            // started to continue the one the tab has (its id is on the command line).
                            if crate::resume::reports_nothing(&agent) && term.agent_session.as_ref().is_some_and(|s| !ev.command.as_deref().unwrap_or("").contains(s.as_str())) {
                                term.agent_session = None;
                            }
                            term.active_agent = Some(agent.clone());
                            term.active_command = Some(agent);
                        }
                    }
                    "shell_start" | "UserPromptSubmit" => {
                        term.busy = true;
                        term.needs_attention = false;
                        term.awaiting = false;
                        term.ask = None;
                        term.last_command_exit = None;
                        if let Some(cmd) = ev.command.clone() {
                            // A lint, test or build typed here: remembered with its exit status when it ends (the monitor's Checks).
                            if ev.event == "shell_start" { crate::servers::command_started(&ev.terminal_id, &cmd, &term.cwd); }
                            term.active_command = Some(cmd);
                        }
                    }
                    "PreToolUse" if matches!(ev.tool_name.as_deref(), Some("AskUserQuestion" | "ExitPlanMode")) => {
                        // A question for the person: the agent waits for them, not working.
                        term.busy = false;
                        term.needs_attention = true;
                        term.awaiting = true;
                        term.ask = ask.clone();
                        term.active_tool = None;
                    }
                    "PreToolUse" | "ToolActivity" => {
                        term.busy = true;
                        term.needs_attention = false;
                        term.awaiting = false;
                        term.ask = None;
                        if let Some(tool) = ev.tool_name.clone() {
                            term.active_tool = Some(tool);
                        }
                    }
                    "PostToolUse" => {
                        // The tool ran: what it waited for (an approval, an answer) is given.
                        term.busy = true;
                        term.awaiting = false;
                        term.active_tool = None;
                        should_refresh = true;
                    }
                    "PermissionRequest" => {
                        term.busy = false;
                        term.needs_attention = true;
                        term.awaiting = true;
                        term.ask = ask.clone();
                    }
                    "Notification" | "notification" => {
                        if matches!(
                            ev.tool_name.as_deref(),
                            Some("permission_prompt" | "idle_prompt" | "approval_required" | "elicitation_dialog")
                        ) {
                            // A notification after the question or approval request ("Claude needs your
                            // permission…") keeps the more precise ask already known.
                            if !term.needs_attention || term.ask.is_none() { term.ask = ask.clone(); }
                            term.busy = false;
                            term.needs_attention = true;
                            term.awaiting = true;
                        }
                    }
                    "Stop" => {
                        term.busy = false;
                        term.awaiting = false;
                        term.active_tool = None;
                        should_refresh = true;
                    }
                    "session_end" | "shell_end" | "cwd_sync" => {
                        if ev.event != "cwd_sync" { term.awaiting = false; }
                        term.busy = false;
                        term.active_agent = None;
                        term.active_command = None;
                        term.active_tool = None;
                        if let Some(code) = ev.exit_code {
                            term.last_command_exit = Some(code);
                            if ev.event == "shell_end" { crate::servers::command_finished(&ev.terminal_id, code); }
                        }
                        should_refresh = true;
                    }
                    "Interrupt" | "interrupt" | "StopCancelled" | "stop_cancelled" => {
                        term.busy = false;
                        term.awaiting = false;
                        term.active_tool = None;
                    }
                    _ => {}
                }
                cx.notify();
            });
        }
        self.follow_active_tab(cx);
        self.sync_terminals(cx);
        if should_refresh {
            self.reload_open_trees(cx);
        }
        if let Some((kind, title, body, session)) = noted {
            // The tab already in front of the user needs no notification, even with "only in the background" off.
            let in_front = window.is_window_active() && tab_id.is_some() && tab_id == self.active_tab && self.settings_page.is_none();
            if !in_front { self.note(kind, tab_id, title, body, session, cx); }
        }
        cx.notify();
    }

    // ───────────────────────────── deploy targets ─────────────────────────────

    /// Deploy targets of a project folder, detected once in the background and cached.
    pub fn deploy_targets(&self, root: &Path) -> &[crate::deploy::Target] { self.deploys.get(root).map(Vec::as_slice).unwrap_or(&[]) }

    /// Detects a project's deploy targets and tools. Kept for a while; after that the next visit scans again
    /// in the background (the old list stays until the new one arrives), so added or edited configs show up.
    pub(crate) fn scan_deploys(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        const DEPLOY_TTL: std::time::Duration = std::time::Duration::from_secs(30);
        if self.deploys_raw.get(&root).is_some_and(|(at, _)| at.elapsed() < DEPLOY_TTL) { return; }
        self.deploys_raw.entry(root.clone()).or_insert_with(|| (std::time::Instant::now(), vec![])).0 = std::time::Instant::now();
        self.deploys.entry(root.clone()).or_default();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let found = cx.background_spawn(async move { crate::deploy::detect(&r) }).await;
            let _ = this.update(cx, |ws, cx| { ws.deploys_raw.insert(root.clone(), (std::time::Instant::now(), found)); ws.apply_deploy_envs(&root); cx.notify(); });
        }).detach();
    }

    /// Rescans now (menu: Rescan deploy targets).
    pub(crate) fn rescan_deploys(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.deploys_raw.remove(&root);
        self.scan_deploys(root, cx);
    }

    fn apply_deploy_envs(&mut self, root: &Path) {
        let Some((_, raw)) = self.deploys_raw.get(root) else { return };
        let applied = raw.iter().map(|t| crate::deploy::with_env(t, self.state.deploy_env.get(&t.id).map(String::as_str))).collect();
        self.deploys.insert(root.to_path_buf(), applied);
    }

    /// Chooses the environment a deploy target's commands use (None: its default). Remembered per target.
    pub(crate) fn set_deploy_env(&mut self, root: PathBuf, target: String, env: Option<String>, cx: &mut Context<Self>) {
        match env { Some(e) => { self.state.deploy_env.insert(target, e); } None => { self.state.deploy_env.remove(&target); } }
        self.save_state();
        self.apply_deploy_envs(&root);
        cx.notify();
    }

    /// Makes the project containing `path` the selected one, so Files / Changes / History match what is open.
    pub(crate) fn select_root(&mut self, path: &Path, cx: &mut Context<Self>) {
        let key = self.projects.iter().filter(|p| path.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()).map(|p| p.key.clone());
        if let Some(key) = key {
            if self.selected.as_ref() != Some(&key) { self.expanded.insert(key.clone()); self.selected = Some(key); self.refresh_project(cx); }
        }
    }

    /// Switches to a tab and to the project it belongs to.
    pub fn activate_tab(&mut self, id: u64, cx: &mut Context<Self>) {
        self.welcome_open = false;
        if id == 0 {
            self.terminal_open = true;
            if let Some(t) = self.terminal.clone() { t.update(cx, |v, _| { v.needs_attention = false; v.ask = None; }); }
            if let Some(root) = self.terminal.as_ref().map(|t| t.read(cx).cwd.clone()) { self.select_root(&root, cx); }
            cx.notify();
            return;
        }
        // A tab of another workspace's project (from a notification, say): that workspace first.
        if let Some(key) = self.tab(id).and_then(|t| self.tab_project(t, cx)).filter(|k| self.selected.as_ref() != Some(k)) {
            if let Some(ws) = self.other_ws_of(&key) {
                self.pending_select = Some((key, Some(id)));
                self.choose_workspace(ws, cx);
                return;
            }
        }
        self.active_tab = Some(id);
        self.deck_grid = false;
        if let Some(Tab { kind: TabKind::Terminal { view, .. }, .. }) = self.tab(id) {
            let v = view.clone();
            let chat = self.chat_tabs.contains_key(&id);
            // Shown as chat, its terminal isn't drawn, so nothing else would start a tab brought back held.
            v.update(cx, |term, _| { term.needs_attention = false; term.ask = None; if chat { term.start(); } });
            if chat { self.focus_chat.set(true); } else { self.focus_terminal.set(true); }
        }
        // The project is selected before the row is drawn, so the tab stays in the filtered row.
        let key = self.tab(id).and_then(|t| self.tab_project(t, cx));
        if let Some(key) = &key {
            if self.selected.as_ref() != Some(key) { self.expanded.insert(key.clone()); self.selected = Some(key.clone()); self.refresh_project(cx); }
            self.last_tab.insert(key.clone(), id);
            // A session in another worktree of the project (from the activity list, the deck, ⌥⌘↩): that worktree
            // comes into use, so the tab is in the row with its own files and changes.
            if let Some((_, wt)) = self.tab(id).and_then(|t| self.tab_worktree(t, cx)) {
                self.last_tab.insert(format!("wt:{}", wt.display()), id);
                if self.project_by_key(key).is_some_and(|p| p.root != wt) { self.use_worktree(key.clone(), wt, cx); }
            }
            // The sidebar scrolls to the session's row: its worktree when it works in one, else its project.
            let cwd = match self.tab(id) { Some(Tab { kind: TabKind::Terminal { view, .. }, .. }) => Some(view.read(cx).cwd.clone()), _ => None };
            self.reveal_in_sidebar(key, cwd.as_deref());
        }
        // The goals are read again whenever their page comes to the front.
        if matches!(self.tab(id), Some(Tab { kind: TabKind::Goals, .. })) { self.load_goals(cx); }
        cx.notify();
    }

    /// The folder a tab works in: what decides which project it belongs to.
    pub(crate) fn tab_root(&self, tab: &Tab, cx: &App) -> Option<PathBuf> {
        match &tab.kind {
            TabKind::Remote(r) => r.project_root.clone(),
            TabKind::Deploy(d) => Some(d.dir.clone()),
            TabKind::File(FileTab { origin: FileOrigin::Local(p), .. }) => Some(p.clone()),
            TabKind::File(FileTab { origin: FileOrigin::Remote { tab, .. }, .. }) => self.remote(*tab).and_then(|r| r.project_root.clone()),
            TabKind::Terminal { view, .. } => Some(view.read(cx).cwd.clone()),
            TabKind::Diff { path, .. } => Some(path.clone()),
            TabKind::Preview(v) => match v.remote { Some(tab) => self.remote(tab).and_then(|r| r.project_root.clone()), None => Some(v.path.clone()) },
            TabKind::Home { root, .. } => Some(root.clone()),
            TabKind::Changes(c) => Some(c.root.clone()),
            TabKind::Goals => None,
            TabKind::Disk(_) => None,
            TabKind::Graph(g) => Some(g.root.clone()),
        }
    }

    /// The project a tab belongs to: the deepest project root or worktree containing the tab's folder.
    pub(crate) fn tab_project(&self, tab: &Tab, cx: &App) -> Option<String> {
        let root = self.tab_root(tab, cx)?;
        match self.known_of(&root).map(|k| k.key.clone()) {
            Some(key) => { if self.tab_homes.borrow().get(&tab.id) != Some(&key) { self.tab_homes.borrow_mut().insert(tab.id, key.clone()); } Some(key) }
            // No project has this folder now: the one the tab was in, while that project is still known.
            None => self.tab_homes.borrow().get(&tab.id).filter(|k| self.known.iter().any(|p| &p.key == *k)).cloned(),
        }
    }

    /// Tabs in `project`'s row, in order: its own plus those of no project in any workspace (Goals, files
    /// outside every project). Other projects' tabs, this workspace's or another's, stay out.
    /// In a project with worktrees, only the tabs of the worktree in use are listed: each worktree keeps its own
    /// terminals, agents and files, and choosing another worktree shows its own. Hidden tabs keep running and are
    /// saved as before; only the row changes.
    fn tabs_of(&self, project: Option<&String>, cx: &App) -> Vec<u64> {
        let active = project.and_then(|k| self.project_by_key(k)).map(|p| p.root.clone());
        self.tabs.iter().filter(|t| match self.tab_project(t, cx) {
            None => true,
            Some(k) if Some(&k) != project => false,
            Some(_) => match (self.tab_worktree(t, cx), &active) { (Some((_, wt)), Some(root)) => wt == *root, _ => true },
        }).map(|t| t.id).collect()
    }

    /// A project by its key: in the list shown, else as last loaded.
    fn project_by_key(&self, key: &str) -> Option<&Project> {
        self.projects.iter().find(|p| p.key == key).or_else(|| self.project_cache.get(key).map(|(_, p)| p))
    }

    /// The project and worktree (the deepest one containing the tab's folder) a tab works in, for a project that
    /// has more than one worktree. None for a tab of no project, or a project without worktrees.
    pub(crate) fn tab_worktree(&self, tab: &Tab, cx: &App) -> Option<(String, PathBuf)> {
        let key = self.tab_project(tab, cx)?;
        let project = self.project_by_key(&key)?;
        if project.worktrees.is_empty() { return None; }
        // A home tab follows its project's worktree choice.
        if matches!(tab.kind, TabKind::Home { .. }) { return Some((key, project.root.clone())); }
        let root = self.tab_root(tab, cx)?;
        // A folder in none of its worktrees now (a worktree deleted under a running agent, its branch usually
        // merged or checked out in the main folder): the main folder's session.
        let wt = project.worktrees.iter().filter(|w| root.starts_with(&w.path)).max_by_key(|w| w.path.as_os_str().len())
            .or_else(|| project.worktrees.iter().find(|w| w.main))?.path.clone();
        Some((key, wt))
    }

    /// The tab of project `key` to bring forward when it is shown again, among its `visible` tabs: the one that was
    /// in front there last; failing that (closed, or not seen since a restart) the one used most recently, else
    /// its first. None when the project has no tab of its own.
    fn front_tab_of(&self, key: &str, visible: &[u64], cx: &App) -> Option<u64> {
        if let Some(id) = self.last_tab.get(key).copied().filter(|id| visible.contains(id)) { return Some(id); }
        self.latest_used(visible.iter().copied().filter(|id| self.tab(*id).is_some_and(|t| self.tab_project(t, cx).as_deref() == Some(key))))
    }

    /// Where coming back to project `key` lands, however it is switched to (the sidebar, ⌥⌘↑↓, the deck's
    /// shortcut, the welcome page, a worktree row): its tab that was in front last, else the one used most recently.
    pub(crate) fn tab_to_return_to(&self, key: &String, cx: &App) -> Option<u64> {
        let visible = self.tabs_of(Some(key), cx);
        self.front_tab_of(key, &visible, cx)
    }

    /// The one of `ids` that was in front most recently; the first when none of them was seen this run.
    fn latest_used(&self, ids: impl IntoIterator<Item = u64>) -> Option<u64> {
        let mut best: Option<u64> = None;
        for id in ids { if best.is_none_or(|b| self.tab_used.get(&id) > self.tab_used.get(&b)) { best = Some(id); } }
        best
    }

    /// The tab row's tabs: the selected project's, so other projects' terminals and files don't mix in.
    /// The tab in front is never taken out of the row, even for the moment its session has moved to another
    /// worktree and the project hasn't followed yet (see `follow_active_tab`).
    pub(crate) fn visible_tabs(&self, cx: &App) -> Vec<u64> {
        let mut ids = self.tabs_of(self.selected.as_ref(), cx);
        if let Some(a) = self.active_tab.filter(|a| !ids.contains(a)) {
            let same_project = self.tab(a).and_then(|t| self.tab_project(t, cx)).is_some_and(|k| Some(&k) == self.selected.as_ref());
            if same_project { let at = |id: &u64| self.tabs.iter().position(|t| t.id == *id).unwrap_or(0); let pos = ids.iter().position(|id| at(id) > at(&a)).unwrap_or(ids.len()); ids.insert(pos, a); }
        }
        ids
    }

    /// The session in front went to another worktree of its project (an agent that moved into one, a `cd` there):
    /// the project follows it, so the files, changes and history next to the conversation are the ones it works on.
    fn follow_active_tab(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab else { return };
        let Some((key, wt)) = self.tab(id).and_then(|t| self.tab_worktree(t, cx)) else { return };
        if self.selected.as_ref() != Some(&key) || self.project_by_key(&key).is_none_or(|p| p.root == wt) || !wt.is_dir() { return; }
        self.last_tab.insert(format!("wt:{}", wt.display()), id);
        self.use_worktree(key, wt, cx);
    }

    /// ⌃Tab / ⌃⇧Tab: the next (or previous) tab in the row, around the ends.
    pub(crate) fn cycle_tab(&mut self, dir: i32, cx: &mut Context<Self>) {
        let tabs = self.visible_tabs(cx);
        if tabs.is_empty() { return; }
        let n = tabs.len() as i32;
        let at = self.active_tab.and_then(|a| tabs.iter().position(|t| *t == a));
        let next = match at { Some(i) => (i as i32 + dir).rem_euclid(n) as usize, None if dir > 0 => 0, None => tabs.len() - 1 };
        self.activate_tab(tabs[next], cx);
    }

    /// ⌘1…⌘9: the n-th tab in the row; ⌘9 is the last one, as in browsers.
    pub(crate) fn go_to_tab(&mut self, n: usize, cx: &mut Context<Self>) {
        let tabs = self.visible_tabs(cx);
        if tabs.is_empty() { return; }
        let i = if n >= 9 { tabs.len() - 1 } else { n.saturating_sub(1).min(tabs.len() - 1) };
        self.activate_tab(tabs[i], cx);
    }

    /// The project's dashboard. One home tab is reused across projects, like a preview tab.
    /// The project a home tab at `root` belongs to: the one at that root, or the one it is another worktree of
    /// (the tab keeps the folder it was opened on while the project's worktree choice moves).
    pub(crate) fn home_project(&self, root: &Path) -> Option<&Project> {
        self.projects.iter().find(|pr| pr.root == root).or_else(|| self.projects.iter().find(|pr| pr.worktrees.iter().any(|w| w.path == root)))
    }

    pub fn open_home(&mut self, root: PathBuf, name: String, cx: &mut Context<Self>) {
        self.welcome_open = false;
        self.settings_page = None;
        if let Some(t) = self.tabs.iter_mut().find(|t| matches!(t.kind, TabKind::Home { .. })) {
            t.kind = TabKind::Home { root, name };
            let id = t.id;
            self.active_tab = Some(id);
        } else {
            let id = self.next_id;
            self.next_id += 1;
            self.tabs.insert(0, Tab { id, kind: TabKind::Home { root, name } });
            self.active_tab = Some(id);
        }
        self.reveal_tab.set(true);
        cx.notify();
    }

    pub fn open_deploy(&mut self, target: crate::deploy::Target, cx: &mut Context<Self>) {
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Deploy(d) if d.id == target.id)).map(|t| t.id) { self.reveal_tab.set(true); self.settings_page = None; self.activate_tab(id, cx); return; }
        self.select_root(&target.dir.clone(), cx);
        let id = self.next_id;
        self.next_id += 1;
        self.touch(self.current().map(|p| p.root.clone()));
        self.tabs.push(Tab { id, kind: TabKind::Deploy(target) });
        self.active_tab = Some(id); self.reveal_tab.set(true);
        self.settings_page = None;
        cx.notify();
    }

    /// Runs a command in the bottom terminal, in `dir`. Production commands ask first.
    pub fn run_command(&mut self, dir: PathBuf, command: crate::deploy::Command, target: String, window: &mut Window, cx: &mut Context<Self>) {
        // Clearing caches deletes folders: say which ones first.
        if command.label == "Clear cache" && !target.is_empty() {
            let (d, c) = (dir.clone(), command.clone());
            dialogs::confirm_here(self, format!("Clear build caches of {target}?"), format!("This runs `{}` in {}. The caches are rebuilt on the next build, which takes longer.", command.command, dir.display()), "Clear cache", move |ws, window, cx| {
                ws.run_command(d.clone(), c.clone(), String::new(), window, cx);
            }, window, cx);
            return;
        }
        if command.production {
            let (d, c) = (dir.clone(), command.clone());
            dialogs::confirm_here(self, format!("{} {target}?", command.label), format!("This runs `{}` in {} and publishes to production.", command.command, dir.display()), "Run", move |ws, window, cx| {
                let mut c = c.clone();
                c.production = false;
                ws.run_command(d.clone(), c, String::new(), window, cx);
            }, window, cx);
            return;
        }
        // Already running: reveal its terminal instead of starting it twice.
        if let Some(view) = self.running_command(&dir, &command.command, cx).filter(|v| !v.read(cx).exited) {
            if self.bottom_terms.contains(&view) {
                self.terminal = Some(view.clone());
                self.terminal_open = true;
                view.update(cx, |v, cx| v.focus(window, cx));
                cx.notify();
            } else if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Terminal { view: v, .. } if v == &view)).map(|t| t.id) {
                self.activate_tab(id, cx);
            }
            return;
        }
        let title = if target.is_empty() { command.label.clone() } else { format!("{} · {target}", command.label) };
        let key = (dir.clone(), command.command.clone());
        let label = command.label.clone();
        let (font, size) = self.terminal_font(cx);
        let spawned = match TerminalView::spawn_with(&dir, &self.state.settings.shell, Some(&command.command), HashMap::new()) {
            Ok(s) => s,
            Err(e) => { crate::ui::toast(format!("Could not start terminal: {e}"), cx); return; }
        };
        let header = format!("{title} ({})", command.command);
        let view = cx.new(|cx| {
            let mut terminal = TerminalView::new(spawned, font, size, cx);
            terminal.title = Some(header);
            terminal
        });
        // Each command gets its own tab in the bottom panel.
        self.bottom_terms.retain(|t| !t.read(cx).exited || self.terminal.as_ref() == Some(t));
        self.bottom_terms.push(view.clone());
        self.terminal = Some(view.clone());
        self.terminal_open = true;
        self.touch(Some(dir.clone()));
        self.running_cmds.insert(key.clone(), view.downgrade());
        view.update(cx, |v, cx| v.focus(window, cx));
        cx.notify();
        let started = std::time::Instant::now();
        let weak_view = view.downgrade();
        let handle = self.window;
        // Kept for the project page's Recent list once it ends.
        let record = crate::store::RunRecord {
            dir: dir.clone(), label: command.label.clone(), command: command.command.clone(),
            branch: self.projects.iter().filter(|p| dir.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()).and_then(|p| p.branch.clone()),
            started: std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0),
            secs: 0, code: None, deploy: view::command_group(&command) == 2,
        };
        // When it ends: keep the button's spinner visible long enough to be seen, then say how it went.
        cx.observe(&view, move |_ws, v, cx| {
            let (exited, code) = { let t = v.read(cx); (t.exited, t.exit_code) };
            if !exited { return; }
            let key = key.clone();
            let label = label.clone();
            let weak_view = weak_view.clone();
            let record = crate::store::RunRecord { secs: started.elapsed().as_secs(), code, ..record.clone() };
            let wait = std::time::Duration::from_millis(550).saturating_sub(started.elapsed());
            cx.spawn(async move |this, cx| {
                if !wait.is_zero() { cx.background_executor().timer(wait).await; }
                upd(&this, handle, cx, |ws, window, cx| {
                    let still_same = ws.running_cmds.get(&key).is_some_and(|w| w == &weak_view);
                    if still_same {
                        ws.running_cmds.remove(&key);
                        // A build started by Deploy: upload its output when it went through.
                        if let Some((conn, root)) = ws.upload_after.remove(&key) {
                            if code == Some(0) { ws.upload_output(conn, root, window, cx); }
                        }
                        ws.state.run_history.push(record);
                        let extra = ws.state.run_history.len().saturating_sub(200);
                        ws.state.run_history.drain(..extra);
                        ws.save_state();
                        match code { Some(0) => crate::ui::toast(format!("{label} finished"), cx), Some(c) => crate::ui::toast(format!("{label} failed (exit {c})"), cx), None => {} }
                        cx.notify();
                    }
                });
            }).detach();
        }).detach();
    }

    // ───────────────────────────── remote file actions ─────────────────────────────

    fn run_remote(&mut self, id: u64, op: impl std::future::Future<Output = anyhow::Result<()>> + Send + 'static, done: &'static str, cx: &mut Context<Self>) {
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let result = remote::run(op).await;
            upd(&this, handle, cx, move |ws, _window, cx| {
                match result { Ok(()) => { if !done.is_empty() { crate::ui::toast(done, cx); } } Err(e) => crate::ui::toast(format!("{e:#}"), cx) }
                if let Some(cwd) = ws.remote(id).map(|t| t.cwd.clone()) { ws.navigate(id, cwd, cx); }
            });
        }).detach();
    }

    pub fn new_remote_folder(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cwd) = self.remote(id).map(|t| t.cwd.clone()) else { return };
        dialogs::prompt(self, "New folder", format!("In {cwd}"), String::new(), "Create", move |ws, name, cx| {
            let Some(s) = ws.remote(id).and_then(|t| t.session.clone()) else { return };
            let path = remote::join(&cwd, &name);
            ws.run_remote(id, async move { s.create_dir(path).await }, "", cx);
        }, window, cx);
    }

    pub fn rename_remote(&mut self, id: u64, entry: Entry, window: &mut Window, cx: &mut Context<Self>) {
        dialogs::prompt(self, "Rename", String::new(), entry.name.clone(), "Rename", move |ws, name, cx| {
            if name == entry.name { return; }
            let Some(s) = ws.remote(id).and_then(|t| t.session.clone()) else { return };
            let to = remote::join(&remote::parent(&entry.path), &name);
            let from = entry.path.clone();
            ws.run_remote(id, async move { s.rename(from, to).await }, "", cx);
        }, window, cx);
    }

    /// A row of the server's list was dropped on one of its folders: it moves there, with the other selected rows
    /// when it is one of them.
    pub(crate) fn drop_move_remote(&mut self, drag: &terminal::RemoteDrag, dir: String, cx: &mut Context<Self>) {
        let entries = if self.remote(drag.tab).is_some_and(|r| r.selected.contains(&drag.lead.path)) { self.selected_entries(drag.tab) } else { vec![drag.lead.clone()] };
        self.move_remote(drag.tab, entries, dir, cx);
    }

    /// Moves `entries` into the folder `dir` of the server (one rename each). What is already in that folder is
    /// left alone (a rename never replaces), and a folder never goes into itself.
    pub fn move_remote(&mut self, id: u64, entries: Vec<Entry>, dir: String, cx: &mut Context<Self>) {
        let Some(s) = self.remote(id).and_then(|t| t.session.clone()) else { return };
        let inside = |e: &Entry| dir == e.path || dir.starts_with(&format!("{}/", e.path.trim_end_matches('/')));
        let moves: Vec<(String, String, String)> = entries.iter()
            .filter(|e| remote::parent(&e.path) != dir && !inside(e))
            .map(|e| (e.name.clone(), e.path.clone(), remote::join(&dir, &e.name))).collect();
        if moves.is_empty() { return; }
        self.run_remote(id, async move {
            let mut errors = vec![];
            for (name, from, to) in moves { if let Err(err) = s.rename(from, to).await { errors.push(format!("{name}: {err:#}")); } }
            if errors.is_empty() { Ok(()) } else { Err(anyhow::anyhow!(errors.join("\n"))) }
        }, "Moved", cx);
    }

    pub fn delete_remote(&mut self, id: u64, entries: Vec<Entry>, window: &mut Window, cx: &mut Context<Self>) {
        if entries.is_empty() { return; }
        let what = if entries.len() == 1 { format!("\"{}\"", entries[0].name) } else { format!("{} items", entries.len()) };
        let server = self.remote(id).map(|t| t.conn.name.clone()).unwrap_or_default();
        dialogs::confirm_here(self, format!("Delete {what}?"), format!("This deletes them on {server}. It cannot be undone. Folders are deleted only when empty."), "Delete", move |ws, _, cx| {
            let Some(s) = ws.remote(id).and_then(|t| t.session.clone()) else { return };
            let list = entries.clone();
            ws.run_remote(id, async move {
                let mut errors = vec![];
                for e in list { if let Err(err) = s.remove(e.path.clone(), e.is_dir).await { errors.push(format!("{}: {err:#}", e.name)); } }
                if errors.is_empty() { Ok(()) } else { Err(anyhow::anyhow!(errors.join("\n"))) }
            }, "Deleted", cx);
        }, window, cx);
    }

    pub fn drop_upload(&mut self, id: u64, files: Vec<PathBuf>, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.remote(id) else { return };
        let Some(session) = tab.session.clone() else { crate::ui::toast("Connect first.", cx); return };
        let cwd = tab.cwd.clone();
        let handle = self.window;
        cx.spawn(async move |this, cx| {
            let result = remote::run(transfer::plan_drop(session, cwd, files)).await;
            upd(&this, handle, cx, move |ws, window, cx| match result {
                Ok(plan) => ws.review_plan(id, plan, window, cx),
                Err(e) => crate::ui::toast(format!("{e:#}"), cx),
            });
        }).detach();
    }

    pub fn import_connections(&mut self, window: &mut Window, cx: &mut Context<Self>) { self.new_menu = false; importer::open(self, window, cx); }

    pub fn duplicate_global(&mut self, c: &Connection, _window: &mut Window, cx: &mut Context<Self>) {
        let mut draft = config::Draft::from_connection(c);
        draft.name = format!("{} copy", c.name);
        draft.password = match c.saved_password() { Ok(p) => p.unwrap_or_default(), Err(e) => { crate::ui::toast(format!("{e:#}"), cx); return; } };
        let passphrase = match c.saved_passphrase() { Ok(p) => p.unwrap_or_default(), Err(e) => { crate::ui::toast(format!("{e:#}"), cx); return; } };
        let raw = config::raw_entry(&c.source).unwrap_or_default();
        let settings = config::SETTINGS.iter().map(|st| (st.key, config::get_path(&raw, st.key).cloned())).collect();
        let extra = config::Extra { passphrase, agent: c.agent, ignore: c.ignore.clone(), settings };
        match config::save_with(&draft, &extra, None, None) { Ok(()) => self.reload_connections(cx), Err(e) => crate::ui::toast(e.to_string(), cx) }
    }

    pub fn remove_folder(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.manual.retain(|p| p != &root);
        self.state.projects = self.manual.clone();
        for w in &mut self.state.workspaces { w.folders.retain(|p| p != &root); }
        self.save_state();
        self.rebuild(cx);
        if self.current().is_none() { self.selected = self.projects.first().map(|p| p.key.clone()); self.refresh_project(cx); }
        cx.notify();
    }

    pub fn open_terminal_in(&mut self, dir: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let title = dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Terminal".into());
        self.launch_terminal(dir, title, None, None, HashMap::new(), window, cx);
    }

    /// Opens a diff tab for a local file (working tree against HEAD).
    pub fn open_diff(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        self.open_in_menu = false;
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Diff { path: p, .. } if p == &path)).map(|t| t.id) { self.activate_tab(id, cx); return; }
        let Some(root) = self.projects.iter().filter(|p| path.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()).map(|p| p.root.clone()) else { crate::ui::toast("This file is not in a project.", cx); return };
        let text = git::file_diff(&root, &path).unwrap_or_default();
        if text.trim().is_empty() { crate::ui::toast("No changes in this file.", cx); return; }
        let title = format!("{} (diff)", path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, kind: TabKind::Diff { path, title, text } });
        self.active_tab = Some(id); self.reveal_tab.set(true);
        cx.notify();
    }

    pub fn open_with(app: Option<&Path>, path: &Path) {
        #[cfg(target_os = "macos")] { let mut c = std::process::Command::new("open"); if let Some(a) = app { c.arg("-a").arg(a); } let _ = c.arg(path).spawn(); }
        #[cfg(windows)] { let _ = std::process::Command::new("cmd").args(["/C", "start", ""]).arg(path).spawn(); let _ = app; }
        #[cfg(all(unix, not(target_os = "macos")))] { let _ = std::process::Command::new("xdg-open").arg(path).spawn(); let _ = app; }
    }

    pub fn reveal(path: &Path) {
        #[cfg(target_os = "macos")] let _ = std::process::Command::new("open").arg("-R").arg(path).spawn();
        #[cfg(windows)] let _ = std::process::Command::new("explorer").arg(format!("/select,{}", path.display())).spawn();
        #[cfg(all(unix, not(target_os = "macos")))] let _ = std::process::Command::new("xdg-open").arg(path.parent().unwrap_or(path)).spawn();
    }

    pub fn set_column_sort(&mut self, id: u64, col: u8, cx: &mut Context<Self>) {
        let folders_first = self.state.settings.browser_folders_first;
        if let Some(t) = self.remote_mut(id) { t.sort = if t.sort.0 == col { (col, !t.sort.1) } else { (col, col == 0) }; sort_entries(t, folders_first); t.anchor = None; }
        cx.notify();
    }

    pub fn toggle_browser_option(&mut self, hidden: bool, cx: &mut Context<Self>) {
        if hidden { self.state.settings.browser_show_hidden = !self.state.settings.browser_show_hidden; } else { self.state.settings.browser_folders_first = !self.state.settings.browser_folders_first; }
        self.save_state();
        let ff = self.state.settings.browser_folders_first;
        for t in &mut self.tabs { if let TabKind::Remote(r) = &mut t.kind { sort_entries(r, ff); } }
        cx.notify();
    }

    /// Clears and hides the filter box (Escape).
    pub(crate) fn close_filter(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(t) = self.remote_mut(id) else { return };
        t.filter_open = false;
        t.search = None;
        if let Some(f) = t.filter.clone() { f.update(cx, |s, cx| s.set_value("", window, cx)); }
        cx.notify();
    }

    /// Filter box for the active remote tab, created on first render (inputs need a window).
    pub(crate) fn ensure_filter(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.active_tab else { return };
        if self.remote(id).is_some_and(|t| t.filter.is_none()) {
            let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder("Filter"));
            cx.subscribe(&input, move |ws: &mut Workspace, input, ev: &InputEvent, cx| match ev {
                InputEvent::Change => { if input.read(cx).value().is_empty() { if let Some(t) = ws.remote_mut(id) { t.search = None; } } cx.notify(); }
                InputEvent::PressEnter { .. } => { let q = input.read(cx).value().to_string(); ws.server_search(id, q, cx); }
                // An empty filter folds back into the Find button when it loses focus.
                InputEvent::Blur => if input.read(cx).value().is_empty() { if let Some(t) = ws.remote_mut(id) { if t.search.is_none() { t.filter_open = false; cx.notify(); } } },
                _ => {}
            }).detach();
            if let Some(t) = self.remote_mut(id) { t.filter = Some(input); }
        }
    }

    /// Opens an interactive SSH session for a connection in a terminal tab.
    pub fn open_ssh(&mut self, conn: &Connection, dir: Option<String>, window: &mut Window, cx: &mut Context<Self>) {
        let q = |s: &str| format!("'{}'", s.replace('\'', "'\\''"));
        let mut args = vec!["-p".to_string(), conn.port.to_string()];
        if let Some(key) = &conn.private_key_path { args.extend(["-i".into(), remote::expand_home(key).display().to_string()]); }
        let target = if conn.username.is_empty() { conn.host.clone() } else { format!("{}@{}", conn.username, conn.host) };
        let dir = dir.unwrap_or_else(|| conn.remote_path.clone());
        if target.starts_with('-') || target.contains(['\n', '\r', '\0']) { crate::ui::toast("Invalid SSH host or username.", cx); return; }
        args.extend(["-t".into(), "--".into(), target, format!("cd {} 2>/dev/null && exec $SHELL -l", q(&dir))]);
        let tool = crate::agents::CliTool { key: "ssh".into(), name: format!("SSH · {}", conn.name), command: "ssh".into(), args };
        // A saved (or session) password is handed to ssh through SSH_ASKPASS, so it doesn't prompt.
        let password = self.tabs.iter().find_map(|t| match &t.kind { TabKind::Remote(r) if r.conn.id == conn.id => r.creds.password.clone(), _ => None }).or_else(|| match conn.saved_password() { Ok(p) => p, Err(e) => { crate::ui::toast(format!("{e:#}"), cx); None } });
        let mut env = HashMap::new();
        if let Some(pw) = password {
            let script = crate::store::dir().join("askpass.sh");
            let _ = std::fs::create_dir_all(crate::store::dir());
            let _ = std::fs::write(&script, "#!/bin/sh\nprintf '%s\\n' \"$PARCEL_SSH_PASSWORD\"\n");
            #[cfg(unix)] { use std::os::unix::fs::PermissionsExt; let _ = std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)); }
            env.insert("SSH_ASKPASS".into(), script.display().to_string());
            env.insert("SSH_ASKPASS_REQUIRE".into(), "force".into());
            env.insert("DISPLAY".into(), ":0".into());
            env.insert("PARCEL_SSH_PASSWORD".into(), pw);
        }
        self.open_terminal_tab_env(Some(tool), env, window, cx);
    }

    pub fn go_to_folder(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(cwd) = self.remote(id).map(|t| t.cwd.clone()) else { return };
        dialogs::prompt_path(self, cwd, move |ws, path, cx| {
            let target = if path.starts_with('/') { path } else { remote::join(&ws.remote(id).map(|t| t.cwd.clone()).unwrap_or_default(), &path) };
            ws.navigate(id, target, cx);
        }, window, cx);
    }

    /// Searches below the current folder on the server.
    pub fn server_search(&mut self, id: u64, query: String, cx: &mut Context<Self>) {
        let Some(tab) = self.remote_mut(id) else { return };
        tab.search_generation += 1; let generation = tab.search_generation;
        if query.trim().is_empty() { tab.search = None; cx.notify(); return; }
        let Some(session) = tab.session.clone() else { return };
        tab.search = Some((query.clone(), None));
        let dir = tab.cwd.clone();
        cx.spawn(async move |this, cx| {
            let q = query.clone();
            let result = remote::run(async move { session.search(dir, q, 300).await }).await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(t) = ws.remote_mut(id) {
                    if t.search_generation == generation && t.search.as_ref().is_some_and(|(q, _)| *q == query) {
                        match result { Ok(found) => t.search = Some((query, Some(found))), Err(e) => { t.search = None; crate::ui::toast(format!("Search failed: {e:#}"), cx); } }
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub fn selected_entries(&self, id: u64) -> Vec<Entry> {
        self.remote(id).map(|t| t.entries.iter().filter(|e| t.selected.contains(&e.path)).cloned().collect()).unwrap_or_default()
    }

    /// Right-click keeps an existing multi-selection, otherwise selects the clicked row.
    pub fn select_for_menu(&mut self, id: u64, path: &str, cx: &mut Context<Self>) {
        if let Some(t) = self.remote_mut(id) { if !t.selected.contains(path) { t.selected = HashSet::from([path.to_string()]); cx.notify(); } }
    }

    // ───────────────────────────── editor ─────────────────────────────

    pub fn open_local_file(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.note_recent_file(&path);
        if let Some(t) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::File(FileTab { origin: FileOrigin::Local(p), .. }) if p == &path)) {
            self.active_tab = Some(t.id); self.reveal_tab.set(true); self.settings_page = None; cx.notify(); return;
        }
        if let Some(t) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Preview(v) if v.remote.is_none() && v.path == path)) { let id = t.id; self.activate_tab(id, cx); return; }
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if preview::is_binary_name(&path) || size > 8 * 1024 * 1024 { let source = path.display().to_string(); self.open_preview(path, source, size, None, cx); return; }
        let text = match std::fs::read(&path) {
            // A NUL byte means binary even when the bytes are valid UTF-8 (ELF programs, .DS_Store, extensionless archives).
            Ok(b) if !b.contains(&0) => match String::from_utf8(b) { Ok(t) => t, Err(_) => { let source = path.display().to_string(); self.open_preview(path, source, size, None, cx); return; } },
            Ok(_) => { let source = path.display().to_string(); self.open_preview(path, source, size, None, cx); return; }
            Err(e) => { crate::ui::toast(e.to_string(), cx); return; }
        };
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        self.add_file_tab(FileOrigin::Local(path), title, text, window, cx);
    }

    /// Opens a file to look at: images, PDFs and the like in their preview, Markdown and HTML rendered (Source
    /// switches to the editor), anything else in the editor.
    pub(crate) fn open_local_preview(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.open_local_file(path.clone(), window, cx);
        if let Some(id) = self.active_tab {
            if let Some(Tab { kind: TabKind::File(f), .. }) = self.tabs.iter_mut().find(|t| t.id == id) {
                if matches!(&f.origin, FileOrigin::Local(p) if p == &path) && has_rich_view(&f.title).is_some() { f.rich = true; cx.notify(); }
            }
        }
    }

    pub(crate) fn open_remote_file(&mut self, tab_id: u64, entry: Entry, _window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.window;
        if preview::is_binary_name(std::path::Path::new(&entry.name)) || entry.size > 8 * 1024 * 1024 { self.open_remote_preview(tab_id, entry, cx); return; }
        if let Some(t) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::File(FileTab { origin: FileOrigin::Remote { tab, path }, .. }) if *tab == tab_id && path == &entry.path)) {
            self.active_tab = Some(t.id); self.reveal_tab.set(true); cx.notify(); return;
        }
        let Some(session) = self.remote(tab_id).and_then(|t| t.session.clone()) else { return };
        let path = entry.path.clone();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let result = remote::run(async move { session.read_text(p, 8 * 1024 * 1024).await }).await;
            let _ = upd(&this, handle, cx, move |ws, window, cx| match result {
                Ok(text) => ws.add_file_tab(FileOrigin::Remote { tab: tab_id, path: path.clone() }, entry.name.clone(), text, window, cx),
                Err(e) if e.to_string().contains("not UTF-8") => ws.open_remote_preview(tab_id, entry.clone(), cx),
                Err(e) => crate::ui::toast(format!("{e:#}"), cx),
            });
        }).detach();
    }

    /// Opens a preview tab for a local file (or a downloaded copy of a remote one).
    pub(crate) fn open_preview(&mut self, path: PathBuf, source: String, size: u64, remote: Option<u64>, cx: &mut Context<Self>) {
        let title = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        let title = match remote { Some(_) => title.splitn(2, '-').nth(1).unwrap_or(&title).to_string(), None => title };
        let picture = preview::is_image(&path);
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, kind: TabKind::Preview(PreviewTab { path: path.clone(), title, source, size, remote, loaded: None }) });
        self.active_tab = Some(id); self.reveal_tab.set(true); self.settings_page = None;
        if !picture {
            // Read off the UI thread: a Quick Look thumbnail, the start of its text, or a card saying what it is.
            let target = preview::Target::File(path);
            cx.spawn(async move |this, cx| {
                let loaded = cx.background_spawn(async move { preview::load(&target, preview::TAB_LINES, preview::TAB_THUMB) }).await;
                let _ = this.update(cx, |ws, cx| { if let Some(Tab { kind: TabKind::Preview(v), .. }) = ws.tabs.iter_mut().find(|t| t.id == id) { v.loaded = Some(loaded); } cx.notify(); });
            }).detach();
        }
        cx.notify();
    }

    /// Downloads a remote file into the preview cache, then previews it.
    fn open_remote_preview(&mut self, tab_id: u64, entry: Entry, cx: &mut Context<Self>) {
        if let Some(t) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Preview(v) if v.remote == Some(tab_id) && v.source == entry.path)) { let id = t.id; self.activate_tab(id, cx); return; }
        let Some(session) = self.remote(tab_id).and_then(|t| t.session.clone()) else { return };
        if entry.size > 200 * 1024 * 1024 { crate::ui::toast("This file is too large to preview (over 200 MB). Download it instead.", cx); return; }
        let local = preview::cache_dir().join(format!("{}-{}", uuid::Uuid::new_v4().simple(), entry.name));
        crate::ui::toast(format!("Loading preview of {}…", entry.name), cx);
        let (remote_path, size) = (entry.path.clone(), entry.size);
        cx.spawn(async move |this, cx| {
            let (r, l) = (remote_path.clone(), local.clone());
            let result = remote::run(async move { session.download(r, l).await }).await;
            let _ = this.update(cx, |ws, cx| match result {
                Ok(_) => ws.open_preview(local, remote_path, size, Some(tab_id), cx),
                Err(e) => crate::ui::toast(format!("Could not load the preview: {e:#}"), cx),
            });
        }).detach();
    }

    fn add_file_tab(&mut self, origin: FileOrigin, title: String, text: String, window: &mut Window, cx: &mut Context<Self>) {
        let language = language_for(&title);
        let editor = cx.new(|cx| EditorState::new(window, cx).language(language).line_number(true).soft_wrap(false).default_value(text));
        let id = self.next_id;
        self.next_id += 1;
        cx.subscribe(&editor, move |ws: &mut Workspace, _, ev: &InputEvent, cx| {
            if matches!(ev, InputEvent::Change) {
                if let Some(Tab { kind: TabKind::File(f), .. }) = ws.tabs.iter_mut().find(|t| t.id == id) { f.save.edit(); cx.notify(); }
            }
        }).detach();
        self.tabs.push(Tab { id, kind: TabKind::File(FileTab { rich: has_rich_view(&title) == Some("markdown"), origin, title, editor: editor.clone(), save: Default::default() }) });
        self.active_tab = Some(id); self.reveal_tab.set(true);
        self.settings_page = None;
        editor.update(cx, |e, cx| e.focus(window, cx));
        cx.notify();
    }

    fn save_active(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(id) = self.active_tab { self.save_file(id, window, cx); }
    }

    fn save_file(&mut self, id: u64, _window: &mut Window, cx: &mut Context<Self>) {
        let handle = self.window;
        let Some(Tab { kind: TabKind::File(f), .. }) = self.tabs.iter_mut().find(|t| t.id == id) else { return };
        let Some(revision) = f.save.begin() else { return; };
        let text = f.editor.read(cx).value().to_string();
        let target = match &f.origin { FileOrigin::Local(p) => Err(p.clone()), FileOrigin::Remote { tab, path } => Ok((*tab, path.clone())) };
        let session = match &target { Ok((tab, _)) => self.remote(*tab).and_then(|t| t.session.clone()), _ => None };
        let goal_file = matches!(&target, Err(p) if crate::goal::is_goal_file(p) || crate::notes::is_notes_file(p));
        cx.spawn(async move |this, cx| {
            let result = match target {
                Err(path) => cx.background_spawn(async move { crate::local::write_atomic(&path, text.as_bytes()) }).await,
                Ok((_, path)) => match session {
                    None => Err(anyhow::anyhow!("The connection for this file is closed.")),
                    Some(session) => remote::run(async move {
                        let tmp = std::env::temp_dir().join(format!("parcel-{}", uuid::Uuid::new_v4().simple()));
                        let result = async { tokio::fs::write(&tmp, text).await?; session.upload(tmp.clone(), path).await.map(|_| ()) }.await;
                        let _ = tokio::fs::remove_file(&tmp).await;
                        result
                    }).await,
                },
            };
            upd(&this, handle, cx, move |ws, window, cx| {
                let success = result.is_ok();
                let again = if let Some(Tab { kind: TabKind::File(f), .. }) = ws.tabs.iter_mut().find(|t| t.id == id) { f.save.finish(revision, success) } else { false };
                if let Err(e) = result {
                    ws.cancel_close();
                    crate::ui::toast(format!("Could not save: {e:#}"), cx);
                } else if again {
                    ws.save_file(id, window, cx);
                } else {
                    ws.refresh_git(cx);
                    if goal_file { ws.load_goals(cx); }
                    ws.continue_close(window, cx);
                }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    // ───────────────────────────── transfers ─────────────────────────────

    /// Starts the rows' outward motion for files being uploaded (only motion; what is sent doesn't change).
    pub(crate) fn mark_departing(&mut self, files: &[PathBuf]) {
        let now = std::time::Instant::now();
        self.departing.retain(|(f, at)| at.elapsed().as_millis() < 600 && !files.contains(f));
        self.departing.extend(files.iter().map(|f| (f.clone(), now)));
    }

    pub fn start_upload(&mut self, files: Vec<PathBuf>, _window: &mut Window, cx: &mut Context<Self>) {
        if !self.departing.iter().any(|(f, at)| at.elapsed().as_millis() < 600 && files.contains(f)) { self.mark_departing(&files); }
        let handle = self.window;
        let Some(id) = self.upload_target() else { crate::ui::toast("Open and connect a connection first.", cx); return };
        let Some(tab) = self.remote(id) else { return };
        let (Some(session), Some(project)) = (tab.session.clone(), tab.project_root.clone()) else { crate::ui::toast("This connection has no local project folder.", cx); return };
        let conn = tab.conn.clone();
        cx.spawn(async move |this, cx| {
            let result = remote::run(transfer::plan_upload(session, conn, project, files)).await;
            let _ = upd(&this, handle, cx, move |ws, window, cx| match result {
                Ok(plan) => ws.review_plan(id, plan, window, cx),
                Err(e) => crate::ui::toast(format!("{e:#}"), cx),
            });
        }).detach();
    }

    pub(crate) fn start_download(&mut self, id: u64, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(tab) = self.remote(id) else { return };
        let Some(project) = tab.project_root.clone() else { crate::ui::toast("Select a project to download into.", cx); return };
        let Some(session) = tab.session.clone() else { return };
        let entries: Vec<Entry> = tab.entries.iter().filter(|e| tab.selected.contains(&e.path)).cloned().collect();
        let conn = tab.conn.clone(); let handle = self.window;
        cx.spawn(async move |this, cx| {
            let result = remote::run(transfer::plan_download(session, conn, project, entries)).await;
            upd(&this, handle, cx, move |ws, window, cx| match result {
                Ok(plan) => ws.review_plan(id, plan, window, cx),
                Err(e) => crate::ui::toast(format!("{e:#}"), cx),
            });
        }).detach();
    }

    fn retry_transfer(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(t) = self.transfers.iter().find(|t| t.id == id && !t.running) else { return };
        let mut plan = t.plan.clone(); plan.items = t.remaining.clone(); let tab = t.tab;
        self.execute(tab, plan, cx);
    }

    /// Starts a transfer, asking first only when it matters: sensitive files (.env, keys) always,
    /// downloads that replace local files, and large batches. Small everyday uploads just start;
    /// the transfers pill shows their progress.
    pub fn review_plan(&mut self, id: u64, plan: Plan, window: &mut Window, cx: &mut Context<Self>) {
        let mode = self.state.settings.confirm_transfers.as_str();
        let sensitive = plan.items.iter().any(|i| i.sensitive);
        let replaces_local = plan.direction == Direction::Download && plan.items.iter().any(|i| i.exists);
        let large = plan.items.len() > 25;
        let empty = plan.items.is_empty() && plan.directories.is_empty();
        let ask = sensitive || empty || match mode { "always" => true, "never" => false, _ => replaces_local || large };
        if ask { dialogs::confirm_plan(self, id, plan, window, cx); return; }
        if !plan.skipped.is_empty() { crate::ui::toast(format!("Skipped {} ignored file{}", plan.skipped.len(), if plan.skipped.len() == 1 { "" } else { "s" }), cx); }
        self.execute(id, plan, cx);
    }

    pub fn execute(&mut self, id: u64, plan: Plan, cx: &mut Context<Self>) {
        let handle = self.window;
        let Some(tab) = self.remote(id) else { return };
        let Some(session) = tab.session.clone() else { crate::ui::toast("Reconnect before retrying the transfer.", cx); return };
        let connection = tab.conn.name.clone();
        let tid = self.next_id; self.next_id += 1;
        let control = std::sync::Arc::new(transfer::Control::default());
        self.transfers.insert(0, Transfer {
            id: tid, tab: id, direction: plan.direction, connection, total: plan.items.len(), done: 0, failed: vec![], running: true,
            control: control.clone(), bytes_total: plan.items.iter().map(|i| i.size).sum(), speed: 0., active_file: String::new(),
            last_bytes: 0, last_tick: std::time::Instant::now(), remaining: plan.items.clone(), plan: plan.clone(),
        });
        // Refresh visible progress at a bounded rate, independent of file size or packet rate.
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                let active = this.update(cx, |ws, cx| {
                    let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) else { return false };
                    if !t.running { return false; }
                    let now = std::time::Instant::now(); let bytes = t.control.transferred();
                    let elapsed = now.duration_since(t.last_tick).as_secs_f64().max(0.001);
                    let current = bytes.saturating_sub(t.last_bytes) as f64 / elapsed;
                    t.speed = if t.control.paused() { 0. } else { t.speed * 0.6 + current * 0.4 };
                    t.last_bytes = bytes; t.last_tick = now;
                    cx.notify(); true
                });
                if !matches!(active, Ok(true)) { break; }
            }
        }).detach();
        cx.spawn(async move |this, cx| {
            if plan.direction == Direction::Download {
                let root = plan.local_root.clone(); let dirs = plan.directories.clone(); let c = control.clone();
                let result = cx.background_spawn(async move { (|| -> anyhow::Result<()> {
                    for dir in dirs {
                        c.checkpoint_blocking()?;
                        let rel = dir.strip_prefix(&root)?.to_string_lossy().replace('\\', "/");
                        transfer::destination(&root, &rel)?;
                        std::fs::create_dir_all(&dir)?;
                    }
                    Ok(())
                })() }).await;
                if let Err(e) = result {
                    upd(&this, handle, cx, move |ws, window, cx| { if let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) { t.running = false; if !t.control.cancelled() { t.failed.push(("Folders".into(), format!("{e:#}"))); } } ws.continue_close(window, cx); cx.notify(); });
                    return;
                }
            }
            for item in plan.items {
                if control.checkpoint().await.is_err() { break; }
                let _ = this.update(cx, |ws, cx| { if let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) { t.active_file = item.rel.clone(); } cx.notify(); });
                let s = session.clone(); let c = control.clone();
                let (local, remote_path) = (item.local.clone(), item.remote.clone());
                let root = plan.local_root.clone(); let rel = item.rel.clone();
                let r = match plan.direction {
                    Direction::Upload => remote::run(async move { s.upload_controlled(local, remote_path, c).await }).await,
                    Direction::Download => remote::run(async move {
                        transfer::destination(&root, &rel)?;
                        s.download_controlled(remote_path, local, c).await
                    }).await,
                };
                if control.cancelled() { break; }
                let alive = this.update(cx, |ws, cx| {
                    if let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) {
                        match r {
                            Ok(_) => { t.done += 1; t.remaining.retain(|i| i.remote != item.remote); }
                            Err(e) => t.failed.push((item.rel.clone(), format!("{e:#}"))),
                        }
                    }
                    cx.notify();
                });
                if alive.is_err() { control.cancel(); return; }
            }
            let direction = plan.direction;
            upd(&this, handle, cx, move |ws, window, cx| {
                let mut failed = 0; let mut cancelled = false;
                if let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) { t.running = false; t.speed = 0.; failed = t.failed.len(); cancelled = t.control.cancelled(); }
                let msg = if cancelled { "Transfer cancelled".into() } else { match (direction, failed) {
                    (Direction::Upload, 0) => "Upload complete".to_string(),
                    (Direction::Download, 0) => "Download complete".to_string(),
                    (_, n) => format!("{n} file{} failed — see Transfers", if n == 1 { "" } else { "s" }),
                }};
                crate::ui::toast(msg.clone(), cx);
                if !cancelled {
                    let server = ws.remote(id).map(|t| t.conn.name.clone()).unwrap_or_else(|| "Server".into());
                    let (done, kind) = ws.transfers.iter().find(|t| t.id == tid).map(|t| (t.done, direction)).unwrap_or((0, direction));
                    let what = if kind == Direction::Upload { "uploaded" } else { "downloaded" };
                    let body = if failed == 0 { format!("{done} file{} {what}", if done == 1 { "" } else { "s" }) } else { msg };
                    ws.note(notifications::NoteKind::Upload, None, server, body, None, cx);
                }
                if direction == Direction::Upload { ws.record_upload(id, tid, failed == 0 && !cancelled, cx); }
                if direction == Direction::Download {
                    let dirs: Vec<PathBuf> = ws.tree.keys().cloned().collect();
                    for d in dirs { ws.load_tree(d, cx); }
                    ws.refresh_git(cx);
                }
                if let Some(cwd) = ws.remote(id).map(|t| t.cwd.clone()) { ws.navigate(id, cwd, cx); }
                ws.picked.clear();
                ws.continue_close(window, cx);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

}

/// Updates the workspace with access to its window from a background task.
fn upd(this: &WeakEntity<Workspace>, handle: AnyWindowHandle, cx: &mut AsyncApp, f: impl FnOnce(&mut Workspace, &mut Window, &mut Context<Workspace>)) {
    let _ = cx.update_window(handle, |_, window, cx| { let _ = this.update(cx, |ws, cx| f(ws, window, cx)); });
}

/// Modal backdrop: darken the window behind dialogs.
pub(crate) fn dim_overlay(cx: &mut App) {
    // The root layer paints nothing: the window's own (slightly see-through) colour sits on the blurred glass
    // behind it. Cards and popovers stay opaque.
    if Theme::global(cx).tokens.background.a > 0. { Theme::global_mut(cx).tokens.background = gpui::transparent_black().into(); }
    let theme = Theme::global(cx);
    let want = if theme.is_dark() { hsla(0., 0., 0., 0.45) } else { hsla(0., 0., 0., 0.22) };
    let syntax = editor_theme(theme.is_dark());
    // Inputs show focus with a thin, soft border instead of the framework's thick ring.
    let ring = if theme.is_dark() { hsla(215. / 360., 0.55, 0.62, 0.55) } else { hsla(215. / 360., 0.65, 0.55, 0.45) };
    if theme.overlay != want || theme.highlight_theme.name != syntax.name || theme.focus_ring || theme.ring != ring {
        let theme = Theme::global_mut(cx);
        theme.overlay = want;
        theme.focus_ring = false;
        theme.ring = ring;
        if theme.highlight_theme.name != syntax.name { theme.highlight_theme = syntax; }
    }
}

fn editor_theme(dark: bool) -> std::sync::Arc<gpui_component::highlighter::HighlightTheme> {
    use std::sync::{Arc, OnceLock};
    static LIGHT: OnceLock<Arc<gpui_component::highlighter::HighlightTheme>> = OnceLock::new();
    static DARK: OnceLock<Arc<gpui_component::highlighter::HighlightTheme>> = OnceLock::new();
    let (cell, json, fallback): (_, &str, fn() -> Arc<_>) = if dark {
        (&DARK, include_str!("../../assets/themes/github-dark.json"), gpui_component::highlighter::HighlightTheme::default_dark)
    } else {
        (&LIGHT, include_str!("../../assets/themes/github-light.json"), gpui_component::highlighter::HighlightTheme::default_light)
    };
    cell.get_or_init(|| serde_json::from_str(json).map(Arc::new).unwrap_or_else(|_| fallback())).clone()
}

impl Workspace {
    /// Starts a frame: popovers not drawn in the previous frame lose their open time, so they animate again next time.
    pub(crate) fn pop_frame(&self) {
        let f = self.frame.get() + 1;
        self.frame.set(f);
        self.pops.borrow_mut().retain(|_, (_, seen)| *seen + 1 >= f);
    }

    /// Entrance progress (0–1) of a popover drawn this frame; keeps frames coming until it settles.
    pub(crate) fn pop_progress(&self, key: &'static str, window: &mut Window) -> f32 {
        let f = self.frame.get();
        let mut pops = self.pops.borrow_mut();
        let entry = pops.entry(key).or_insert((std::time::Instant::now(), f));
        entry.1 = f;
        let t = (entry.0.elapsed().as_secs_f32() / 0.14).min(1.);
        if t < 1. { let tick = self.ticker.entity_id(); window.on_next_frame(move |_, cx| cx.notify(tick)); }
        t
    }

    /// Vertical position for a menu opened at pointer `y`: below it when it fits, else above, always inside the window.
    pub(crate) fn place_menu(&self, y: Pixels, height: Pixels) -> Pixels {
        let vh = self.viewport_h.get();
        let below = y + px(14.);
        if below + height <= vh - px(10.) { below } else { (y - height - px(10.)).max(px(46.)).min((vh - height - px(10.)).max(px(46.))) }
    }
}

/// Small, self-dismissing messages shown above the bottom bar (instead of large notification cards).
#[derive(Default)]
pub struct Toasts { pub items: Vec<(u64, SharedString, bool)>, next: u64 }
impl Global for Toasts {}

/// Every open window's workspace, main first, for what has to reach all of them (saving drafts at quit).
#[derive(Default)]
pub struct Windows(pub Vec<WeakEntity<Workspace>>);
impl Global for Windows {}

/// Opens a Parcel window. The main window restores the last session and owns state.json; a `secondary` one
/// (New Window) starts empty on the same data and closes on its own, asking about its unsaved files first.
pub fn open_window(cx: &mut App, initial: Vec<PathBuf>, note: Option<crate::update::LaunchNote>, secondary: bool) -> Option<(WindowHandle<Root>, Entity<Workspace>)> {
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::centered(size(px(1360.), px(860.)), cx)),
        window_min_size: Some(size(px(900.), px(560.))),
        app_id: Some("com.insya.parcel".into()),
        window_background: WindowBackgroundAppearance::Blurred,
        // Window controls vertically centered on the 44px title bar, in line with the toolbar icons.
        titlebar: Some(TitlebarOptions { traffic_light_position: Some(point(px(18.), px(15.))), ..TitleBar::title_bar_options() }),
        ..TitleBar::window_options()
    };
    let mut workspace = None;
    let handle = cx.open_window(options, |window, cx| {
        Theme::sync_system_appearance(Some(window), cx);
        let ws = cx.new(|cx| Workspace::new(initial, note, secondary, window, cx));
        let weak = ws.downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            let _ = weak.update(cx, |ws, cx| if secondary { ws.request_close_window(window, cx) } else { ws.request_quit(window, cx) });
            false
        });
        workspace = Some(ws.clone());
        cx.new(|cx| Root::new(ws, window, cx))
    }).ok()?;
    let workspace = workspace?;
    cx.default_global::<Windows>().0.push(workspace.downgrade());
    Some((handle, workspace))
}

pub fn toast(msg: impl Into<SharedString>, cx: &mut App) {
    let msg: SharedString = msg.into();
    let lower = msg.to_lowercase();
    let error = ["fail", "could not", "error", "refused", "not ", "cannot", "invalid", "denied"].iter().any(|w| lower.contains(w));
    let toasts = cx.default_global::<Toasts>();
    // The same message twice in a row stays one bubble.
    if toasts.items.iter().any(|t| t.1 == msg) { return; }
    toasts.next += 1;
    let id = toasts.next;
    toasts.items.push((id, msg, error));
    if toasts.items.len() > 3 { toasts.items.remove(0); }
    cx.refresh_windows();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(std::time::Duration::from_millis(if error { 6000 } else { 3200 })).await;
        let _ = cx.update(|cx| { cx.default_global::<Toasts>().items.retain(|t| t.0 != id); cx.refresh_windows(); });
    }).detach();
}

/// Sorts a listing by the tab's column, keeping folders first when asked.
fn sort_entries(t: &mut RemoteTab, folders_first: bool) {
    use std::cmp::Reverse;
    let (col, asc) = t.sort;
    let folder = |e: &Entry| folders_first && e.is_dir;
    match (col, asc) {
        (1, true) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), e.size, e.name.to_lowercase())),
        (1, false) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), Reverse(e.size), e.name.to_lowercase())),
        (2, true) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), e.modified, e.name.to_lowercase())),
        (2, false) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), Reverse(e.modified), e.name.to_lowercase())),
        (_, true) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), e.name.to_lowercase())),
        (_, false) => t.entries.sort_by_cached_key(|e| (Reverse(folder(e)), Reverse(e.name.to_lowercase()))),
    }
}

fn load_connections(root: &Path) -> (Vec<Connection>, Option<String>) {
    match config::load_project_lenient(root) {
        Ok((c, errors)) => (c, (!errors.is_empty()).then(|| errors.join("\n"))),
        Err(e) => (vec![], Some(e.to_string())),
    }
}

/// What the Dashboard knows about one project, read in the background.
#[derive(Clone, Default)]
pub(crate) struct DashProject { pub git: Option<git::RepoStatus>, pub goal: Option<crate::goal::Goal>, pub notes: Option<crate::notes::Notes> }

/// A confirmation shown where it was asked for: where, what, and what happens on OK.
pub(crate) struct InlineConfirm {
    pub at: Point<Pixels>,
    pub title: String,
    pub message: String,
    pub button: &'static str,
    /// A choice that goes with it ("Delete branch too"), read when OK is pressed.
    pub option: Option<(&'static str, std::rc::Rc<std::cell::Cell<bool>>)>,
    pub on_ok: std::rc::Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>,
    pub opened: std::time::Instant,
}

/// What a restored agent tab continues: arguments before the tool's own, its conversation, and the folder.
struct ResumePlan { args: Vec<String>, session: Option<String>, cwd: PathBuf }

/// A terminal whose agent's conversation is looked for in the CLI's own folders: the agent, where it runs, when it
/// started, and the conversations other terminals are in.
struct SessionLook { view: WeakEntity<TerminalView>, agent: String, cwd: PathBuf, since: Option<std::time::SystemTime>, taken: HashSet<String> }

/// What reading the CLI's folders needs of a look (nothing of the window, so it can go to a background thread).
type SessionQuery = (String, PathBuf, Option<std::time::SystemTime>, HashSet<String>);

impl SessionLook {
    fn query(&self) -> SessionQuery { (self.agent.clone(), self.cwd.clone(), self.since, self.taken.clone()) }
    /// The newest conversation in the folder that no other terminal is in. Reads files.
    fn find((agent, cwd, since, taken): &SessionQuery) -> Option<String> { crate::resume::latest_free_in(agent, cwd, *since, taken) }
}

/// For each saved tab, the agent conversation to look for (agent, its conversation id, folder), if it ran one.
/// A saved terminal whose folder no longer exists, of a folder project ("dir:…") whose main folder does: it is
/// reopened there, and its agent's conversation (Claude Code keeps them per folder) is moved there first.
/// Saved by a version that didn't record the project: the project folder the missing one was a sibling worktree
/// of, by name ("shop-fix" next to "shop").
fn rehome_saved_terminal(t: &mut crate::store::SavedTab, folders: &[PathBuf]) {
    if t.kind != "terminal" || t.cwd.as_ref().is_none_or(|c| c.is_dir()) { return; }
    let missing = t.cwd.clone().unwrap_or_default();
    let by_name = || folders.iter().filter(|f| {
        let (f, m) = (f.to_string_lossy(), missing.to_string_lossy());
        m.strip_prefix(f.as_ref()).is_some_and(|rest| rest.starts_with(['-', '_', '.', '/']))
    }).max_by_key(|f| f.as_os_str().len()).map(|f| format!("dir:{}", f.display()));
    if t.project.is_none() { t.project = by_name(); }
    let Some(main) = t.project.as_deref().and_then(|k| k.strip_prefix("dir:")).map(PathBuf::from).filter(|m| m.is_dir()) else { return };
    if let (Some(agent), Some(id)) = (saved_agent(t).map(str::to_string), t.session.clone()) { let _ = crate::resume::move_conversation(&agent, &id, &main); }
    t.cwd = Some(main);
}

fn resume_jobs<'a>(tabs: impl Iterator<Item = &'a crate::store::SavedTab>) -> Vec<Option<(String, Option<String>, PathBuf)>> {
    tabs.map(|t| {
        let agent = saved_agent(t)?;
        Some((agent.to_string(), t.session.clone(), t.cwd.clone()?))
    }).collect()
}

/// Works out how each agent tab continues its conversation. Reads the CLIs' own folders: run in the background.
fn plan_resumes(jobs: Vec<Option<(String, Option<String>, PathBuf)>>) -> Vec<Option<ResumePlan>> {
    // Every tab gets its own conversation back, even with several tabs of one CLI in one folder.
    let mut claims = crate::resume::Claims::new(jobs.iter().flatten().filter_map(|(a, id, _)| Some((a.as_str(), id.as_deref()?))));
    jobs.into_iter().map(|job| job.map(|(agent, id, cwd)| {
        // Its folder was renamed or moved: the conversation is still kept under the old name, where it can't be resumed.
        if let Some(id) = id.as_deref().filter(|id| cwd.is_dir() && crate::resume::folder(&agent, id, &cwd).is_none()) { let _ = crate::resume::move_conversation(&agent, id, &cwd); }
        let (args, session) = crate::resume::args(&agent, id.as_deref(), &cwd, &mut claims);
        let cwd = session.as_deref().and_then(|id| crate::resume::folder(&agent, id, &cwd)).unwrap_or(cwd);
        ResumePlan { args, session, cwd }
    })).collect()
}

/// The worktree a session runs in, by its folder's name; empty in the project's own folder. Worked out from
/// paths alone, so it reads the same whichever workspace is shown.
fn worktree_label(project: Option<&KnownProject>, cwd: &Path) -> String {
    let Some(pr) = project else { return String::new() };
    let main = pr.key.strip_prefix("dir:").map(PathBuf::from);
    let best = std::iter::once(&pr.root).chain(pr.worktrees.iter()).chain(main.iter()).filter(|r| cwd.starts_with(r)).max_by_key(|r| r.as_os_str().len());
    match best {
        Some(r) if Some(r) != main.as_ref() => r.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
        _ => String::new(),
    }
}

/// Whether `p` is one of `dirs` or inside one (by whole path parts: "wt/abc-2" is not in "wt/abc").
fn under_any(p: &Path, dirs: &[PathBuf]) -> bool { dirs.iter().any(|d| p.starts_with(d)) }

/// A saved terminal's agent command, when it ran one (not a shell or an SSH session).
fn saved_agent(t: &crate::store::SavedTab) -> Option<&str> {
    t.agent.as_deref().filter(|a| !a.trim().is_empty() && *a != "ssh" && t.kind == "terminal")
}

/// The title an agent gives its session ("✳ Fix login flow" is "Fix login flow"), once it has given one.
fn agent_title(r: &TerminalView) -> Option<String> {
    if !r.agent && r.active_agent.is_none() { return None; }
    let title = r.title.as_deref()?.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
    // A CLI that sets no title of its own shows its bare command.
    let bare = r.active_command.as_deref().is_some_and(|c| c.split_whitespace().next() == Some(title.as_str()));
    (!title.is_empty() && !bare).then_some(title)
}

/// A terminal for the saved session: its folder, the agent running in it (the tab's own, or one started by
/// typing its name) and that agent's conversation.
fn saved_terminal(r: &TerminalView, agent: Option<String>, name: Option<String>) -> crate::store::SavedTab {
    // An agent started by typing its name comes back too while it runs, even before its conversation is known.
    let agent = agent.or_else(|| r.active_agent.clone().filter(|a| a != "ssh"));
    let session = r.agent_session.clone().filter(|_| agent.is_some());
    let waiting = (r.needs_attention || r.awaiting) && agent.is_some();
    crate::store::SavedTab { kind: "terminal".into(), cwd: Some(r.cwd.clone()), agent, session, name, waiting, ..Default::default() }
}

fn language_for(name: &str) -> &'static str {
    let lower = name.to_lowercase();
    let ext = lower.rsplit('.').next().unwrap_or_default();
    match ext {
        "rs" => "rust", "js" | "mjs" | "cjs" | "jsx" => "javascript", "ts" | "mts" => "typescript", "tsx" => "tsx",
        "json" | "jsonc" => "json", "html" | "htm" => "html", "css" | "scss" => "css", "php" => "php", "py" => "python",
        "md" | "markdown" => "markdown", "yml" | "yaml" => "yaml", "sh" | "bash" | "zsh" => "bash", "toml" => "toml", "go" => "go",
        _ if lower.starts_with(".env") => "bash",
        _ => "text",
    }
}

impl Focusable for Workspace { fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() } }

/// A file event worth refreshing for: inside the project, and not in git's folder or a dependency, build or
/// cache folder (which change constantly and are ignored by git anyway).
fn watched_change(root: &Path, path: &Path) -> bool {
    const SKIP: [&str; 12] = [".git", "node_modules", ".next", ".nuxt", ".turbo", ".cache", "target", ".svelte-kit", ".parcel-cache", "__pycache__", ".venv", "vendor"];
    let Ok(rel) = path.strip_prefix(root) else { return false };
    if rel.file_name().is_some_and(|n| n == ".DS_Store") { return false; }
    !rel.components().any(|c| SKIP.iter().any(|s| c.as_os_str() == *s))
}

/// Reads every folder in full (git worktrees and branch, connection files, logos), several at a time: a
/// workspace of many projects is mostly waiting on git, one folder after another would take seconds.
fn load_projects(folders: &[PathBuf], names: &std::collections::BTreeMap<String, String>, wt_choice: &std::collections::BTreeMap<String, PathBuf>) -> Vec<Project> {
    let load = |path: &PathBuf| -> Project {
        let key = format!("dir:{}", path.display());
        let name = names.get(&key).cloned().unwrap_or_else(|| path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| path.display().to_string()));
        let mut worktrees = git::worktrees(path);
        let can_worktree = !worktrees.is_empty();
        if worktrees.len() < 2 { worktrees.clear(); }
        let root = wt_choice.get(&key).filter(|c| worktrees.iter().any(|w| &w.path == *c) && c.is_dir()).cloned().unwrap_or_else(|| path.clone());
        let (connections, error) = load_connections(&root);
        let worktree = if &root == path { String::new() } else { root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() };
        Project { key, avatar: Avatar::Badge { text: name.chars().take(1).collect::<String>().to_uppercase(), hue: theme::hue_for(&name) }, name, branch: git::branch(&root), connections, error, logo: stack_logo(&root), app_icon: crate::stack::app_icon(&root), worktree, root, worktrees, can_worktree }
    };
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(1, 8).min(folders.len());
    if threads <= 1 { return folders.iter().map(load).collect(); }
    let next = std::sync::atomic::AtomicUsize::new(0);
    let slots: Vec<std::sync::Mutex<Option<Project>>> = folders.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..threads {
            s.spawn(|| loop {
                let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(path) = folders.get(i) else { break };
                let p = load(path);
                if let Ok(mut slot) = slots[i].lock() { *slot = Some(p); }
            });
        }
    });
    slots.into_iter().filter_map(|m| m.into_inner().ok().flatten()).collect()
}

/// Sorts a workspace's projects as it is set to (Manual, "Order added", leaves the folders' order, which is the
/// order they were added in; Own starts from it and the hand-made order is put in place after, see
/// `apply_project_order`).
fn sort_projects(projects: &mut [Project], sort: crate::store::SortMode, activity: &std::collections::BTreeMap<String, u64>) {
    use crate::store::SortMode;
    match sort {
        SortMode::Manual | SortMode::Own => {}
        SortMode::Name => projects.sort_by_key(|p| p.name.to_lowercase()),
        SortMode::MostConnections => projects.sort_by(|a, b| b.connections.len().cmp(&a.connections.len())),
        SortMode::RecentActivity => {
            // A project's last activity is the newest over its folder and every worktree, so switching to a
            // worktree never drops it to the end.
            let last = |p: &Project| {
                let main = p.key.strip_prefix("dir:").map(String::from);
                std::iter::once(p.root.display().to_string()).chain(main).chain(p.worktrees.iter().map(|w| w.path.display().to_string()))
                    .filter_map(|k| activity.get(&k).copied()).max()
            };
            projects.sort_by(|a, b| last(b).cmp(&last(a)));
        }
    }
}

/// Icon file for the stack a folder is built with, if the bundled icon theme has one.
pub(crate) fn stack_logo(dir: &Path) -> Option<PathBuf> {
    crate::stack::detect(dir).and_then(|s| icon_theme::symbol(s.icon()))
}

/// One trackpad gesture over a scrollable area, locked to one axis: the first few pixels decide whether
/// it scrolls (vertical) or swipes (horizontal), and it stays that way until the fingers lift and the
/// momentum ends, so a swipe never nudges the list and a scroll never flips a page.
#[derive(Default, Clone, Copy)]
pub(crate) struct Swipe { x: f32, y: f32, axis: u8, fired: bool,
    /// Let go short of switching: where it was and when, so it eases back instead of jumping.
    back: Option<(f32, std::time::Instant)>,
    /// The fingers lifted: the momentum events that follow (macOS sends them as plain moves, after `Ended`)
    /// belong to that gesture's axis (1 swipe, 2 scroll, 3 undecided) until the next one starts.
    coast: u8,
    /// This gesture began with `Started`, so its end is reported too. Platforms that report no phases get a
    /// gesture boundary from a pause between events instead.
    phased: bool,
    last: Option<std::time::Instant> }

/// How far a workspace swipe (fingers or pointer) goes before it switches.
const WS_SWIPE: f32 = 70.;

/// A pause this long between scroll events ends a gesture on platforms that report no phases.
const SWIPE_PAUSE: f32 = 0.2;
/// How long a swipe let go short of switching takes to ease back.
const SWIPE_BACK: f32 = 0.18;

impl Swipe {
    /// Feeds one scroll event. Returns (event is part of a horizontal swipe, direction when it passes `threshold`).
    pub fn feed(&mut self, ev: &ScrollWheelEvent, threshold: f32) -> (bool, Option<i8>) { self.feed_on(ev, threshold, false) }

    /// The same for a vertical swipe: fingers moving down give 1, up -1.
    pub fn feed_vertical(&mut self, ev: &ScrollWheelEvent, threshold: f32) -> (bool, Option<i8>) { self.feed_on(ev, threshold, true) }

    fn feed_on(&mut self, ev: &ScrollWheelEvent, threshold: f32, vertical: bool) -> (bool, Option<i8>) {
        let ScrollDelta::Pixels(_) = ev.delta else { return (false, None) };
        let now = std::time::Instant::now();
        let paused = self.last.is_none_or(|t| now.duration_since(t).as_secs_f32() > SWIPE_PAUSE);
        match ev.touch_phase {
            TouchPhase::Started => *self = Swipe { phased: true, ..Swipe::default() },
            // Momentum after the fingers lifted: swallowed when the gesture was a swipe (it must neither scroll the
            // list nor start a second swipe), passed on when it was a scroll so the list glides on.
            TouchPhase::Moved if self.coast != 0 => { self.last = Some(now); return (self.coast == if vertical { 2 } else { 1 }, None); }
            // No phases on this platform: a pause starts a new gesture; one let go short of switching eases back.
            TouchPhase::Moved if !self.phased && paused => { let back = self.live().map(|x| (x, now)); *self = Swipe { back, ..Swipe::default() }; }
            _ => {}
        }
        self.last = Some(now);
        let r = self.step(ev, threshold, vertical);
        // Let go past half the way: it switches all the same (a short flick shouldn't need a second try).
        let mut r = r;
        if ev.touch_phase == TouchPhase::Ended && r.1.is_none() && !self.fired {
            let v = if vertical { self.y } else { self.x };
            if self.axis == (if vertical { 2 } else { 1 }) && v.abs() > threshold * 0.45 {
                self.fired = true;
                let next = if vertical { v > 0. } else { v < 0. };
                r = (true, Some(if next { 1 } else { -1 }));
            }
        }
        // A gesture that ends short of switching eases back into place; nothing stays shifted.
        if ev.touch_phase == TouchPhase::Ended {
            let back = (self.axis == 1 && !self.fired && self.x != 0.).then(|| (self.x, now));
            let coast = if self.axis == 0 { 3 } else { self.axis };
            *self = Swipe { back, coast, last: Some(now), ..Swipe::default() };
        }
        r
    }

    fn step(&mut self, ev: &ScrollWheelEvent, threshold: f32, vertical: bool) -> (bool, Option<i8>) {
        let ScrollDelta::Pixels(d) = ev.delta else { return (false, None) };
        self.back = None;
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        let want = if vertical { 2 } else { 1 };
        if self.axis == 0 {
            self.x += dx; self.y += dy;
            // Locked after 8 px; sideways only when mostly sideways, so a slightly diagonal scroll stays a scroll.
            if self.x.abs() + self.y.abs() > 8. { self.axis = if self.x.abs() > self.y.abs() * 1.5 { 1 } else { 2 }; }
            // Undecided: a mostly sideways move is held back from the list, so a swipe never nudges it up or down
            // before it locks (a plain scroll goes through at once).
            if self.axis == 0 { return (if vertical { dy.abs() > dx.abs() * 0.5 } else { dx.abs() > dy.abs() * 0.5 }, None); }
            if self.axis != want { return (false, None); }
        } else if self.axis == want {
            if vertical { self.y += dy } else { self.x += dx }
        } else {
            return (false, None);
        }
        let v = if vertical { self.y } else { self.x };
        if !self.fired && v.abs() > threshold {
            self.fired = true;
            let next = if vertical { v > 0. } else { v < 0. };
            return (true, Some(if next { 1 } else { -1 }));
        }
        (true, None)
    }

    /// Horizontal travel while a swipe is under way and has not switched yet, or while it eases back.
    pub fn live(&self) -> Option<f32> {
        let ease = |x: f32, at: std::time::Instant| { let t = (at.elapsed().as_secs_f32() / SWIPE_BACK).min(1.); (t < 1.).then(|| x * (1. - t).powi(3)) };
        if self.axis == 1 && !self.fired && self.x != 0. {
            // Without phases nothing says the fingers lifted: a pause does, and it eases back from there.
            return match self.last {
                Some(t) if !self.phased && t.elapsed().as_secs_f32() > SWIPE_PAUSE => ease(self.x, t + std::time::Duration::from_secs_f32(SWIPE_PAUSE)),
                _ => Some(self.x),
            };
        }
        let (x, at) = self.back?;
        ease(x, at)
    }

    /// Still moving by itself (easing back): the window keeps drawing frames until it's in place. Also true
    /// while a swipe without phases is under way, so its end (a pause) is noticed.
    pub fn settling(&self) -> bool {
        self.back.is_some_and(|(_, at)| at.elapsed().as_secs_f32() < SWIPE_BACK)
            || (!self.phased && self.axis == 1 && !self.fired && self.x != 0. && self.live().is_some())
    }

    /// A pointer drag that moved the content by `x` (as `live` reports it) was let go short of switching: it
    /// eases back the same way.
    pub fn release(&mut self, x: f32) { if x != 0. { self.back = Some((x, std::time::Instant::now())); } }
}

/// Something going on in any project: an agent or shell tab, or a command running in the bottom terminal.
#[derive(Clone)]
pub(crate) struct Activity {
    /// 0 running, 1 waiting for you, 2 open and idle.
    pub state: u8,
    pub tab: Option<u64>,
    pub project: Option<String>,
    pub branch: String,
    pub title: String,
    pub agent: Option<String>,
    pub cwd: PathBuf,
    /// Its terminal, for the preview of what the agent last said.
    pub term: Option<Entity<TerminalView>>,
}

/// A project with agents or commands running, as a card in the deck behind the center card.
#[derive(Clone)]
pub(crate) struct DeckCard {
    pub key: String,
    /// 0 waiting for you, 1 running, 2 idle.
    pub rank: u8,
    pub count: usize,
    /// What its most urgent activity is doing.
    pub title: String,
    pub branch: String,
    /// Tab of its most urgent activity that has one, focused when the card comes to the front.
    pub tab: Option<u64>,
    pub name: String,
    pub avatar: Avatar,
    /// Its workspace, as `ws_choice` names it, and that workspace's name when it isn't the one shown.
    #[allow(dead_code)]
    pub ws: Option<String>,
    pub ws_name: Option<String>,
}

impl Workspace {
    /// Projects with activity, most urgent first, then the most recently active, for the deck and its shortcut.
    pub(crate) fn deck(&self, acts: &[Activity], cx: &App) -> Vec<DeckCard> {
        let rank = |s: u8| match s { 1 => 0, 0 => 1, _ => 2 };
        let cur = self.current_ws_id();
        let mut out: Vec<DeckCard> = vec![];
        let all = self.state.settings.deck_scope != "workspace";
        for pr in &self.known {
            if out.iter().any(|c| c.key == pr.key) || (!all && pr.ws_id != cur) { continue; }
            let mine: Vec<&Activity> = acts.iter().filter(|a| a.project.as_ref() == Some(&pr.key)).collect();
            let Some(top) = mine.iter().min_by_key(|a| rank(a.state)) else { continue };
            let tab = mine.iter().filter(|a| a.tab.is_some()).min_by_key(|a| rank(a.state)).and_then(|a| a.tab);
            out.push(DeckCard { key: pr.key.clone(), rank: rank(top.state), count: mine.len(), title: top.title.clone(), branch: top.branch.clone(), tab,
                name: pr.name.clone(), avatar: pr.avatar.clone(), ws: pr.ws.clone(), ws_name: Some(pr.ws_name.clone()).filter(|n| !n.is_empty()) });
        }
        // Waiting for you first (the one exception to recency: it's what the deck is for), then the project
        // used last first, like an app switcher. Working or idle never moves a card.
        // A project's use is its latest session's (as in the activity list), else its own.
        let used = |key: &str| {
            let tabs = acts.iter().filter(|a| a.project.as_deref() == Some(key)).filter_map(|a| a.tab).map(|id| self.tab_recency(id)).max().unwrap_or(0);
            if tabs > 0 { tabs } else { self.project_recency(key, cx) }
        };
        out.sort_by_cached_key(|c| (c.rank != 0, std::cmp::Reverse(used(&c.key))));
        out
    }

    /// Brings a project in the deck to the front: its most urgent tab when it has one, else its home page.
    /// A project of another workspace switches to that workspace first (the sidebar slides as usual) and
    /// comes to the front once its projects are loaded.
    pub(crate) fn deck_switch(&mut self, key: String, tab: Option<u64>, cx: &mut Context<Self>) {
        self.activity_open = false;
        self.settings_page = None;
        if let Some(ws) = self.other_ws_of(&key) {
            self.deck_hover = None;
            self.pending_select = Some((key, tab));
            self.choose_workspace(ws, cx);
            return;
        }
        let old = self.selected.clone();
        self.bring_to_front(key, tab, old, cx);
    }

    /// Selects a loaded project and brings its tab (else its home page) to the front; `old` rises into the deck.
    fn bring_to_front(&mut self, key: String, tab: Option<u64>, old: Option<String>, cx: &mut Context<Self>) {
        let Some((root, name)) = self.projects.iter().find(|p| p.key == key).map(|p| (p.root.clone(), p.name.clone())) else { return };
        self.activity_open = false;
        self.settings_page = None;
        if self.selected.as_ref() != Some(&key) { self.expanded.insert(key.clone()); self.selected = Some(key.clone()); self.branch_menu = None; self.refresh_project(cx); }
        // No tab asked for (the welcome page, a workspace switch): the project's own place, as when picking it in
        // the sidebar; its page opens only when it has nothing open.
        match tab.or_else(|| self.tab_to_return_to(&key, cx)) {
            Some(id) => { self.reveal_tab.set(true); self.activate_tab(id, cx); }
            None => { self.scan_deploys(root.clone(), cx); self.open_home(root, name, cx); }
        }
        self.deck_hover = None;
        self.deck_grid = false;
        self.deck_anim = old.filter(|k| k != &key).map(|k| (std::time::Instant::now(), k));
        cx.notify();
    }

    /// A deck project's own icon and stack logo: the loaded project's when it is in the shown workspace, else
    /// what the background lookup found. The first ask for an unloaded project starts that lookup (a large
    /// folder takes a few hundred ms, too long for a frame) and the card shows its badge until it lands.
    pub(crate) fn deck_icon(&self, key: &str, cx: &mut Context<Self>) -> (Option<&PathBuf>, Option<&PathBuf>) {
        if let Some(pr) = self.projects.iter().find(|p| p.key == key) { return (pr.app_icon.as_ref(), pr.logo.as_ref()); }
        if let Some((icon, logo)) = self.deck_icons.get(key) { return (icon.as_ref(), logo.as_ref()); }
        if let Some(root) = self.known.iter().find(|p| p.key == key).map(|p| p.root.clone()) {
            if self.deck_icon_jobs.borrow_mut().insert(key.to_string()) {
                let key = key.to_string();
                cx.spawn(async move |this, cx| {
                    let found = cx.background_spawn({ let root = root.clone(); async move { (crate::stack::app_icon(&root), stack_logo(&root)) } }).await;
                    let _ = this.update(cx, |ws, cx| { ws.deck_icons.insert(key.clone(), found); ws.deck_icon_jobs.borrow_mut().remove(&key); cx.notify(); });
                }).detach();
            }
        }
        (None, None)
    }

    /// ⌥⌘O: the deck as a grid of cards in place of the center card, and back. Nothing to show stays as it is.
    pub(crate) fn toggle_deck_grid(&mut self, cx: &mut Context<Self>) {
        if !self.deck_grid {
            let acts = self.activities(cx);
            if self.deck(&acts, cx).is_empty() { return; }
            self.activity_open = false;
            self.settings_page = None;
        }
        self.deck_grid = !self.deck_grid;
        if !self.deck_grid { self.focus_terminal.set(true); }
        cx.notify();
    }

    /// ⌥⌘↓ / ⌥⌘↑: the next (or previous) project with activity comes to the front. Goes by sidebar order rather
    /// than urgency, so repeating it visits every one instead of bouncing between two.
    pub(crate) fn cycle_deck(&mut self, dir: i32, cx: &mut Context<Self>) {
        let acts = self.activities(cx);
        let mut cards = self.deck(&acts, cx);
        // Every workspace's projects: the shown one in sidebar order, then the others.
        let index = |k: &str| self.known.iter().position(|p| p.key == k).unwrap_or(usize::MAX);
        cards.sort_by_key(|c| index(&c.key));
        let pick = match (dir > 0, self.selected.as_deref().map(index)) {
            (true, Some(i)) => cards.iter().find(|c| index(&c.key) > i).or(cards.first()),
            (false, Some(i)) => cards.iter().rev().find(|c| index(&c.key) < i).or(cards.last()),
            (true, None) => cards.first(),
            (false, None) => cards.last(),
        }.filter(|c| self.selected.as_ref() != Some(&c.key)).cloned();
        // Cycling lands where the project was left, not on its most urgent session (⌥⌘↩ goes to those).
        if let Some(c) = pick { let back = self.tab_to_return_to(&c.key, cx).or(c.tab); self.deck_switch(c.key, back, cx); }
    }

    /// Every terminal tab and running command, across projects, for the title bar's activity list.
    pub(crate) fn activities(&self, cx: &App) -> Vec<Activity> {
        if let Some((at, acts)) = self.acts_cache.borrow().as_ref() { if at.elapsed() < std::time::Duration::from_millis(16) { return acts.clone(); } }
        let acts = self.activities_now(cx);
        *self.acts_cache.borrow_mut() = Some((std::time::Instant::now(), acts.clone()));
        acts
    }

    fn activities_now(&self, cx: &App) -> Vec<Activity> {
        let project_of = |cwd: &Path| self.known_of(cwd);
        let mut out = vec![];
        for tab in &self.tabs {
            let TabKind::Terminal { view, agent, title } = &tab.kind else { continue };
            let r = view.read(cx);
            if r.exited { continue; }
            let state = if r.needs_attention || r.awaiting { 1 } else if r.busy || r.active_tool.is_some() { 0 } else { 2 };
            // Agents put their session summary in the terminal title ("✳ Fix login flow").
            let clean = |t: &str| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string();
            // As the tab reads: a name the user gave it, else the agent's session title, else the tab's own
            // name (a CLI that sets no title would otherwise show its bare command).
            let is_agent = agent.is_some() || r.active_agent.is_some();
            let text = if self.renamed_tabs.contains(&tab.id) { title.clone() } else {
                r.title.as_deref().map(clean).filter(|t| !t.is_empty())
                    .filter(|t| !(is_agent && r.active_command.as_deref().is_some_and(|c| c.split_whitespace().next() == Some(t.as_str()))))
                    .or_else(|| (!is_agent).then(|| r.active_command.clone()).flatten())
                    .unwrap_or_else(|| title.clone())
            };
            let project = project_of(&r.cwd);
            out.push(Activity {
                state, tab: Some(tab.id), project: project.map(|p| p.key.clone()),
                branch: worktree_label(project, &r.cwd),
                title: text, agent: agent.clone().or_else(|| r.active_agent.clone()), cwd: r.cwd.clone(), term: Some(view.clone()),
            });
        }
        // Bottom panel tabs with an agent or a command of their own (commands started from an app are below).
        for view in &self.bottom_terms {
            if self.running_cmds.values().any(|w| w.upgrade().as_ref() == Some(view)) { continue; }
            let r = view.read(cx);
            if r.exited || (r.active_agent.is_none() && !r.busy) { continue; }
            let state = if r.needs_attention || r.awaiting { 1 } else if r.busy || r.active_tool.is_some() { 0 } else { 2 };
            let project = project_of(&r.cwd);
            let text = r.title.clone().filter(|t| !t.is_empty()).or_else(|| r.active_command.clone()).unwrap_or_else(|| "Terminal".into());
            out.push(Activity { state, tab: None, project: project.map(|p| p.key.clone()), branch: worktree_label(project, &r.cwd),
                title: text.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string(), agent: r.active_agent.clone(), cwd: r.cwd.clone(), term: Some(view.clone()) });
        }
        for ((dir, command), view) in &self.running_cmds {
            let project = project_of(dir);
            out.push(Activity { state: 0, tab: None, project: project.map(|p| p.key.clone()), branch: worktree_label(project, dir), title: command.clone(), agent: None, cwd: dir.clone(), term: view.upgrade() });
        }
        // The session used last first: a tab by when it was last in front, a command of the bottom panel by
        // its project's last use. Stable while working (only bringing something to the front moves it).
        // A tab not brought to the front since launch counts its project's last use (kept across runs), so a
        // restart doesn't fall back to the tab bar's order; tabs of one project then by their own use.
        // A tab's own use (in front, or a prompt typed in it, this run or read from its conversation) comes
        // first; one with none yet goes by its project's.
        let mut projects: HashMap<&str, u128> = HashMap::new();
        let rec: Vec<(u128, u128)> = out.iter().map(|a| {
            let tab = a.tab.map(|id| self.tab_recency(id)).unwrap_or(0);
            let project = if tab > 0 { 0 } else { a.project.as_deref().map(|k| *projects.entry(k).or_insert_with(|| self.project_recency(k, cx))).unwrap_or(0) };
            (if tab > 0 { tab } else { project }, tab)
        }).collect();
        let mut idx: Vec<usize> = (0..out.len()).collect();
        idx.sort_by(|a, b| rec[*b].cmp(&rec[*a]));
        let mut slots: Vec<Option<Activity>> = out.into_iter().map(Some).collect();
        idx.into_iter().filter_map(|i| slots[i].take()).collect()
    }

    /// When a tab was last in front (ms since the epoch), 0 if never seen this run.
    pub(crate) fn tab_recency(&self, id: u64) -> u128 {
        self.tab_used.get(&id).copied().unwrap_or(0).max(self.tab_talk.get(&id).copied().unwrap_or(0))
    }

    /// Reads, in the background, when each agent tab's conversation last got a prompt (tabs brought back at
    /// launch have no use of their own this run yet), so the activity list puts the latest worked on first.
    pub(crate) fn scan_tab_talk(&mut self, cx: &mut Context<Self>) {
        let jobs: Vec<(u64, String, String)> = self.tabs.iter().filter(|t| !self.tab_talk.contains_key(&t.id)).filter_map(|t| match &t.kind {
            TabKind::Terminal { view, agent, .. } => {
                let r = view.read(cx);
                let agent = agent.clone().or_else(|| r.active_agent.clone())?;
                Some((t.id, agent, r.agent_session.clone()?))
            }
            _ => None,
        }).collect();
        if jobs.is_empty() { return; }
        cx.spawn(async move |this, cx| {
            let found: Vec<(u64, u128)> = cx.background_spawn(async move {
                jobs.into_iter().filter_map(|(id, agent, session)| {
                    let file = crate::resume::transcript(&agent, &session)?;
                    Some((id, crate::store::last_prompt_in(&file)? as u128 * 1000))
                }).collect()
            }).await;
            let _ = this.update(cx, |ws, cx| { for (id, t) in found { ws.tab_talk.entry(id).or_insert(t); } cx.notify(); });
        }).detach();
    }

    /// When a project was last used: a tab of it in front, or (from earlier runs) a terminal or file opened in
    /// its folder or one of its worktrees.
    pub(crate) fn project_recency(&self, key: &str, cx: &App) -> u128 {
        let tabs = self.tabs.iter().filter(|t| self.tab_project(t, cx).as_deref() == Some(key)).map(|t| self.tab_recency(t.id)).max().unwrap_or(0);
        let saved = self.known.iter().find(|p| p.key == key).map(|p| {
            let main = p.key.strip_prefix("dir:").map(String::from);
            std::iter::once(p.root.display().to_string()).chain(main).chain(p.worktrees.iter().map(|w| w.display().to_string()))
                .filter_map(|k| self.state.activity.get(&k).copied()).max().unwrap_or(0)
        }).unwrap_or(0) as u128 * 1000;
        tabs.max(saved)
    }

    /// The pointer is on activity row `i`: shows what its agent last said (from the agent's log when the
    /// conversation is known, else the last lines on its screen) beside the list.
    pub(crate) fn hover_activity(&mut self, i: usize, a: &Activity, cx: &mut Context<Self>) {
        if self.activity_hover.as_ref().is_some_and(|h| h.0 == i) { return; }
        self.activity_hover = Some((i, None));
        cx.notify();
        let (session, screen) = match &a.term { Some(v) => { let r = v.read(cx); (r.agent_session.clone(), r.screen_text(8)) }, None => (None, vec![]) };
        cx.spawn(async move |this, cx| {
            let reply = match session { Some(s) => cx.background_spawn(async move { crate::transcript::last_reply(&s, 420) }).await, None => None };
            let text = reply.unwrap_or_else(|| screen.join("\n"));
            let _ = this.update(cx, |ws, cx| if ws.activity_hover.as_ref().is_some_and(|h| h.0 == i) { ws.activity_hover = Some((i, Some(text))); cx.notify(); });
        }).detach();
    }

    /// Goes to an activity: its project, then its tab (or the bottom terminal for a running command).
    /// ⌥⌘↩: the next session waiting for an answer, after the one in front (round the list in tab order), in
    /// any project of any workspace. With many projects, "who needs me now" must be one key, not a scan.
    pub(crate) fn next_waiting(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let acts = self.activities(cx);
        let waiting: Vec<Activity> = acts.into_iter().filter(|a| a.state == 1).collect();
        if waiting.is_empty() { crate::ui::toast("No session is waiting for you", cx); return; }
        let here = self.active_tab;
        let at = here.and_then(|id| waiting.iter().position(|a| a.tab == Some(id)));
        let pick = match at { Some(i) => waiting[(i + 1) % waiting.len()].clone(), None => waiting[0].clone() };
        self.open_activity(&pick, window, cx);
    }

    pub(crate) fn open_activity(&mut self, a: &Activity, window: &mut Window, cx: &mut Context<Self>) {
        self.activity_open = false;
        if let Some(key) = &a.project {
            // Another workspace's: switch to it, then to the tab once its projects are loaded.
            if let Some(ws) = self.other_ws_of(key) {
                self.pending_select = Some((key.clone(), a.tab));
                self.choose_workspace(ws, cx);
                if a.tab.is_some() { cx.notify(); return; }
            } else if self.selected.as_ref() != Some(key) { self.selected = Some(key.clone()); self.expanded.insert(key.clone()); self.refresh_project(cx); }
        }
        self.settings_page = None;
        match a.tab {
            Some(id) => { self.reveal_tab.set(true); self.activate_tab(id, cx); }
            // A command or shell in the bottom panel: open the panel on its own tab.
            None => {
                if !self.terminal_open { self.toggle_terminal(window, cx); }
                if let Some(view) = a.term.clone().filter(|v| self.bottom_terms.contains(v)) {
                    self.terminal = Some(view.clone());
                    self.terminal_open = true;
                    view.update(cx, |v, cx| v.focus(window, cx));
                }
            }
        }
        cx.notify();
    }
}

impl Workspace {
    /// Opens the branch picker: the current branch to switch it, or the base branch it merges into.
    pub(crate) fn open_branch_menu(&mut self, base: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.branch_menu.as_ref().is_some_and(|(b, _)| *b == base) { self.branch_menu = None; cx.notify(); return; }
        if self.branch_closed.take().is_some_and(|(b, at)| b == base && at.elapsed() < std::time::Duration::from_millis(400)) { return; }
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let input = cx.new(|cx| gpui_component::input::InputState::new(window, cx).placeholder(if base { "Branch this merges into" } else { "Search branches" }));
        cx.subscribe_in(&input, window, move |ws, input, ev: &InputEvent, window, cx| match ev {
            InputEvent::Change => cx.notify(),
            InputEvent::PressEnter { .. } => {
                let q = input.read(cx).value().to_lowercase();
                if let Some(b) = ws.branch_list.iter().find(|b| b.to_lowercase().contains(&q)).cloned() { ws.pick_branch(b, window, cx); }
            }
            _ => {}
        }).detach();
        input.update(cx, |s, cx| s.focus(window, cx));
        self.branch_menu = Some((base, input));
        // Starts empty ("Loading branches…") rather than showing another project's branches, and a late
        // answer for a project that is no longer selected is dropped.
        self.branch_list.clear();
        self.branch_track.clear();
        cx.spawn(async move |this, cx| {
            let r = root.clone();
            let (list, default, track) = cx.background_spawn(async move { (git::branches(&r), git::default_branch(&r), git::branch_tracking(&r)) }).await;
            let _ = this.update(cx, |ws, cx| {
                if ws.current().map(|p| &p.root) != Some(&root) { return; }
                ws.branch_list = list; ws.default_branch = Some(default); ws.branch_track = track; cx.notify();
            });
        }).detach();
        cx.notify();
    }

    pub(crate) fn pick_branch(&mut self, name: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some((base, _)) = self.branch_menu.take() else { return };
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        if base {
            self.state.base_branch.insert(root.display().to_string(), name.split_once('/').map(|(_, b)| b.to_string()).unwrap_or(name));
            self.save_state();
        } else if let Some((key, path)) = self.branch_elsewhere(&name) {
            // Checked out in another worktree: Git would refuse here, so the project goes there instead.
            self.choose_worktree(key, path, cx);
        } else {
            self.run_git(root, move |r| git::switch_branch(r, &name), cx);
        }
        self.refocus(window, cx);
        cx.notify();
    }

    /// The other worktree of the current project that has `branch` (a local name, or "origin/name") checked out.
    pub(crate) fn branch_elsewhere(&self, branch: &str) -> Option<(String, PathBuf)> {
        let p = self.current()?;
        let short = branch.strip_prefix("origin/").unwrap_or(branch);
        p.worktrees.iter().find(|w| w.path != p.root && w.branch.as_deref() == Some(short)).map(|w| (p.key.clone(), w.path.clone()))
    }

    /// Where the current branch merges into: the user's pick, else the repository's default branch.
    pub(crate) fn base_branch(&self) -> Option<String> {
        let root = self.current()?.root.display().to_string();
        self.state.base_branch.get(&root).cloned().or_else(|| self.default_branch.clone())
    }
}

impl Workspace {
    /// Names a project in Parcel (the sidebar, tabs, the deck, the phone); its folder keeps its name. Empty
    /// goes back to the folder's name.
    pub(crate) fn rename_project(&mut self, key: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.projects.iter().find(|p| p.key == key).map(|p| p.name.clone()) else { return };
        dialogs::prompt(self, "Rename project", "How this project is named in Parcel. Its folder keeps its name; leave it empty to use the folder's.".into(), current, "Rename", move |ws, name, cx| {
            let name = name.trim().to_string();
            if name.is_empty() { ws.state.project_names.remove(&key); } else { ws.state.project_names.insert(key.clone(), name); }
            ws.save_state();
            ws.rebuild_known();
            ws.rebuild(cx);
        }, window, cx);
    }

    /// Renames a workspace from the sidebar's workspace menu.
    pub(crate) fn rename_workspace_prompt(&mut self, id: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(current) = self.state.workspaces.iter().find(|w| w.id == id).map(|w| w.name.clone()) else { return };
        self.ws_menu = false;
        dialogs::prompt(self, "Rename workspace", String::new(), current, "Rename", move |ws, name, cx| {
            let name = name.trim().to_string();
            if !name.is_empty() { ws.rename_workspace(&id, name, cx); }
        }, window, cx);
    }

    pub(crate) fn rename_workspace(&mut self, id: &str, name: String, cx: &mut Context<Self>) {
        if let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == id) { w.name = name; }
        self.save_state();
        self.rebuild_known();
        cx.notify();
    }

    pub(crate) fn set_icon_of(&mut self, id: &str, icon: Option<String>, cx: &mut Context<Self>) {
        if let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == id) { w.icon = icon; }
        self.save_state();
        cx.notify();
    }

    /// Asks for folders and adds them to a workspace.
    pub(crate) fn add_folders_to(&mut self, id: String, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: true, prompt: Some("Add to Workspace".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |ws, cx| {
                    if let Some(w) = ws.state.workspaces.iter_mut().find(|w| w.id == id) {
                        for p in paths { let p = std::fs::canonicalize(&p).unwrap_or(p); if !w.folders.contains(&p) { w.folders.push(p); } }
                    }
                    ws.save_state();
                    if ws.ws_choice.as_deref() == Some(&format!("local:{id}")) { ws.rebuild(cx); } else { ws.rebuild_known(); }
                    cx.notify();
                });
            }
        }).detach();
    }

    pub(crate) fn remove_folder_from(&mut self, id: &str, folder: &Path, cx: &mut Context<Self>) {
        if let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == id) { w.folders.retain(|f| f != folder); }
        self.save_state();
        if self.ws_choice.as_deref() == Some(&format!("local:{id}")) { self.rebuild(cx); } else { self.rebuild_known(); }
        cx.notify();
    }

}

#[cfg(test)]
mod picture_tests {
    use super::picture_beside;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_pages_own_pictures_are_found_beside_it() {
        let at = |src: &str| picture_beside(Path::new("/p"), src);
        assert_eq!(at("assets/banner.png"), Some(PathBuf::from("/p/assets/banner.png")));
        assert_eq!(at("./a%20b.svg?raw=true#x"), Some(PathBuf::from("/p/./a b.svg")));
        assert_eq!(at("50%é.png"), Some(PathBuf::from("/p/50%é.png")));
        for elsewhere in ["https://x.y/a.png", "//x.y/a.png", "data:image/png;base64,AA", "", "#top"] { assert_eq!(at(elsewhere), None, "{elsewhere}"); }
    }
}

#[cfg(test)]
mod swipe_tests {
    use super::Swipe;
    use gpui::{point, px, ScrollDelta, ScrollWheelEvent, TouchPhase};

    fn ev(dx: f32, dy: f32, phase: TouchPhase) -> ScrollWheelEvent {
        ScrollWheelEvent { position: point(px(0.), px(0.)), delta: ScrollDelta::Pixels(point(px(dx), px(dy))), touch_phase: phase, ..Default::default() }
    }

    #[test]
    fn momentum_after_a_swipe_neither_moves_nor_switches_again() {
        let mut s = Swipe::default();
        s.feed(&ev(0., 0., TouchPhase::Started), 90.);
        let mut fired = 0;
        for _ in 0..12 { if s.feed(&ev(-10., 0., TouchPhase::Moved), 90.).1.is_some() { fired += 1; } }
        s.feed(&ev(0., 0., TouchPhase::Ended), 90.);
        // macOS momentum: plain moves after Ended, well past the threshold.
        for _ in 0..30 {
            let (block, f) = s.feed(&ev(-12., 0., TouchPhase::Moved), 90.);
            assert!(block);
            if f.is_some() { fired += 1; }
        }
        assert_eq!(fired, 1);
        assert_eq!(s.live(), None);
    }

    #[test]
    fn short_swipe_eases_back_and_momentum_keeps_it_easing() {
        let mut s = Swipe::default();
        s.feed(&ev(0., 0., TouchPhase::Started), 90.);
        for _ in 0..4 { s.feed(&ev(-10., 0., TouchPhase::Moved), 90.); }
        assert_eq!(s.live(), Some(-40.));
        s.feed(&ev(0., 0., TouchPhase::Ended), 90.);
        s.feed(&ev(-5., 0., TouchPhase::Moved), 90.);
        assert!(s.settling());
        assert!(s.live().is_some_and(|x| x < 0. && x >= -40.));
    }

    #[test]
    fn scroll_momentum_passes_through() {
        let mut s = Swipe::default();
        s.feed(&ev(0., 0., TouchPhase::Started), 90.);
        for _ in 0..5 { s.feed(&ev(0., -10., TouchPhase::Moved), 90.); }
        s.feed(&ev(0., 0., TouchPhase::Ended), 90.);
        // Even a sideways-looking momentum event belongs to the scroll that ended.
        let (block, fired) = s.feed(&ev(-30., -2., TouchPhase::Moved), 90.);
        assert!(!block && fired.is_none());
    }

    #[test]
    fn without_phases_a_pause_ends_the_gesture() {
        let mut s = Swipe::default();
        for _ in 0..4 { s.feed(&ev(-10., 0., TouchPhase::Moved), 90.); }
        assert_eq!(s.live(), Some(-40.));
        s.last = Some(std::time::Instant::now() - std::time::Duration::from_millis(250));
        // Easing back by now.
        assert!(s.live().is_some_and(|x| x > -40.));
        // The next event starts over instead of adding to the old travel.
        s.last = Some(std::time::Instant::now() - std::time::Duration::from_secs(1));
        s.feed(&ev(-10., 0., TouchPhase::Moved), 90.);
        assert!(s.x.abs() <= 10.);
    }
}

#[cfg(test)]
mod rehome_tests {
    use super::rehome_saved_terminal;

    #[test]
    fn a_terminal_of_a_deleted_worktree_comes_back_in_its_project() {
        let base = std::env::temp_dir().join(format!("parcel-rehome-{}", uuid::Uuid::new_v4().simple()));
        let main = base.join("Shop");
        let other = base.join("Shopping");
        std::fs::create_dir_all(&main).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let folders = vec![main.clone(), other.clone()];
        // Saved without its project (older version): found by name, a sibling worktree of the main folder.
        let mut t = crate::store::SavedTab { kind: "terminal".into(), cwd: Some(base.join("Shop-srp")), ..Default::default() };
        rehome_saved_terminal(&mut t, &folders);
        assert_eq!(t.cwd.as_deref(), Some(main.as_path()));
        assert_eq!(t.project.as_deref(), Some(format!("dir:{}", main.display()).as_str()));
        // Its project recorded: that one, whatever the name.
        let mut t = crate::store::SavedTab { kind: "terminal".into(), cwd: Some(base.join("elsewhere")), project: Some(format!("dir:{}", other.display())), ..Default::default() };
        rehome_saved_terminal(&mut t, &folders);
        assert_eq!(t.cwd.as_deref(), Some(other.as_path()));
        // A folder that still exists is left alone; one matching nothing stays as it was.
        let mut t = crate::store::SavedTab { kind: "terminal".into(), cwd: Some(main.clone()), ..Default::default() };
        rehome_saved_terminal(&mut t, &folders);
        assert_eq!((t.cwd.as_deref(), t.project.as_deref()), (Some(main.as_path()), None));
        let mut t = crate::store::SavedTab { kind: "terminal".into(), cwd: Some(base.join("Unrelated")), ..Default::default() };
        rehome_saved_terminal(&mut t, &folders);
        assert_eq!(t.cwd.as_deref(), Some(base.join("Unrelated").as_path()));
        let _ = std::fs::remove_dir_all(&base);
    }
}

#[cfg(test)]
mod worktree_tabs_tests {
    use super::under_any;
    use std::path::{Path, PathBuf};

    #[test]
    fn a_tab_belongs_to_a_worktree_by_whole_path_parts() {
        let dirs = [PathBuf::from("/h/.parcel/worktrees/app/brisk-harbor-3f2a")];
        assert!(under_any(Path::new("/h/.parcel/worktrees/app/brisk-harbor-3f2a"), &dirs));
        assert!(under_any(Path::new("/h/.parcel/worktrees/app/brisk-harbor-3f2a/src/main.rs"), &dirs));
        // A sibling whose name starts the same, and the main folder, are not in it.
        assert!(!under_any(Path::new("/h/.parcel/worktrees/app/brisk-harbor-3f2a-2/src"), &dirs));
        assert!(!under_any(Path::new("/h/dev/app/src"), &dirs));
    }
}
