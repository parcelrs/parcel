//! App data: project list, settings, panel layout and trusted host keys, under the platform config directory.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::PathBuf;

/// The app's data folder. Settings from before the rename (StackerConnect) move here on first launch.
pub fn dir() -> PathBuf {
    static DIR: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        if let Some(d) = std::env::var_os("PARCEL_DATA_DIR") { return PathBuf::from(d); }
        let base = dirs::config_dir().unwrap_or_else(std::env::temp_dir);
        let dir = base.join("Parcel");
        let old = base.join("StackerConnect");
        if !dir.exists() && old.is_dir() { let _ = std::fs::rename(&old, &dir); }
        dir
    }).clone()
}
/// Running on a separate data folder (`PARCEL_DATA_DIR`, used by scripts/demo.sh): other apps' workspaces
/// and settings are left out so the window shows only that folder's projects.
pub fn isolated() -> bool { std::env::var_os("PARCEL_DATA_DIR").is_some() }
pub fn global_connections_file() -> PathBuf { dir().join("connections.json") }

#[derive(Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme_mode: String,
    pub ui_font_size: f32,
    pub terminal_font_size: f32,
    pub terminal_font_family: String,
    pub auto_hide_sidebars: bool,
    pub shell: String,
    pub update_channel: String,
    pub auto_update: bool,
    /// Custom update manifest URL; empty uses the default.
    pub update_url: String,
    /// Editor text size in points; changed from the editor's header (− / +).
    pub editor_font_size: f32,
    /// Show running dev servers in the menu bar.
    pub menu_bar_servers: bool,
    /// Keep the Mac awake with the lid closed while agents work (macOS; `awake.rs`). Off until asked for, and
    /// only after the person allowed it once.
    #[serde(default)]
    pub keep_awake: bool,
    /// When to show the transfer review: "smart" (default), "always" or "never".
    pub confirm_transfers: String,
    pub browser_show_hidden: bool,
    pub browser_folders_first: bool,
    /// "default" or "symbols" (colorful icons from an installed editor's Symbol Icons theme).
    pub file_icons: String,
    /// Start AI CLI agents (Claude Code, Codex, Antigravity…) with permission bypass flags enabled by default.
    #[serde(default = "default_true")]
    pub bypass_permissions: bool,
    /// CLI agent that drafts commit messages: "claude", "codex", "opencode" or "off".
    #[serde(default = "default_commit_agent")]
    pub commit_agent: String,
    /// How commit messages look: "repo" (the project's own style) or "conventional" (`type(scope): summary`).
    #[serde(default = "default_commit_style")]
    pub commit_style: String,
    /// Strip "Co-Authored-By: Claude…" and similar AI agent credits from commit messages. On by default.
    #[serde(default = "default_true")]
    pub hide_agent_credits: bool,
    /// Remove invisible characters (zero-width spaces, bidi controls, odd spaces) from commit messages
    /// and from the files a commit stages. On by default.
    #[serde(default = "default_true")]
    pub clean_hidden_chars: bool,
    /// Reopen the last session's tabs on launch: shells in their folders, CLI agents resuming their
    /// conversations, files and project pages. On by default.
    #[serde(default = "default_true")]
    pub restore_session: bool,
    /// The welcome and setup screen was completed (it opens by itself on a first launch with no projects).
    pub onboarded: bool,
    /// The Changes view shows old and new side by side instead of one column.
    #[serde(default)]
    pub diff_split: bool,
    /// Tabs running a CLI agent show its icon before the name.
    #[serde(default = "default_true")]
    pub tab_agent_icons: bool,
    /// How many sessions the agents list's Recent shows.
    #[serde(default = "default_recent_count")]
    pub recent_count: usize,
    /// System notifications, each kind on its own. An agent asking for you, an agent done with a turn, a long
    /// command that failed and finished uploads are on by default; plan limits nearly used up are off.
    #[serde(default = "default_true")]
    pub notify_waiting: bool,
    #[serde(default = "default_true")]
    pub notify_done: bool,
    #[serde(default = "default_true")]
    pub notify_failed: bool,
    #[serde(default = "default_true")]
    pub notify_uploads: bool,
    #[serde(default)]
    pub notify_limits: bool,
    /// GitHub: CI of the current branch finishes, a pull request is reviewed or a review is asked of you.
    #[serde(default = "default_true")]
    pub notify_github: bool,
    /// Notify only while Parcel isn't the app in front (otherwise: unless the tab is already on screen).
    #[serde(default = "default_true")]
    pub notify_background_only: bool,
    #[serde(default)]
    pub notify_sound: bool,
    /// Imported workspaces follow the app they came from: its list is read again now and then.
    #[serde(default)]
    pub sync_workspaces: bool,
    /// The relay the phone companion goes through ("wss://relay.example.com"); empty keeps the companion off.
    #[serde(default)]
    pub relay_url: String,
    /// Open goals allowed across projects at once; "Set goal" waits until one is reached.
    #[serde(default = "default_max_open_goals")]
    pub max_open_goals: usize,
    /// Projects in the deck behind the card: "all" workspaces, or only the "workspace" shown.
    #[serde(default = "default_deck_scope")]
    pub deck_scope: String,
    /// Switch a tool to another saved account (aisw) when the one in use is close to a limit: the one with the
    /// most left, as last seen. Off until asked for.
    #[serde(default)]
    pub auto_switch_accounts: bool,
    /// What the tab bar's + starts with one click: the key of the agent opened last ("claude", "codex"…),
    /// or empty for a plain terminal. The menu beside it still offers every agent.
    #[serde(default)]
    pub last_new_tab: String,
    /// The agent asked for a second opinion last ("codex", "agy"…): the Second opinion button asks it with one
    /// click. Empty: the first installed agent other than the one being reviewed.
    #[serde(default)]
    pub review_agent: String,
    /// How many times a reviewer looks before a second opinion stops to ask the person: the review goes back to
    /// the agent, its answer to the reviewer, and so on, until they agree or this many reviews have been made.
    #[serde(default = "default_review_rounds")]
    pub review_rounds: usize,
    /// How each ship step an agent can do is routed, by step (see `ACTIONS`); steps not listed use the defaults.
    pub action_routes: BTreeMap<String, ActionRoute>,
}

fn default_deck_scope() -> String { "all".into() }
fn default_review_rounds() -> usize { 3 }

/// The ship steps an agent can do: (key, name).
pub const ACTIONS: [(&str, &str); 7] = [
    ("commit_push", "Commit and push"), ("commit", "Commit"), ("create_pr", "Create PR"), ("resolve_conflicts", "Resolve conflicts"),
    ("fix_ci", "Fix CI"), ("fix_comments", "Fix comments"), ("fix_merge_blocked", "Fix merge blocker"),
];

/// How a click on a step is carried out: Parcel's own dialog (commit message, pull request), the prompt
/// prepared in the agent tab already open here (sent with Return), sent there, or sent in a new agent tab.
pub const ROUTE_MODES: [(&str, &str); 4] = [("dialog", "Dialog"), ("prepare", "Reuse tab (prepare)"), ("send", "Reuse tab (submit)"), ("new", "New tab (submit)")];

/// One step's routing ("Route selected action"): which agent and model start in a new
/// tab, and what a click and a ⌘-click do. Empty fields use the defaults (see `resolved`).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ActionRoute {
    /// CLI agent key ("claude", "codex"…); empty: the commit-message agent.
    pub agent: String,
    /// Model handed to it with `--model`; empty: the agent's own default.
    pub model: String,
    /// A ROUTE_MODES key for a click, and for a ⌘-click (Ctrl-click elsewhere).
    pub click: String,
    pub cmd_click: String,
}

impl ActionRoute {
    /// With the defaults filled in: a click prepares the step's prompt in the agent tab open
    /// here, a ⌘-click sends it in a new tab. Commits and pull requests can use Parcel's dialog instead.
    pub fn resolved(&self, action: &str) -> ActionRoute {
        let dialog = matches!(action, "commit_push" | "commit" | "create_pr");
        let mut r = self.clone();
        if r.click.is_empty() || (r.click == "dialog" && !dialog) { r.click = "prepare".into(); }
        if r.cmd_click.is_empty() || (r.cmd_click == "dialog" && !dialog) { r.cmd_click = "new".into(); }
        r
    }
    pub fn mode(&self, cmd: bool) -> &str { if cmd { &self.cmd_click } else { &self.click } }
}

fn default_max_open_goals() -> usize { 3 }

fn default_commit_agent() -> String { "claude".into() }
fn default_commit_style() -> String { "repo".into() }

fn default_true() -> bool { true }
fn default_recent_count() -> usize { 5 }

impl Default for Settings {
    fn default() -> Self {
        Self { theme_mode: "system".into(), ui_font_size: 13., terminal_font_size: 12.,
            terminal_font_family: String::new(), auto_hide_sidebars: true, shell: String::new(),
            update_channel: "stable".into(), auto_update: true, update_url: String::new(), editor_font_size: 12., menu_bar_servers: true, keep_awake: false, confirm_transfers: "smart".into(),
            browser_show_hidden: true, browser_folders_first: true, file_icons: "default".into(), bypass_permissions: true, commit_agent: default_commit_agent(), commit_style: default_commit_style(), hide_agent_credits: true, clean_hidden_chars: true, restore_session: true, onboarded: false, diff_split: false, tab_agent_icons: true, recent_count: default_recent_count(),
            notify_waiting: true, notify_done: true, notify_failed: true, notify_uploads: true, notify_limits: false, notify_github: true, notify_background_only: true, notify_sound: false, sync_workspaces: false, relay_url: String::new(), max_open_goals: default_max_open_goals(), deck_scope: default_deck_scope(), auto_switch_accounts: false, last_new_tab: String::new(), review_agent: String::new(), review_rounds: default_review_rounds(), action_routes: BTreeMap::new() }
    }
}

/// What a server has of a project: the last commit uploaded in full, and files uploaded one by one since
/// (relative path → modified time in seconds and size) so they don't count as waiting until they change again.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct UploadMark { pub commit: String, pub files: BTreeMap<String, (u64, u64)> }

/// A tab to reopen: "terminal" (a shell, or a CLI agent and its conversation), "file", "home", "goals" and others.
/// `command`: a line a "terminal" tab without an agent runs in its shell (written by scripts/demo.sh; the app
/// saves None, so it runs once).
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedTab { pub kind: String, pub cwd: Option<PathBuf>, pub agent: Option<String>, pub session: Option<String>, pub path: Option<PathBuf>, pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")] pub command: Option<String>,
    /// Changes tab: its scope (0 all, 1 staged, 2 not staged, 3 committed).
    #[serde(skip_serializing_if = "Option::is_none")] pub scope: Option<u8>,
    /// Commit tab: (full hash, short hash, subject).
    #[serde(skip_serializing_if = "Option::is_none")] pub commit: Option<(String, String, String)>,
    /// Agent tab shown as chat rather than as its terminal.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub chat: bool,
    /// The user named the tab: its name stays, instead of the title the agent gives its session.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub renamed: bool,
    /// The agent was waiting for the person when this was saved: the tab comes back waiting.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub waiting: bool,
    /// When the tab was last used (ms since 1970), so the lists of sessions keep their order across a restart.
    #[serde(default, skip_serializing_if = "is_zero")] pub used: u64,
    /// The project the tab belonged to, so it stays in that project's row when its folder is gone (a worktree
    /// deleted under a running agent) and comes back there.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub project: Option<String>,
    /// A second opinion: the saved tab (its place in the list) whose agent's work this tab's agent reviews,
    /// and whether the review was already handed back.
    #[serde(default, skip_serializing_if = "Option::is_none")] pub review_of: Option<usize>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")] pub review_sent: bool }

fn is_zero(n: &u64) -> bool { *n == 0 }

/// A command run from a project page, kept for its Recent list.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RunRecord {
    pub dir: PathBuf, pub label: String, pub command: String, pub branch: Option<String>,
    /// Start, seconds since 1970; how long it ran; its exit status (None when it was stopped).
    pub started: u64, pub secs: u64, pub code: Option<i32>,
    /// A deploy or publish (listed under Deploy rather than Run).
    pub deploy: bool,
}

/// The tabs open when Parcel last quit.
#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Session { pub tabs: Vec<SavedTab>, pub active: Option<usize>,
    /// The tab each project (or worktree) had in front last, as its place in `tabs`, so coming back to a project
    /// after a restart lands where the person was.
    pub fronts: Vec<(String, usize)>,
    /// The welcome page was on screen: it opens again.
    #[serde(default)] pub welcome: bool,
    /// The bottom panel's terminals by folder (written by older versions; `bottom_tabs` replaces it).
    pub bottom: Vec<PathBuf>,
    /// The bottom panel's terminals, with the agent running in each and its conversation.
    pub bottom_tabs: Vec<SavedTab>,
    pub bottom_open: bool }

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Layout { pub left_width: Option<f32>, pub right_width: Option<f32>, pub bottom_height: Option<f32>, pub left_hidden: bool, pub right_hidden: bool,
    /// Widths of the sidebars when they peek over the content (hidden ones), separate from the docked widths.
    pub left_peek_width: Option<f32>, pub right_peek_width: Option<f32> }

/// What's new in a version Parcel updated to, kept across the restart.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct WhatsNew { pub version: String, #[serde(default)] pub changes: Vec<crate::update::Change> }

/// A workspace: a named group of folders.
#[derive(Clone, Default, Serialize, Deserialize)]
pub struct LocalWorkspace { pub id: String, pub name: String, pub folders: Vec<PathBuf>, #[serde(default)] pub icon: Option<String> }

/// How a workspace's projects are listed. `Manual` is "Order added": the folders as they were added, new
/// ones last. `Own` is the order made by dragging projects in the sidebar (`State::project_order`).
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum SortMode { RecentActivity, Name, MostConnections, #[default] Manual, Own }

/// Which projects the sidebar lists (the one selected always shows).
#[derive(Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub enum ProjectFilter { #[default] All, Open, Agents, Servers }

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State { pub workspaces: Vec<LocalWorkspace>, pub sort: SortMode, pub project_filter: ProjectFilter,
    /// Day (since epoch) of the last automatic update check.
    pub update_ping_day: u64,
    /// What each project's folder is known by on its disk (see `moved`), to find it when it was renamed.
    #[serde(default)] pub folder_ids: BTreeMap<String, String>,
    /// Skipped versions by tool key ("app" for Parcel itself).
    pub skipped_updates: BTreeMap<String, String>,
    /// Chosen ship target per project root: "conn:<id>" or "deploy:<id>".
    pub ship_target: BTreeMap<String, String>,
    /// Branch each project merges into (shown after the arrow in the bottom bar), by project root.
    pub base_branch: BTreeMap<String, String>,
    /// Last time a project was used (opened a connection or file), by project root.
    pub activity: BTreeMap<String, u64>,
    /// Uses stamped by older versions on every tab they brought back at launch were put right once.
    pub activity_repaired: bool,
    /// Collapsed groups in the Connections list.
    pub collapsed_groups: std::collections::BTreeSet<String>,
    /// The sidebar's project order when sorted by hand, by workspace ("local:id", "" for the loose folders),
    /// as project keys: set by dragging projects.
    #[serde(default)] pub project_order: BTreeMap<String, Vec<String>>,
    /// Hand-made orders that were kept under "Order added" were moved to their own sort once.
    #[serde(default)] pub own_order_split: bool,
    /// Files opened last in each project, newest first, by project root: the Files tab's Recent section.
    #[serde(default)] pub recent_files: BTreeMap<String, Vec<String>>,
    /// Each account's limits when it was last in use, by "<tool>|<account>": (limits, seconds since the epoch).
    /// Names given to projects in Parcel, by project key ("dir:<path>"); the folder keeps its own name.
    #[serde(default)] pub project_names: BTreeMap<String, String>,
    /// Prompts sent from the chat, oldest first (300 at most): earlier prompts complete new ones.
    #[serde(default)] pub prompt_history: Vec<String>,
    #[serde(default)] pub account_limits: BTreeMap<String, (crate::accounts::Usage, u64)>,
    /// Each project's own icon and stack logo as last found (project key → paths), so the sidebar shows them at
    /// launch instead of after every folder has been read.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")] pub project_icons: BTreeMap<String, (Option<PathBuf>, Option<PathBuf>)>,
    /// The Files tab's Recent section folded away.
    #[serde(default)] pub recent_folded: bool,
    /// The sort chosen in a workspace, by the same key; `sort` is the default for the others.
    #[serde(default)] pub ws_sort: BTreeMap<String, SortMode>,
    /// The release notes of the version an update is installing: shown once it's running.
    #[serde(default)] pub whats_new: Option<WhatsNew>,
    /// History shows every branch's commits (the graph with all its lanes), not only the checked-out one's.
    #[serde(default)] pub history_all: bool,
    /// Upload tracking per server and project ("<connection id>|<project folder>").
    pub upload_marks: BTreeMap<String, UploadMark>,
    /// Environment chosen per deploy target (by target id).
    pub deploy_env: BTreeMap<String, String>,
    /// Worktree in use per project (by project key), when not the main one.
    pub worktree_choice: BTreeMap<String, PathBuf>,
    /// Feature labels of worktrees, by folder ("Fix upload stall after wake"), named from the first prompt an
    /// agent got there.
    pub worktree_labels: BTreeMap<String, String>,
    /// Worktree folders already named from a first prompt (or tried), so it happens once.
    pub named_worktrees: std::collections::BTreeSet<String>,
    /// The way pull requests were last merged here ("squash", "merge", "rebase").
    pub merge_method: Option<String>,
    /// Per-project step routing (by main folder), for steps whose scope is "This project"; over `action_routes`.
    pub project_action_routes: BTreeMap<String, BTreeMap<String, ActionRoute>>,
    /// Merged branches already deployed (or whose deploy was skipped), as "<main folder>|<branch>".
    pub merge_deployed: std::collections::BTreeSet<String>,
    /// Tabs to reopen on the next launch.
    pub session: Session,
    /// Commands run from project pages, newest last (the last 200).
    pub run_history: Vec<RunRecord>,
    /// The phone companion's pairing secret (base64url, 32 bytes); None until a phone is paired.
    #[serde(default)] pub companion_secret: Option<String>,
    /// Sources imported from (see `ws_import`), read again by "Keep in sync" when they keep a list of their own.
    #[serde(default)] pub imported_sources: std::collections::BTreeSet<String>,
    /// Workspaces made by an import, by the imported workspace's key: the Parcel workspace it became.
    #[serde(default)] pub imported_workspaces: BTreeMap<String, String>,
    /// The folders an import put in each workspace (by Parcel workspace id), so a sync can take back what the
    /// source dropped and leave folders added here alone.
    #[serde(default)] pub imported_folders: BTreeMap<String, Vec<PathBuf>>,
    /// Workspace shown in the sidebar: "local:<id>", or None for the loose folders.
    pub workspace: Option<String>,
    /// The Connections section is folded.
    pub connections_folded: bool,
    /// Folded sections of the Changes list ("staged", "unstaged", "committed").
    pub folded_sections: std::collections::BTreeSet<String>,
    /// Changes listed as a folder tree instead of a flat list.
    pub changes_tree: bool, pub projects: Vec<PathBuf>, pub known_hosts: BTreeMap<String, String>, pub settings: Settings, pub layout: Layout }

impl State {
    pub fn load() -> Self {
        let mut s: Self = std::fs::read_to_string(dir().join("state.json")).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if !s.activity_repaired { repair_activity(&mut s.activity, |root| claude_log_time(root)); s.activity_repaired = true; }
        s.split_own_order();
        s
    }

    /// Dragging used to keep the hand-made order under "Order added", so that sort listed the last order dragged
    /// instead of the order the folders were added in. A workspace that has such an order now has it as its own
    /// sort ("My order"), and "Order added" lists the folders as added. Done once.
    pub fn split_own_order(&mut self) {
        if self.own_order_split { return; }
        self.own_order_split = true;
        let keys: Vec<String> = self.project_order.iter().filter(|(_, order)| !order.is_empty()).map(|(k, _)| k.clone()).collect();
        for k in keys {
            if self.ws_sort.get(&k).copied().unwrap_or(self.sort) == SortMode::Manual { self.ws_sort.insert(k, SortMode::Own); }
        }
    }
    /// Everything kept about the folder `from` (its place in the lists, name, order, marks, open tabs) goes to `to`.
    /// What imports remember of their own source stays, as do the prompts that were written.
    pub fn folder_moved(&mut self, from: &std::path::Path, to: &std::path::Path) {
        let Ok(mut v) = serde_json::to_value(&*self) else { return };
        if let Some(map) = v.as_object_mut() {
            for (k, x) in map.iter_mut() {
                if k != "imported_folders" && k != "prompt_history" { crate::moved::retext_all(x, &from.to_string_lossy(), &to.to_string_lossy()); }
            }
        }
        let Ok(mut new) = serde_json::from_value::<Self>(v) else { return };
        // The new place may have been added by hand already.
        fn once<T: PartialEq>(list: &mut Vec<T>) { let mut i = 0; while i < list.len() { if list[..i].contains(&list[i]) { list.remove(i); } else { i += 1; } } }
        once(&mut new.projects);
        for w in &mut new.workspaces { once(&mut w.folders); }
        for l in new.project_order.values_mut().chain(new.recent_files.values_mut()) { once(l); }
        *self = new;
    }

    pub fn save(&self) {
        let _ = std::fs::create_dir_all(dir());
        if let Ok(json) = serde_json::to_string_pretty(self) { let _ = crate::local::write_atomic(&dir().join("state.json"), json.as_bytes()); }
    }
}

/// Older versions counted every tab brought back at launch as a use, so several projects share the very same
/// second. Those take the time their agent conversation last changed instead (when there is one; else a day
/// earlier, below the real uses of that day); a use stamped alone is real and stays.
pub fn repair_activity(activity: &mut BTreeMap<String, u64>, last_talk: impl Fn(&str) -> Option<u64>) {
    let mut count: std::collections::HashMap<u64, usize> = std::collections::HashMap::new();
    for v in activity.values() { *count.entry(*v).or_default() += 1; }
    for (root, v) in activity.iter_mut() {
        if count.get(v).copied().unwrap_or(0) < 3 { continue; }
        *v = last_talk(root).unwrap_or(v.saturating_sub(86_400));
    }
}

/// When you last wrote to Claude Code in `root` (seconds since the epoch): the newest prompt in its newest
/// conversations. Not the files' own times: an agent brought back at launch writes to its log too.
fn claude_log_time(root: &str) -> Option<u64> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    let name: String = root.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
    let dir = std::path::Path::new(&home).join(".claude/projects").join(name);
    let mut logs: Vec<(std::time::SystemTime, std::path::PathBuf)> = std::fs::read_dir(dir).ok()?.flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "jsonl"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    logs.sort_by(|a, b| b.0.cmp(&a.0));
    logs.into_iter().take(3).filter_map(|(_, path)| last_prompt_in(&path)).max()
}

/// When the person last typed a prompt in a Claude Code transcript (seconds since the epoch, UTC).
pub fn last_prompt_in(path: &std::path::Path) -> Option<u64> {
    {
        use std::io::{Read, Seek, SeekFrom};
        let mut f = std::fs::File::open(path).ok()?;
        let len = f.metadata().ok()?.len();
        // The end first; a long run of tool output can push the last prompt further back.
        for window in [2u64 << 20, 48 << 20] {
            f.seek(SeekFrom::Start(len.saturating_sub(window))).ok()?;
            let mut bytes = vec![];
            f.read_to_end(&mut bytes).ok()?;
            let tail = String::from_utf8_lossy(&bytes);
            let found = tail.lines().rev()
                .filter(|l| l.contains("\"type\":\"user\"") && !l.contains("tool_result") && !l.contains("\"isMeta\":true")
                    // Only what a person typed: no task notices, system prompts or the summary a compaction leaves.
                    && !l.contains("task-notification") && !l.contains("\"promptSource\":\"system\"") && !l.contains("isCompactSummary")
                    && !l.contains("continued from a previous conversation"))
                .find_map(|l| serde_json::from_str::<serde_json::Value>(l).ok().and_then(|v| v["timestamp"].as_str().and_then(iso_secs)));
            if found.is_some() || window >= len { return found; }
        }
        None
    }
}

/// "2026-11-20T11:16:06.846Z" as seconds since the epoch (UTC).
fn iso_secs(s: &str) -> Option<u64> {
    let n = |r: std::ops::Range<usize>| s.get(r)?.parse::<i64>().ok();
    let (y, m, d, hh, mm, ss) = (n(0..4)?, n(5..7)?, n(8..10)?, n(11..13)?, n(14..16)?, n(17..19)?);
    // Days from the civil date (Howard Hinnant's algorithm).
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss).ok()
}

#[cfg(test)]
mod activity_tests {
    use super::*;

    #[test]
    fn a_hand_made_order_becomes_its_own_sort_once_and_order_added_stays_the_order_of_the_folders() {
        let mut s = State::default();
        s.project_order.insert("".into(), vec!["dir:/b".into(), "dir:/a".into()]);
        s.project_order.insert("local:x".into(), vec!["dir:/c".into()]);
        s.project_order.insert("local:empty".into(), vec![]);
        s.ws_sort.insert("local:x".into(), SortMode::Manual);
        s.ws_sort.insert("local:last".into(), SortMode::RecentActivity);
        s.project_order.insert("local:last".into(), vec!["dir:/d".into()]);
        s.split_own_order();
        // Under the default (Manual) and under an explicit Manual, the order dragged is now "My order".
        assert!(s.ws_sort.get("") == Some(&SortMode::Own) && s.ws_sort.get("local:x") == Some(&SortMode::Own));
        // Another sort stays as chosen, an empty order changes nothing, and the order itself is kept.
        assert!(s.ws_sort.get("local:last") == Some(&SortMode::RecentActivity) && !s.ws_sort.contains_key("local:empty"));
        assert_eq!(s.project_order[""], ["dir:/b", "dir:/a"]);
        // Choosing "Order added" afterwards is not undone at the next start.
        s.ws_sort.insert("".into(), SortMode::Manual);
        s.split_own_order();
        assert!(s.ws_sort.get("") == Some(&SortMode::Manual));
        // Files from before the sort existed still read.
        let old: State = serde_json::from_str(r#"{"sort":"Manual","ws_sort":{"local:x":"Manual"}}"#).unwrap();
        assert!(!old.own_order_split);
    }

    #[test]
    fn a_saved_tab_keeps_its_wait_and_its_last_use_and_older_files_still_read() {
        // A session file written before these fields existed.
        let old: SavedTab = serde_json::from_str(r#"{"kind":"terminal","agent":"claude","session":"abc","name":"Claude Code"}"#).unwrap();
        assert!(!old.waiting && old.used == 0);
        // Nothing is written for a tab that isn't waiting and has no use yet.
        let plain = serde_json::to_string(&SavedTab { kind: "terminal".into(), ..Default::default() }).unwrap();
        assert!(!plain.contains("waiting") && !plain.contains("used"), "{plain}");
        let tab = SavedTab { kind: "terminal".into(), waiting: true, used: 1_796_400_000_000, ..Default::default() };
        let back: SavedTab = serde_json::from_str(&serde_json::to_string(&tab).unwrap()).unwrap();
        assert!(back.waiting);
        assert_eq!(back.used, 1_796_400_000_000);
    }
    #[test]
    fn a_session_keeps_each_projects_front_tab_and_older_files_still_read() {
        let old: Session = serde_json::from_str(r#"{"tabs":[],"active":null}"#).unwrap();
        assert!(old.fronts.is_empty());
        let s = Session { fronts: vec![("proj-a".into(), 2), ("wt:/w/b".into(), 0)], ..Default::default() };
        let back: Session = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.fronts, vec![("proj-a".to_string(), 2), ("wt:/w/b".to_string(), 0)]);
    }
    #[test]
    fn a_renamed_folder_keeps_its_place_and_its_tabs() {
        let (old, new) = (PathBuf::from("/w/shop"), PathBuf::from("/w/market"));
        let mut s = State { projects: vec![old.clone(), "/w/shopping".into()], ..Default::default() };
        s.workspaces.push(LocalWorkspace { id: "1".into(), name: "Work".into(), folders: vec!["/w/api".into(), old.clone(), new.clone()], icon: None });
        s.project_names.insert("dir:/w/shop".into(), "Shop".into());
        s.project_order.insert("".into(), vec!["dir:/w/shop".into(), "dir:/w/shopping".into()]);
        s.folder_ids.insert("/w/shop".into(), "7:9".into());
        s.session.tabs.push(SavedTab { kind: "terminal".into(), cwd: Some("/w/shop/src".into()), project: Some("dir:/w/shop".into()), ..Default::default() });
        s.session.fronts.push(("dir:/w/shop".into(), 0));
        s.folder_moved(&old, &new);
        assert_eq!(s.projects, vec![new.clone(), "/w/shopping".into()]);
        assert_eq!(s.workspaces[0].folders, vec![PathBuf::from("/w/api"), new.clone()]);
        assert_eq!(s.project_names.get("dir:/w/market").map(String::as_str), Some("Shop"));
        assert_eq!(s.project_order[""], ["dir:/w/market", "dir:/w/shopping"]);
        assert_eq!(s.folder_ids.get("/w/market").map(String::as_str), Some("7:9"));
        assert_eq!((s.session.tabs[0].cwd.as_deref(), s.session.tabs[0].project.as_deref()), (Some(std::path::Path::new("/w/market/src")), Some("dir:/w/market")));
        assert_eq!(s.session.fronts, vec![("dir:/w/market".to_string(), 0)]);
    }

    #[test]
    fn uses_stamped_together_at_launch_fall_back_to_their_last_conversation() {
        let mut a: BTreeMap<String, u64> = [("a", 1000), ("b", 1000), ("c", 1000), ("d", 900), ("e", 1200)].into_iter().map(|(k, v)| (k.to_string(), v)).collect();
        repair_activity(&mut a, |r| match r { "a" => Some(950), "b" => Some(5000), _ => None });
        assert_eq!(a["a"], 950);            // its conversation
        assert_eq!(a["b"], 5000);
        assert_eq!(a["c"], 0);              // no conversation: a day back
        assert_eq!(a["d"], 900);            // stamped alone: real
        assert_eq!(a["e"], 1200);
    }

    #[test]
    fn iso_times_read_as_epoch_seconds() {
        assert_eq!(iso_secs("1970-01-02T00:00:00.000Z"), Some(86_400));
        assert_eq!(iso_secs("2026-11-20T11:16:06.846Z"), Some(1_795_173_366));
    }
}
