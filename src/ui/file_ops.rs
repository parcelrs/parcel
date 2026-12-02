//! The Files tab's file work: a new file or folder, rename, duplicate, copy / cut / paste, and moving things into
//! a folder by dragging them there. The work on the disk is plain functions (tested at the bottom); the methods of
//! `Workspace` run it (off the main thread where it can take time) and then bring the tree, the open tabs, Recent
//! and Git up to date. Nothing here ever puts one file over another: a name that is taken gets "copy" added when
//! copying, and is left alone when moving.
use super::*;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, menu::{PopupMenu, PopupMenuItem}};
use gpui_kit_assets::IconName;
use std::io;

// ───────────────────────────── names and plans ─────────────────────────────

/// Why `name` can't name a file or a folder, in a few words; `None` when it can.
pub(crate) fn bad_name(name: &str) -> Option<&'static str> {
    if name.is_empty() { return Some("The name is empty."); }
    if name == "." || name == ".." { return Some("That name isn't allowed."); }
    if name.contains(['/', '\\', '\0']) { return Some("A name can't contain / or \\."); }
    if cfg!(windows) && name.contains([':', '*', '?', '"', '<', '>', '|']) { return Some("A name can't contain : * ? \" < > |"); }
    None
}

/// "archive.tar.gz" → ("archive.tar", ".gz"); ".env" → (".env", ""); "Makefile" → ("Makefile", "").
fn split_name(name: &str) -> (&str, &str) {
    match name.rfind('.') { Some(i) if i > 0 && i + 1 < name.len() => (&name[..i], &name[i..]), _ => (name, "") }
}

/// `name` with " copy" before its extension, then " copy 2", " copy 3"…: the first that `taken` doesn't know.
pub(crate) fn copy_name(name: &str, taken: impl Fn(&str) -> bool) -> String {
    let (stem, ext) = split_name(name);
    (1u32..).map(|n| if n == 1 { format!("{stem} copy{ext}") } else { format!("{stem} copy {n}{ext}") }).find(|c| !taken(c)).unwrap_or_else(|| name.to_string())
}

/// Where `path` is after `from` moved to `to`; `None` when it isn't `from` or inside it.
pub(crate) fn rebase(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    path.strip_prefix(from).ok().map(|rest| if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) })
}

/// One thing to move or copy: where it is and where it goes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Transfer { pub from: PathBuf, pub to: PathBuf, pub copy: bool }

/// Where each of `sources` lands when moved or copied into `dest`, and what is left out, with the reason.
/// A folder carries what is inside it, so something picked together with its own folder isn't done twice; a folder
/// never goes into itself; a move onto a name that is taken is left out, a copy takes a free name.
pub(crate) fn plan_transfer(sources: &[PathBuf], dest: &Path, copy: bool, exists: &dyn Fn(&Path) -> bool) -> (Vec<Transfer>, Vec<String>) {
    let (mut plan, mut notes): (Vec<Transfer>, Vec<String>) = (vec![], vec![]);
    for s in sources.iter().filter(|s| !sources.iter().any(|o| o != *s && s.starts_with(o))) {
        let Some(name) = s.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
        if dest.starts_with(s) { notes.push(format!("\"{name}\" can't go into itself")); continue; }
        // Moved into the folder it is already in: nothing to do.
        if !copy && s.parent() == Some(dest) { continue; }
        if plan.iter().any(|t| t.from == *s) { continue; }
        let mut to = dest.join(&name);
        let taken = |p: &Path| exists(p) || plan.iter().any(|t| t.to == p);
        if taken(&to) {
            if !copy { notes.push(format!("\"{name}\" is already there")); continue; }
            to = dest.join(copy_name(&name, |n| taken(&dest.join(n))));
        }
        plan.push(Transfer { from: s.clone(), to, copy });
    }
    (plan, notes)
}

// ───────────────────────────── disk work ─────────────────────────────

/// Copies a file or a folder with everything in it. A symbolic link is copied as a link where the system has them.
pub(crate) fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let kind = std::fs::symlink_metadata(from)?.file_type();
    if kind.is_symlink() {
        #[cfg(unix)] { return std::os::unix::fs::symlink(std::fs::read_link(from)?, to); }
        #[cfg(not(unix))] { return std::fs::copy(from, to).map(|_| ()); }
    }
    if kind.is_dir() {
        std::fs::create_dir(to)?;
        for e in std::fs::read_dir(from)? { let e = e?; copy_tree(&e.path(), &to.join(e.file_name()))?; }
        return Ok(());
    }
    std::fs::copy(from, to).map(|_| ())
}

/// Moves `from` to `to`: a rename where both are on one disk, else a copy and then removing the original.
/// `to` must not exist (the plan sees to that): a rename would quietly replace a file that does.
pub(crate) fn move_tree(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::rename(from, to) {
        Err(e) if e.kind() == io::ErrorKind::CrossesDevices => {
            copy_tree(from, to)?;
            if std::fs::symlink_metadata(from)?.is_dir() { std::fs::remove_dir_all(from) } else { std::fs::remove_file(from) }
        }
        other => other,
    }
}

/// One transfer done, or what went wrong. A copy that failed halfway is cleaned up: what is there is only what it wrote.
fn run_transfer(t: &Transfer) -> io::Result<()> {
    if t.copy {
        let r = copy_tree(&t.from, &t.to);
        if r.is_err() { let _ = if t.to.is_dir() { std::fs::remove_dir_all(&t.to) } else { std::fs::remove_file(&t.to) }; }
        r
    } else { move_tree(&t.from, &t.to) }
}

fn name_of(p: &Path) -> String { p.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| p.display().to_string()) }

// ───────────────────────────── the Files tab's actions ─────────────────────────────

/// What a drag over the Files tab would do if let go now.
#[derive(Default)]
pub(crate) struct FilesDrag {
    /// The folder the drop would go into; `None` while the pointer is off the tree or over a row that takes nothing.
    pub dir: Option<PathBuf>,
    /// What is being dragged, and whether it comes from outside Parcel (Finder): that is copied, not moved.
    pub paths: Vec<PathBuf>,
    pub outside: bool,
    /// ⌥ is held: copy.
    pub copy: bool,
    /// How hard the pointer presses on the list's top (-1) or bottom (+1) edge: the list scrolls that way.
    pub edge: f32,
    /// Something keeps the list scrolling while the pointer rests at an edge.
    pub scrolling: bool,
}

impl Workspace {
    /// The rows an action on `path` is for: all the picked ones when `path` is one of them, else just it.
    pub(crate) fn files_targets(&self, path: &Path) -> Vec<PathBuf> {
        if self.picked.contains(path) { let mut v: Vec<PathBuf> = self.picked.iter().cloned().collect(); v.sort(); v } else { vec![path.to_path_buf()] }
    }

    /// Where the header's New file / New folder put the item: in the folder selected in the tree, or the selected
    /// file's folder, else in the project's own folder.
    pub(crate) fn files_new_dir(&self) -> PathBuf {
        let root = self.current().map(|p| p.root.clone()).unwrap_or_default();
        match self.files_selected.as_ref().filter(|p| p.starts_with(&root)) {
            Some(p) => Self::files_dir_of(p, p.is_dir()),
            None => root,
        }
    }

    /// The folder a new item goes into or a paste lands in for a row: the folder itself, or a file's folder.
    fn files_dir_of(path: &Path, is_dir: bool) -> PathBuf { if is_dir { path.to_path_buf() } else { path.parent().map(Path::to_path_buf).unwrap_or_default() } }

    /// Asks for a name and makes a file or a folder in `dir`; a new file opens in the editor.
    pub(crate) fn new_local(&mut self, dir: PathBuf, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.current().and_then(|p| dir.strip_prefix(&p.root).ok().map(|d| d.display().to_string())).filter(|d| !d.is_empty()).unwrap_or_else(|| name_of(&dir));
        dialogs::prompt(self, if folder { "New folder" } else { "New file" }, format!("In {place}"), String::new(), "Create", move |ws, name, cx| {
            if let Some(why) = bad_name(&name) { crate::ui::toast(format!("Could not create it: {why}"), cx); return; }
            let path = dir.join(&name);
            let made = if folder { std::fs::create_dir(&path) } else { std::fs::OpenOptions::new().write(true).create_new(true).open(&path).map(|_| ()) };
            match made {
                Ok(()) => ws.created_local(path, folder, cx),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => crate::ui::toast(format!("Could not create \"{name}\": it already exists"), cx),
                Err(e) => crate::ui::toast(format!("Could not create \"{name}\": {e}"), cx),
            }
        }, window, cx);
    }

    /// A file or folder was made: its row shows, selected, and a file opens.
    fn created_local(&mut self, path: PathBuf, folder: bool, cx: &mut Context<Self>) {
        if let Some(parent) = path.parent().map(Path::to_path_buf) { self.load_tree(parent, cx); }
        self.files_index = None;
        self.reveal_in_files(path.clone(), cx);
        if !folder {
            let handle = self.window;
            cx.spawn(async move |this, cx| upd(&this, handle, cx, move |ws, window, cx| ws.open_local_file(path, window, cx))).detach();
        }
        self.refresh_git(cx);
    }

    /// Asks for a new name for a file or folder and renames it. What is open from it follows.
    pub(crate) fn rename_local(&mut self, path: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        let old = name_of(&path);
        dialogs::prompt(self, "Rename", String::new(), old.clone(), "Rename", move |ws, name, cx| {
            if name == old { return; }
            if let Some(why) = bad_name(&name) { crate::ui::toast(format!("Could not rename: {why}"), cx); return; }
            let Some(parent) = path.parent().map(Path::to_path_buf) else { return };
            let to = parent.join(&name);
            // Only the letters' case changed ("readme" → "README") on a disk that doesn't tell them apart: the same file.
            let same = to.exists() && std::fs::canonicalize(&path).ok() == std::fs::canonicalize(&to).ok();
            if to.exists() && !same { crate::ui::toast(format!("Could not rename: \"{name}\" already exists"), cx); return; }
            match std::fs::rename(&path, &to) {
                Ok(()) => { ws.moved_paths(&[(path.clone(), to.clone())], cx); ws.files_selected = Some(to); ws.load_tree(parent, cx); ws.refresh_git(cx); cx.notify(); }
                Err(e) => crate::ui::toast(format!("Could not rename \"{old}\": {e}"), cx),
            }
        }, window, cx);
    }

    /// Makes a copy next to each of `paths` ("name copy.ext").
    pub(crate) fn duplicate_local(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        let (mut plan, mut notes): (Vec<Transfer>, Vec<String>) = (vec![], vec![]);
        for p in &paths {
            let Some(dir) = p.parent() else { continue };
            // Two picked in one folder must not take the same free name.
            let planned: Vec<PathBuf> = plan.iter().map(|t| t.to.clone()).collect();
            let (one, n) = plan_transfer(std::slice::from_ref(p), dir, true, &|q| q.exists() || planned.iter().any(|x| x == q));
            plan.extend(one); notes.extend(n);
        }
        self.run_transfers(plan, notes, cx);
    }

    /// Remembers `paths` for Paste: copied, or cut (moved where they are pasted).
    pub(crate) fn copy_local(&mut self, paths: Vec<PathBuf>, cut: bool, cx: &mut Context<Self>) {
        let n = paths.len();
        self.files_clip = Some((paths, cut));
        crate::ui::toast(if n == 1 { format!("{} \"{}\"", if cut { "Cut" } else { "Copied" }, self.files_clip.as_ref().map(|c| name_of(&c.0[0])).unwrap_or_default()) } else { format!("{} {n} items", if cut { "Cut" } else { "Copied" }) }, cx);
        cx.notify();
    }

    /// Puts what was copied or cut into `dir`.
    pub(crate) fn paste_local(&mut self, dir: PathBuf, cx: &mut Context<Self>) {
        let Some((paths, cut)) = self.files_clip.clone() else { return };
        let (plan, notes) = plan_transfer(&paths, &dir, !cut, &|q| q.exists());
        if cut && !plan.is_empty() { self.files_clip = None; }
        self.run_transfers(plan, notes, cx);
    }

    /// Items dropped on a folder of the tree: moved when they came from the tree, copied when they came from
    /// outside or ⌥ was held.
    pub(crate) fn drop_into(&mut self, paths: Vec<PathBuf>, dir: PathBuf, copy: bool, cx: &mut Context<Self>) {
        let (plan, notes) = plan_transfer(&paths, &dir, copy, &|q| q.exists());
        // Dropping onto the folder open in the tree opens it, so what was put there shows.
        if !plan.is_empty() && !self.tree_open.contains(&dir) && self.current().is_some_and(|p| p.root != dir) { self.tree_open.insert(dir.clone()); }
        self.run_transfers(plan, notes, cx);
    }

    /// Runs the planned transfers off the main thread, then brings everything up to date.
    fn run_transfers(&mut self, plan: Vec<Transfer>, notes: Vec<String>, cx: &mut Context<Self>) {
        if !notes.is_empty() { crate::ui::toast(notes.join(" · "), cx); }
        if plan.is_empty() { return; }
        cx.spawn(async move |this, cx| {
            let done = cx.background_spawn(async move { plan.into_iter().map(|t| { let r = run_transfer(&t); (t, r) }).collect::<Vec<_>>() }).await;
            let _ = this.update(cx, |ws, cx| ws.transfers_done(done, cx));
        }).detach();
    }

    fn transfers_done(&mut self, done: Vec<(Transfer, io::Result<()>)>, cx: &mut Context<Self>) {
        let (mut moved, mut dirs, mut errors) = (vec![], HashSet::<PathBuf>::new(), vec![]);
        let (mut copies, mut moves, mut last) = (0usize, 0usize, None::<PathBuf>);
        for (t, r) in done {
            match r {
                Ok(()) => {
                    if t.copy { copies += 1 } else { moves += 1; moved.push((t.from.clone(), t.to.clone())); dirs.extend(t.from.parent().map(Path::to_path_buf)); }
                    dirs.extend(t.to.parent().map(Path::to_path_buf));
                    last = Some(t.to);
                }
                Err(e) => errors.push(format!("{}: {e}", name_of(&t.from))),
            }
        }
        if !moved.is_empty() { self.moved_paths(&moved, cx); }
        for d in dirs { if self.tree.contains_key(&d) { self.load_tree(d, cx); } }
        if let Some(l) = &last { self.files_selected = Some(l.clone()); }
        self.files_index = None;
        let where_ = |p: &Option<PathBuf>| p.as_ref().and_then(|p| p.parent()).map(name_of).unwrap_or_default();
        match (copies, moves) {
            (0, 0) => {}
            (c, 0) => crate::ui::toast(if c == 1 { format!("Copied \"{}\"", last.as_ref().map(|p| name_of(p)).unwrap_or_default()) } else { format!("Copied {c} items") }, cx),
            (0, m) => crate::ui::toast(if m == 1 { format!("Moved \"{}\" to \"{}\"", last.as_ref().map(|p| name_of(p)).unwrap_or_default(), where_(&last)) } else { format!("Moved {m} items to \"{}\"", where_(&last)) }, cx),
            (c, m) => crate::ui::toast(format!("Copied {c} and moved {m} items"), cx),
        }
        if !errors.is_empty() { crate::ui::toast(format!("Could not finish: {}", errors.join(" · ")), cx); }
        self.refresh_git(cx);
        cx.notify();
    }

    /// Everything that held a path of something that moved (or was renamed) follows it: the editors and previews
    /// open from it save and show under the new name, and the tree keeps the folders it had open and read.
    pub(crate) fn moved_paths(&mut self, moves: &[(PathBuf, PathBuf)], cx: &mut Context<Self>) {
        let map = |p: &Path| moves.iter().find_map(|(f, t)| rebase(p, f, t));
        for tab in &mut self.tabs {
            match &mut tab.kind {
                TabKind::File(f) => if let FileOrigin::Local(p) = &f.origin { if let Some(n) = map(p) { f.title = name_of(&n); f.origin = FileOrigin::Local(n); } },
                TabKind::Preview(v) if v.remote.is_none() => if let Some(n) = map(&v.path) { v.title = name_of(&n); v.source = n.display().to_string(); v.path = n; },
                _ => {}
            }
        }
        self.tree_open = std::mem::take(&mut self.tree_open).into_iter().map(|p| map(&p).unwrap_or(p)).collect();
        self.picked = std::mem::take(&mut self.picked).into_iter().map(|p| map(&p).unwrap_or(p)).collect();
        if let Some(n) = self.files_selected.as_deref().and_then(map) { self.files_selected = Some(n); }
        let reveal = self.files_reveal.borrow().clone();
        if let Some((p, found)) = reveal { if let Some(n) = map(&p) { *self.files_reveal.borrow_mut() = Some((n, found)); } }
        // The listings of folders inside what moved are kept under their new names, so their rows don't blink out
        // while the folders above them are read again.
        self.tree = std::mem::take(&mut self.tree).into_iter().map(|(dir, entries)| match map(&dir) {
            Some(n) => (n, entries.into_iter().map(|e| LocalEntry { path: map(&e.path).unwrap_or_else(|| e.path.clone()), name: e.name, is_dir: e.is_dir, size: e.size }).collect()),
            None => (dir, entries),
        }).collect();
        for list in self.state.recent_files.values_mut() { for s in list.iter_mut() { if let Some(n) = map(Path::new(s.as_str())) { *s = n.display().to_string(); } } }
        self.files_index = None;
        self.save_state();
        cx.notify();
    }

    /// Closes every folder of the tree.
    pub(crate) fn collapse_tree(&mut self, cx: &mut Context<Self>) {
        if self.tree_open.is_empty() { return; }
        self.tree_open.clear();
        cx.notify();
    }

    // ───────────── dragging over the tree ─────────────

    /// A drag moved over the Files tab. `dir` is the folder under the pointer (`None` off the tree), `edge` the
    /// push on the list's edges, `paths` what is dragged (empty when it is what the last call had). Remembers what a drop would do, opens a closed folder the pointer rests on, and
    /// keeps the list scrolling while it presses on an edge.
    pub(crate) fn files_drag_over(&mut self, dir: Option<PathBuf>, paths: Vec<PathBuf>, outside: bool, alt: bool, edge: f32, cx: &mut Context<Self>) {
        let copy = outside || alt;
        let changed = self.files_drag.dir != dir || self.files_drag.copy != copy;
        // What is dragged is handed over only when it differs from what was noted (an empty list: the same).
        if !paths.is_empty() { self.files_drag.paths = paths; }
        self.files_drag.outside = outside;
        self.files_drag.edge = edge;
        if self.files_drag.dir != dir {
            self.files_drag.dir = dir.clone();
            // Rests on a closed folder: it opens after a moment, like Finder's.
            let root = self.current().map(|p| p.root.clone());
            if let Some(d) = dir.filter(|d| Some(d) != root.as_ref() && d.is_dir() && !self.tree_open.contains(d)) {
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(650)).await;
                    let _ = this.update(cx, |ws, cx| if ws.files_drag.dir.as_ref() == Some(&d) && cx.has_active_drag() && !ws.tree_open.contains(&d) { ws.toggle_dir(d, cx); });
                }).detach();
            }
        }
        self.files_drag.copy = copy;
        if edge != 0. && !self.files_drag.scrolling {
            self.files_drag.scrolling = true;
            cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                    let go = this.update(cx, |ws, cx| {
                        if !cx.has_active_drag() || ws.files_drag.edge == 0. { ws.files_drag.scrolling = false; return false; }
                        let s = ws.files_scroll.0.borrow();
                        let (offset, max) = (s.base_handle.offset(), s.last_item_size.map(|z| (z.contents.height - z.item.height).max(px(0.))).unwrap_or_default());
                        let y = (offset.y - px(14. * ws.files_drag.edge)).clamp(-max, px(0.));
                        s.base_handle.set_offset(point(offset.x, y));
                        drop(s);
                        cx.notify();
                        true
                    });
                    if !go.unwrap_or(false) { break; }
                }
            }).detach();
        }
        if changed { cx.notify(); }
    }

    /// The drag ended or left the tree.
    pub(crate) fn files_drag_end(&mut self, cx: &mut Context<Self>) {
        if self.files_drag.dir.is_none() && self.files_drag.paths.is_empty() && self.files_drag.edge == 0. { return; }
        self.files_drag.dir = None; self.files_drag.paths.clear(); self.files_drag.edge = 0.;
        cx.notify();
    }

    /// The pointer let go over the tree: what was dragged goes into the folder it is over.
    pub(crate) fn files_drop(&mut self, cx: &mut Context<Self>) {
        let (Some(dir), paths, copy) = (self.files_drag.dir.take(), std::mem::take(&mut self.files_drag.paths), self.files_drag.copy) else { self.files_drag_end(cx); return };
        self.files_drag.edge = 0.;
        if !paths.is_empty() { self.drop_into(paths, dir, copy, cx); }
        cx.notify();
    }
}

// ───────────────────────────── the row menu ─────────────────────────────

/// The right-click menu of a row of the Files tab (also of its Recent and search rows).
pub(super) fn row_menu(menu: PopupMenu, this: &WeakEntity<Workspace>, entry: &LocalEntry, uploadable: bool, root: &Path, cx: &App) -> PopupMenu {
    let (path, is_dir) = (entry.path.clone(), entry.is_dir);
    let can_paste = this.upgrade().is_some_and(|ws| ws.read(cx).files_clip.is_some());
    let item = |label: &str, icon: IconName| PopupMenuItem::new(label.to_string()).icon(Icon::new(icon));
    // An action of the workspace on this row's path.
    let on = |f: fn(&mut Workspace, PathBuf, &mut Window, &mut Context<Workspace>)| {
        let (this, path) = (this.clone(), path.clone());
        move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let p = path.clone(); let _ = this.update(cx, |ws, cx| f(ws, p, w, cx)); }
    };
    let folder = Workspace::files_dir_of(&path, is_dir);
    let (new_file, new_folder, paste) = (
        { let (this, d) = (this.clone(), folder.clone()); move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let d = d.clone(); let _ = this.update(cx, |ws, cx| ws.new_local(d, false, w, cx)); } },
        { let (this, d) = (this.clone(), folder.clone()); move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let d = d.clone(); let _ = this.update(cx, |ws, cx| ws.new_local(d, true, w, cx)); } },
        { let (this, d) = (this.clone(), folder.clone()); move |_: &ClickEvent, _: &mut Window, cx: &mut App| { let d = d.clone(); let _ = this.update(cx, |ws, cx| ws.paste_local(d, cx)); } },
    );
    let (t_dup, t_cut, t_copy, t_up, t_pick, t_term, t_trash) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
    let (p_dup, p_cut, p_copy, p_up, p_pick, p_term, p_trash) = (path.clone(), path.clone(), path.clone(), path.clone(), path.clone(), path.clone(), path.clone());
    let (p_copy_path, p_rel, p_reveal) = (path.clone(), path.strip_prefix(root).map(|r| r.display().to_string()).unwrap_or_else(|_| path.display().to_string()), path.clone());
    let menu = menu.item(item(if is_dir { "Open folder" } else { "Open" }, if is_dir { IconName::FolderOpen } else { IconName::FilePen }).on_click(on(|ws, p, w, cx| if p.is_dir() { ws.toggle_dir(p, cx) } else { ws.open_local_file(p, w, cx) })));
    // Upload items only where this project has a server.
    let menu = menu.when(uploadable, |m| m
        .item(item(if is_dir { "Upload folder" } else { "Upload" }, IconName::Upload).on_click(move |_, w, cx| { let p = p_up.clone(); let _ = t_up.update(cx, |ws, cx| { let mut files: Vec<PathBuf> = ws.picked.iter().cloned().collect(); if !files.contains(&p) { files.push(p); } ws.start_upload(files, w, cx) }); }))
        .item(item("Select for upload", IconName::Check).on_click(move |_, _, cx| { let p = p_pick.clone(); let _ = t_pick.update(cx, |ws, cx| ws.toggle_pick(p, cx)); })));
    menu.separator()
        .item(item("New File…", IconName::FilePlus).on_click(new_file))
        .item(item("New Folder…", IconName::FolderPlus).on_click(new_folder))
        .separator()
        .item(item("Rename…", IconName::Pencil).on_click(on(|ws, p, w, cx| ws.rename_local(p, w, cx))))
        .item(item("Duplicate", IconName::CopyPlus).on_click(move |_, _, cx| { let p = p_dup.clone(); let _ = t_dup.update(cx, |ws, cx| { let all = ws.files_targets(&p); ws.duplicate_local(all, cx) }); }))
        .item(item("Cut", IconName::Scissors).on_click(move |_, _, cx| { let p = p_cut.clone(); let _ = t_cut.update(cx, |ws, cx| { let all = ws.files_targets(&p); ws.copy_local(all, true, cx) }); }))
        .item(item("Copy", IconName::Copy).on_click(move |_, _, cx| { let p = p_copy.clone(); let _ = t_copy.update(cx, |ws, cx| { let all = ws.files_targets(&p); ws.copy_local(all, false, cx) }); }))
        .item(item("Paste", IconName::ClipboardPaste).disabled(!can_paste).on_click(paste))
        .separator()
        .item(item("Copy path", IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(p_copy_path.display().to_string()))))
        .item(item("Copy relative path", IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(p_rel.clone()))))
        .item(item(if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in folder" }, IconName::FolderSearch).on_click(move |_, _, _| Workspace::reveal(&p_reveal)))
        .when(is_dir, |m| m.item(item("Open terminal here", IconName::SquareTerminal).on_click(move |_, w, cx| { let p = p_term.clone(); let _ = t_term.update(cx, |ws, cx| ws.open_terminal_in(p, w, cx)); })))
        .separator()
        .item(item(if cfg!(windows) { "Move to Recycle Bin" } else { "Move to Trash" }, IconName::Trash).on_click(move |_, _, cx| { let p = p_trash.clone(); let _ = t_trash.update(cx, |ws, cx| ws.trash_local(vec![p], cx)); }))
}

#[cfg(test)]
mod tests {
    // Not a glob: gpui's own `test` attribute would shadow the standard one.
    use super::{bad_name, copy_name, copy_tree, move_tree, plan_transfer, rebase, run_transfer, Transfer};
    use std::path::{Path, PathBuf};

    fn p(s: &str) -> PathBuf { PathBuf::from(s) }

    #[test]
    fn names_that_cannot_be_used_are_refused() {
        assert!(bad_name("").is_some() && bad_name(".").is_some() && bad_name("..").is_some());
        assert!(bad_name("a/b").is_some() && bad_name("a\\b").is_some() && bad_name("a\0b").is_some());
        assert!(bad_name("notes.txt").is_none() && bad_name(".env").is_none() && bad_name("my file (2).md").is_none());
    }

    #[test]
    fn a_copy_takes_the_first_free_name_before_the_extension() {
        let none = |_: &str| false;
        assert_eq!(copy_name("a.txt", none), "a copy.txt");
        assert_eq!(copy_name("Makefile", none), "Makefile copy");
        assert_eq!(copy_name(".env", none), ".env copy");
        assert_eq!(copy_name("x.tar.gz", none), "x.tar copy.gz");
        let taken = |n: &str| n == "a copy.txt" || n == "a copy 2.txt";
        assert_eq!(copy_name("a.txt", taken), "a copy 3.txt");
    }

    #[test]
    fn paths_follow_a_folder_that_moved() {
        assert_eq!(rebase(&p("/r/a/b.txt"), &p("/r/a"), &p("/r/z")), Some(p("/r/z/b.txt")));
        assert_eq!(rebase(&p("/r/a"), &p("/r/a"), &p("/r/z")), Some(p("/r/z")));
        assert_eq!(rebase(&p("/r/ab/c"), &p("/r/a"), &p("/r/z")), None, "a sibling that only shares the start of the name");
    }

    #[test]
    fn a_move_goes_to_the_folder_and_skips_what_is_already_there() {
        let src = [p("/r/a.txt"), p("/r/dst/in.txt"), p("/r/b/c.txt")];
        let (plan, notes) = plan_transfer(&src, Path::new("/r/dst"), false, &|_| false);
        assert_eq!(plan.iter().map(|t| t.to.clone()).collect::<Vec<_>>(), vec![p("/r/dst/a.txt"), p("/r/dst/c.txt")]);
        assert!(plan.iter().all(|t| !t.copy));
        assert!(notes.is_empty(), "already in the folder: nothing to do, nothing to say");
    }

    #[test]
    fn a_move_onto_a_taken_name_is_left_out_and_never_replaces() {
        let exists = |q: &Path| q == Path::new("/r/dst/a.txt");
        let (plan, notes) = plan_transfer(&[p("/r/a.txt")], Path::new("/r/dst"), false, &exists);
        assert!(plan.is_empty());
        assert_eq!(notes, vec!["\"a.txt\" is already there".to_string()]);
    }

    #[test]
    fn a_copy_onto_a_taken_name_takes_a_free_one() {
        let exists = |q: &Path| q == Path::new("/r/dst/a.txt") || q == Path::new("/r/dst/a copy.txt");
        let (plan, notes) = plan_transfer(&[p("/r/a.txt"), p("/r/other/a.txt")], Path::new("/r/dst"), true, &exists);
        assert!(notes.is_empty());
        assert_eq!(plan.iter().map(|t| t.to.clone()).collect::<Vec<_>>(), vec![p("/r/dst/a copy 2.txt"), p("/r/dst/a copy 3.txt")], "two of one name don't take the same one");
    }

    #[test]
    fn a_folder_picked_with_what_is_inside_it_is_done_once() {
        let (plan, _) = plan_transfer(&[p("/r/a"), p("/r/a/b.txt"), p("/r/c.txt")], Path::new("/r/dst"), false, &|_| false);
        assert_eq!(plan.iter().map(|t| t.from.clone()).collect::<Vec<_>>(), vec![p("/r/a"), p("/r/c.txt")]);
    }

    #[test]
    fn a_folder_cannot_go_into_itself_or_what_is_inside_it() {
        let (plan, notes) = plan_transfer(&[p("/r/a")], Path::new("/r/a/sub"), true, &|_| false);
        assert!(plan.is_empty() && notes.len() == 1);
    }

    #[test]
    fn copying_into_its_own_folder_makes_a_duplicate() {
        let exists = |q: &Path| q == Path::new("/r/a.txt");
        let (plan, _) = plan_transfer(&[p("/r/a.txt")], Path::new("/r"), true, &exists);
        assert_eq!(plan, vec![Transfer { from: p("/r/a.txt"), to: p("/r/a copy.txt"), copy: true }]);
    }

    #[test]
    fn folders_are_copied_and_moved_with_everything_in_them() {
        let dir = std::env::temp_dir().join(format!("parcel-ops-{}", uuid::Uuid::new_v4()));
        let (a, b) = (dir.join("a"), dir.join("b"));
        std::fs::create_dir_all(a.join("sub")).unwrap();
        std::fs::write(a.join("x.txt"), "x").unwrap();
        std::fs::write(a.join("sub/y.txt"), "y").unwrap();
        copy_tree(&a, &b).unwrap();
        assert_eq!(std::fs::read_to_string(b.join("sub/y.txt")).unwrap(), "y");
        assert!(a.join("x.txt").exists(), "a copy leaves the original");
        let c = dir.join("c");
        move_tree(&b, &c).unwrap();
        assert!(!b.exists() && c.join("x.txt").exists() && c.join("sub/y.txt").exists());
        // A copy that cannot finish leaves nothing of itself behind.
        let t = Transfer { from: dir.join("missing"), to: dir.join("never"), copy: true };
        assert!(run_transfer(&t).is_err() && !t.to.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
