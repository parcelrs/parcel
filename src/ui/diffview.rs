//! The Changes view: every changed file's diff in one scrolling list, each file a card. Lines show in one column or old and new side by side. Files fold one
//! by one or all at once; the list is virtualized (only the rows on screen are built), so a large change set
//! scrolls as fast as a small one.
use super::*;
use super::theme::Palette;
use super::view::Tipped as _;
use crate::git::{DiffLine, FileDiff};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex, button::ButtonVariants as _, menu::{DropdownMenu as _, PopupMenuItem}};
use gpui_kit_assets::IconName;
use std::sync::Arc;

/// File header row.
const HEADER: u32 = u32::MAX;
/// "Binary file" row under a header.
const BINARY: u32 = u32::MAX - 1;
/// Rows a picture takes under its header: it is drawn once per row, each showing its own band.
const PICTURE_ROWS: u32 = 10;
/// The end of a file's card and the space before the next.
const FOOTER: u32 = u32::MAX - 2;
/// Space above the first card.
const TOP: u32 = u32::MAX - 3;
/// No line on this side (side by side, a removal without a matching addition or the other way round).
const NONE: u32 = u32::MAX - 4;

/// Side-by-side rows for a file's lines: removals and the additions that follow them share rows; context lines
/// show on both sides; hunk headings span the row (left == right).
fn split_rows(lines: &[DiffLine], fi: usize, rows: &mut Vec<(usize, u32, u32)>) {
    let n = lines.len();
    let mut l = 0;
    while l < n {
        match lines[l] {
            DiffLine::Del(..) => {
                let dels = l;
                while l < n && matches!(lines[l], DiffLine::Del(..)) { l += 1; }
                let adds = l;
                while l < n && matches!(lines[l], DiffLine::Add(..)) { l += 1; }
                let (nd, na) = (adds - dels, l - adds);
                for k in 0..nd.max(na) {
                    rows.push((fi, if k < nd { (dels + k) as u32 } else { NONE }, if k < na { (adds + k) as u32 } else { NONE }));
                }
            }
            DiffLine::Add(..) => { rows.push((fi, NONE, l as u32)); l += 1; }
            _ => { rows.push((fi, l as u32, l as u32)); l += 1; }
        }
    }
}

pub struct ChangesTab {
    pub root: PathBuf,
    /// 0 all changes, 1 staged, 2 not staged.
    pub scope: u8,
    pub files: Arc<Vec<FileDiff>>,
    pub folded: HashSet<usize>,
    /// (file index, line or HEADER / BINARY / FOOTER / TOP, and the right side's line when side by side, NONE
    /// in one column), rebuilt when files, folds or the layout change.
    pub rows: Arc<Vec<(usize, u32, u32)>>,
    /// Old and new side by side.
    pub split: bool,
    pub scroll: UniformListScrollHandle,
    pub loading: bool,
    /// File to scroll to once loaded.
    pub focus: Option<String>,
    pub generation: u64,
    /// A commit from History (full hash, short hash, subject): the view shows what it changed instead of a scope.
    pub commit: Option<(String, String, String)>,
    /// A scroll under way (start, from, to offsets): the list glides to a file rather than jumping.
    pub glide: std::cell::Cell<Option<(std::time::Instant, f32, f32)>>,
    /// A row to glide to once the list has been laid out (a tab just opened from History).
    pub glide_to: std::cell::Cell<Option<(usize, std::time::Instant)>>,
    /// Row height as last drawn, for working out where a file's header is.
    pub row_h: std::cell::Cell<f32>,
    /// Files the reader has ticked off, with the line counts they had then: a file that changes again no longer
    /// counts as seen.
    pub viewed: std::collections::HashMap<String, (u32, u32)>,
}

impl ChangesTab {
    fn rebuild_rows(&mut self) {
        let mut rows = Vec::new();
        for (i, f) in self.files.iter().enumerate() {
            rows.push((i, HEADER, HEADER));
            if !self.folded.contains(&i) {
                if f.binary && self.shows_picture(f) { rows.extend((0..PICTURE_ROWS).map(|band| (i, BINARY, band))); }
                else if f.binary { rows.push((i, BINARY, BINARY)); }
                else if self.split { split_rows(&f.lines, i, &mut rows); }
                else { rows.extend((0..f.lines.len() as u32).map(|l| (i, l, NONE))); }
            }
            // The gap after an open file; folded ones sit back to back.
            if !self.folded.contains(&i) { rows.push((i, FOOTER, FOOTER)); }
        }
        self.rows = Arc::new(rows);
    }

    /// Whether a binary file is drawn under its header: a picture the app decodes, still on disk (the working
    /// tree's, not a commit's, which may not be what is there now).
    fn shows_picture(&self, f: &FileDiff) -> bool {
        let file = self.root.join(&f.path);
        self.commit.is_none() && f.status != 'D' && preview::is_image(&file) && file.is_file()
    }

    fn header_row(&self, fi: usize) -> Option<usize> { self.rows.iter().position(|r| r.0 == fi && r.1 == HEADER) }

    /// Whether the reader has ticked this file off and it is still as it was then.
    fn is_viewed(&self, f: &FileDiff) -> bool { !f.deferred && self.viewed.get(&f.path) == Some(&(f.added, f.removed)) }

    /// The scroll offset that puts row `ix` at the top: rows are `row_h` tall (set by the view), clamped so the
    /// list doesn't scroll past its end. None until the list has been laid out once.
    fn offset_for(&self, ix: usize) -> Option<f32> {
        let row = self.row_h.get();
        let viewport = self.scroll.0.borrow().last_item_size.map(|s| f32::from(s.item.height))?;
        if row <= 0. || viewport <= 0. { return None; }
        let max = (self.rows.len() as f32 * row - viewport).max(0.);
        Some(-(ix as f32 * row).min(max))
    }

    /// Brings a file's header to the top. A list already on screen glides there (see `glide`); one still being
    /// laid out glides as soon as it has been (see `glide_to`).
    fn scroll_to_file(&self, path: &str) {
        let Some(ix) = self.files.iter().position(|f| f.path == path).and_then(|fi| self.header_row(fi)) else { return };
        match self.offset_for(ix) {
            Some(to) => {
                let from = f32::from(self.scroll.0.borrow().base_handle.offset().y);
                if (to - from).abs() > 0.5 { self.glide.set(Some((std::time::Instant::now(), from, to))); }
            }
            None => self.glide_to.set(Some((ix, std::time::Instant::now()))),
        }
    }

    /// One frame of the glide: an ease-out over 280 ms, asking for the next frame until it lands.
    fn step_glide(&self, window: &mut Window) {
        if let Some((ix, asked)) = self.glide_to.get() {
            match self.offset_for(ix) {
                Some(to) => {
                    self.glide_to.set(None);
                    let from = f32::from(self.scroll.0.borrow().base_handle.offset().y);
                    self.glide.set(Some((std::time::Instant::now(), from, to)));
                }
                // Not laid out yet: look again next frame, for a second at most, then jump.
                None if asked.elapsed().as_secs_f32() < 1. => { window.request_animation_frame(); return; }
                None => { self.glide_to.set(None); self.scroll.scroll_to_item_strict(ix, ScrollStrategy::Top); return; }
            }
        }
        let Some((start, from, to)) = self.glide.get() else { return };
        let t = (start.elapsed().as_secs_f32() / 0.28).min(1.);
        let e = 1. - (1. - t).powi(3);
        let handle = self.scroll.0.borrow().base_handle.clone();
        let x = handle.offset().x;
        handle.set_offset(point(x, px(from + (to - from) * e)));
        if t < 1. { window.request_animation_frame(); } else { self.glide.set(None); }
    }
}

impl Workspace {
    /// The file a Changes tab is still loading to show (the working tree's, or `commit`'s), so the row that
    /// asked for it can spin in place of its icon.
    pub(super) fn opening_in_changes(&self, commit: Option<&str>) -> Option<String> {
        let root = self.current().map(|p| &p.root)?;
        self.tabs.iter().find_map(|t| match &t.kind {
            TabKind::Changes(c) if c.loading && &c.root == root && c.commit.as_ref().map(|x| x.0.as_str()) == commit => c.focus.clone(),
            _ => None,
        })
    }

    fn changes_tab_mut(&mut self, id: u64) -> Option<&mut ChangesTab> {
        self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| match &mut t.kind { TabKind::Changes(c) => Some(&mut **c), _ => None })
    }

    /// Like `open_changes`, switching to a scope first (3: the branch's commits).
    pub fn open_changes_in(&mut self, focus: Option<PathBuf>, scope: Option<u8>, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let rel = focus.and_then(|f| f.strip_prefix(&root).ok().map(|r| r.to_string_lossy().replace('\\', "/")));
        self.settings_page = None;
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Changes(c) if c.root == root && c.commit.is_none())).map(|t| t.id) {
            if let Some(c) = self.changes_tab_mut(id) {
                // Committed files are only in the Committed scope, uncommitted ones never are.
                let want = scope.unwrap_or(if c.scope == 3 { 0 } else { c.scope });
                if want != c.scope { c.scope = want; c.folded.clear(); c.files = Arc::new(vec![]); c.rebuild_rows(); }
                if let Some(path) = &rel {
                    if let Some(fi) = c.files.iter().position(|f| &f.path == path) { if c.folded.remove(&fi) { c.rebuild_rows(); } }
                    c.scroll_to_file(path);
                }
            }
            self.activate_tab(id, cx);
            self.load_changes(id, rel, cx);
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, kind: TabKind::Changes(Box::new(ChangesTab {
            root, scope: scope.unwrap_or(0), files: Arc::new(vec![]), folded: HashSet::new(), rows: Arc::new(vec![]),
            scroll: UniformListScrollHandle::new(), loading: true, focus: rel.clone(), generation: 0, split: self.state.settings.diff_split, commit: None, glide: Default::default(), glide_to: Default::default(), row_h: Default::default(), viewed: Default::default(),
        })) });
        self.active_tab = Some(id);
        self.reveal_tab.set(true);
        self.load_changes(id, rel, cx);
        cx.notify();
    }

    /// Opens what a History commit changed, scrolled to `focus`. One commit tab per project, reused: it switches
    /// to the newly opened commit.
    pub fn open_commit_changes(&mut self, hash: String, short: String, subject: String, focus: Option<PathBuf>, cx: &mut Context<Self>) {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return };
        let rel = focus.and_then(|f| f.strip_prefix(&root).ok().map(|r| r.to_string_lossy().replace('\\', "/")));
        self.settings_page = None;
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Changes(c) if c.root == root && c.commit.is_some())).map(|t| t.id) {
            if let Some(c) = self.changes_tab_mut(id) {
                if c.commit.as_ref().map(|c| &c.0) != Some(&hash) { c.folded.clear(); c.files = Arc::new(vec![]); c.rebuild_rows(); }
                c.commit = Some((hash, short, subject));
                if let Some(path) = &rel {
                    if let Some(fi) = c.files.iter().position(|f| &f.path == path) { if c.folded.remove(&fi) { c.rebuild_rows(); } }
                    c.scroll_to_file(path);
                }
            }
            self.activate_tab(id, cx);
            self.load_changes(id, rel, cx);
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, kind: TabKind::Changes(Box::new(ChangesTab {
            root, scope: 0, files: Arc::new(vec![]), folded: HashSet::new(), rows: Arc::new(vec![]),
            scroll: UniformListScrollHandle::new(), loading: true, focus: rel.clone(), generation: 0, split: self.state.settings.diff_split,
            commit: Some((hash, short, subject)), glide: Default::default(), glide_to: Default::default(), row_h: Default::default(), viewed: Default::default(),
        })) });
        self.active_tab = Some(id);
        self.reveal_tab.set(true);
        self.load_changes(id, rel, cx);
        cx.notify();
    }

    /// Reads the diffs in the background; keeps folds of files that are still there.
    pub(crate) fn load_changes(&mut self, id: u64, focus: Option<String>, cx: &mut Context<Self>) {
        let Some(c) = self.changes_tab_mut(id) else { return };
        c.generation += 1;
        c.loading = true;
        if focus.is_some() { c.focus = focus; }
        let (root, scope, generation, commit) = (c.root.clone(), c.scope, c.generation, c.commit.as_ref().map(|c| c.0.clone()));
        let mut selected: Vec<String> = c.files.iter().enumerate().filter(|(i, f)| !f.deferred && !c.folded.contains(i)).take(16).map(|(_, f)| f.path.clone()).collect();
        if let Some(path) = &c.focus { selected.retain(|p| p != path); selected.insert(0, path.clone()); }
        let base = self.base_branch();
        cx.spawn(async move |this, cx| {
            let files = cx.background_spawn(async move { match &commit {
                Some(hash) => crate::git::commit_diff_selected(&root, hash, &selected),
                None => crate::git::changes_diff_selected(&root, scope, base.as_deref(), &selected),
            } }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(c) = ws.changes_tab_mut(id) else { return };
                if c.generation != generation { return; }
                let folded_paths: HashSet<String> = c.folded.iter().filter_map(|i| c.files.get(*i).map(|f| f.path.clone())).collect();
                c.folded = files.iter().enumerate().filter(|(_, f)| f.deferred || folded_paths.contains(&f.path)).map(|(i, _)| i).collect();
                c.files = Arc::new(files);
                c.loading = false;
                c.rebuild_rows();
                if let Some(path) = c.focus.take() { if let Some(i) = c.files.iter().position(|f| f.path == path && !f.deferred) { c.folded.remove(&i); c.rebuild_rows(); } c.scroll_to_file(&path); }
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    /// Reloads open Changes views after the repository changed.
    pub(crate) fn reload_changes_tabs(&mut self, cx: &mut Context<Self>) {
        let ids: Vec<u64> = self.tabs.iter().filter(|t| matches!(t.kind, TabKind::Changes(_))).map(|t| t.id).collect();
        for id in ids { self.load_changes(id, None, cx); }
    }

    fn toggle_change_fold(&mut self, id: u64, file: usize, cx: &mut Context<Self>) {
        let deferred = self.changes_tab_mut(id).and_then(|c| c.files.get(file)).filter(|f| f.deferred).map(|f| (f.path.clone(), f.status == 'U'));
        if let Some((path, untracked)) = deferred { self.load_change_file(id, path, untracked, cx); return; }
        if let Some(c) = self.changes_tab_mut(id) {
            if !c.folded.remove(&file) { c.folded.insert(file); }
            c.rebuild_rows();
            if let Some(ix) = c.header_row(file) { c.scroll.scroll_to_item(ix, ScrollStrategy::Nearest); }
        }
        cx.notify();
    }

    /// Ticks a file off as seen (and folds it away, so the next one is under the eye) or takes the tick back.
    fn toggle_viewed(&mut self, id: u64, file: usize, cx: &mut Context<Self>) {
        let Some(c) = self.changes_tab_mut(id) else { return };
        let Some(f) = c.files.get(file) else { return };
        // A file that was never loaded can't have been looked at: the click loads it instead.
        if f.deferred { return self.toggle_change_fold(id, file, cx); }
        let (path, sig) = (f.path.clone(), (f.added, f.removed));
        if c.viewed.get(&path) == Some(&sig) { c.viewed.remove(&path); c.folded.remove(&file); }
        else { c.viewed.insert(path, sig); c.folded.insert(file); }
        c.rebuild_rows();
        if let Some(ix) = c.header_row(file) { c.scroll.scroll_to_item(ix, ScrollStrategy::Nearest); }
        cx.notify();
    }

    /// Stages, unstages or reverts one hunk of a file (the Changes view's own scope says which diff it is of).
    fn hunk_action(&mut self, root: PathBuf, scope: u8, path: String, heading: String, act: crate::git::HunkAct, cx: &mut Context<Self>) {
        self.run_git(root, move |r| crate::git::apply_hunk(r, scope, None, &path, &heading, act), cx);
    }

    fn load_change_file(&mut self, id: u64, path: String, untracked: bool, cx: &mut Context<Self>) {
        let Some(c) = self.changes_tab_mut(id) else { return };
        let (root, scope, generation, commit) = (c.root.clone(), c.scope, c.generation, c.commit.as_ref().map(|c| c.0.clone()));
        let base = self.base_branch();
        cx.spawn(async move |this, cx| {
            let p = path.clone();
            let file = cx.background_spawn(async move { match &commit {
                Some(hash) => crate::git::read_commit_file_diff(&root, hash, &p),
                None => crate::git::read_file_diff(&root, scope, base.as_deref(), &p, untracked),
            } }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(c) = ws.changes_tab_mut(id).filter(|c| c.generation == generation) else { return };
                let Some(i) = c.files.iter().position(|f| f.path == path) else { return };
                let Some(file) = file else { return };
                let mut budget = (8usize * 1024 * 1024).saturating_sub(crate::git::diff_text_bytes(&file));
                let files = Arc::make_mut(&mut c.files);
                files[i] = file;
                for (j, file) in files.iter_mut().enumerate().filter(|(j, _)| *j != i) {
                    let weight = crate::git::diff_text_bytes(file);
                    if weight > budget { file.lines.clear(); file.deferred = true; c.folded.insert(j); }
                    else { budget -= weight; }
                }
                c.folded.remove(&i);
                c.rebuild_rows();
                if let Some(row) = c.header_row(i) { c.scroll.scroll_to_item(row, ScrollStrategy::Nearest); }
                cx.notify();
            });
        }).detach();
    }

    fn fold_all_changes(&mut self, id: u64, fold: bool, cx: &mut Context<Self>) {
        if let Some(c) = self.changes_tab_mut(id) {
            c.folded = if fold { (0..c.files.len()).collect() } else { c.files.iter().enumerate().filter(|(_, f)| f.deferred).map(|(i, _)| i).collect() };
            c.rebuild_rows();
            c.scroll.scroll_to_item(0, ScrollStrategy::Top);
        }
        cx.notify();
    }

    /// One column or side by side, for every Changes view; remembered.
    fn set_diff_split(&mut self, split: bool, cx: &mut Context<Self>) {
        self.state.settings.diff_split = split;
        self.save_state();
        for t in &mut self.tabs {
            if let TabKind::Changes(c) = &mut t.kind { if c.split != split { c.split = split; c.rebuild_rows(); } }
        }
        cx.notify();
    }

    fn set_changes_scope(&mut self, id: u64, scope: u8, cx: &mut Context<Self>) {
        if let Some(c) = self.changes_tab_mut(id) { if c.scope == scope { return; } c.scope = scope; c.folded.clear(); c.files = Arc::new(vec![]); c.rebuild_rows(); }
        self.load_changes(id, None, cx);
    }

    pub(super) fn render_changes_view(&self, id: u64, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(c) = self.tabs.iter().find(|t| t.id == id).and_then(|t| match &t.kind { TabKind::Changes(c) => Some(&**c), _ => None }) else { return div().into_any_element() };
        let ui = self.ui_size();
        let mono = self.mono_font(cx);
        let row_h = (ui + 8.).round();
        let all_folded = !c.files.is_empty() && c.folded.len() == c.files.len();
        let (added, removed) = c.files.iter().fold((0, 0), |t, f| (t.0 + f.added, t.1 + f.removed));
        let viewed_n = c.files.iter().filter(|f| c.is_viewed(f)).count();
        let scope = c.scope;
        c.row_h.set(row_h);
        c.step_glide(window);

        // Which changes: a quiet text button with a menu, not a row of tabs.
        const SCOPES: [&str; 4] = ["All Changes", "Staged", "Uncommitted", "Committed"];
        let this_seg = cx.entity().downgrade();
        let scopes = gpui_component::button::Button::new("changes-scope").ghost().compact().dropdown_caret(true)
            .label(SCOPES[(scope as usize).min(3)]).text_size(px(ui - 0.5)).cursor_pointer()
            // The same size and shape as Expand All beside it.
            .h(px(26.)).px_2().rounded(px(6.)).text_color(p.text)
            .dropdown_menu(move |menu, _, _| SCOPES.iter().enumerate().fold(menu, |menu, (i, label)| {
                let this = this_seg.clone();
                menu.item(PopupMenuItem::new(*label).checked(i == scope as usize)
                    .on_click(move |_, _, cx| { let _ = this.update(cx, |ws, cx| ws.set_changes_scope(id, i as u8, cx)); }))
            }));
        let this_layout = cx.entity().downgrade();
        let layout = super::metrics::segmented("changes-layout", &["Unified", "Split"], c.split as usize, ui - 1., p, window, cx,
            move |i, _, cx| { let _ = this_layout.update(cx, |ws, cx| ws.set_diff_split(i == 1, cx)); });
        let toolbar = h_flex().flex_shrink_0().h(px(40.)).px_3().gap_2().border_b_1().border_color(p.border)
            .child(h_flex().id("fold-all").h(px(26.)).px_2().gap_1().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover)).text_size(px(ui - 0.5)).text_color(p.text)
                .child(Icon::new(if all_folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(13.)).text_color(p.icon))
                .child(if all_folded { "Expand All" } else { "Collapse All" })
                .on_click(cx.listener(move |ws, _, _, cx| ws.fold_all_changes(id, !all_folded, cx))))
            .map(|d| match &c.commit {
                Some((_, short, subject)) => d.child(h_flex().min_w_0().flex_1().gap_2().text_size(px(ui - 0.5))
                    .child(div().flex_shrink_0().font_family(mono.clone()).text_color(p.muted).child(short.clone()))
                    .child(div().min_w_0().truncate().text_color(p.text).child(subject.clone()))),
                None => d.child(scopes).child(div().flex_1()),
            })
            .child(layout)
            .child(div().text_size(px(ui - 1.)).text_color(if viewed_n > 0 && viewed_n == c.files.len() { p.success } else { p.faint }).child(super::view::ticker("changes-files", &if viewed_n > 0 { format!("{viewed_n} of {} viewed", c.files.len()) } else { format!("{} file{}", c.files.len(), if c.files.len() == 1 { "" } else { "s" }) })))
            .when(added > 0 && c.files.iter().all(|f| !f.deferred), |d| d.child(div().text_size(px(ui - 1.)).text_color(p.success).child(super::view::ticker("changes-added", &format!("+{added}")))))
            .when(removed > 0 && c.files.iter().all(|f| !f.deferred), |d| d.child(div().text_size(px(ui - 1.)).text_color(p.danger).child(super::view::ticker("changes-removed", &format!("-{removed}")))))
            .child(div().id("changes-reload").size(px(24.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover)).tip("Refresh")
                .child(Icon::new(IconName::RefreshCw).size(px(13.)).text_color(p.icon))
                .on_click(cx.listener(move |ws, _, _, cx| ws.load_changes(id, None, cx))));

        if c.files.is_empty() {
            let msg = if c.loading { "Loading changes…" } else if c.commit.is_some() { "This commit changed no files here" } else if scope == 1 { "Nothing staged" } else if scope == 3 { "No commits that aren't in the base branch yet" } else { "No changes" };
            return v_flex().flex_1().min_h_0().child(toolbar)
                .child(div().flex_1().flex().items_center().justify_center().text_size(px(ui)).text_color(p.faint)
                    .child(if c.loading { super::view::shimmer("changes-loading", msg, p.muted) } else { div().child(msg).into_any_element() })).into_any_element();
        }

        let (files, rows, folded) = (c.files.clone(), c.rows.clone(), c.folded.clone());
        let viewed: HashSet<usize> = c.files.iter().enumerate().filter(|(_, f)| c.is_viewed(f)).map(|(i, _)| i).collect();
        // What the header's actions act on: the working tree's scope, or the commit shown.
        let acts = (scope, c.commit.as_ref().map(|x| x.0.clone()));
        let root = c.root.clone();
        let this = cx.entity().downgrade();
        let pal = p.clone();
        let list = uniform_list(("changes-list", id as usize), rows.len(), move |range, _, _| {
            let p = &pal;
            range.map(|ix| {
                let (fi, li, ri) = rows[ix];
                let f = &files[fi];
                let is_folded = folded.contains(&fi);
                // Files run the full width: a header bar across the view, then its lines, then a gap.
                let slot = || div().h(px(row_h)).w_full();
                let line = || div().id(("chrow", ix)).size_full().flex().items_center().whitespace_nowrap().overflow_hidden().bg(p.card);
                let num = |n: Option<u32>| div().w(px(44.)).flex_shrink_0().pr_2().text_right().text_size(px(ui - 1.5)).text_color(p.faint).child(n.map(|n| n.to_string()).unwrap_or_default());
                let mark = |m: &'static str, c: Hsla| div().w(px(16.)).flex_shrink_0().text_color(c).child(m);
                let text = |t: &str| div().flex_1().min_w_0().overflow_hidden().font_family(mono.clone()).text_size(px(ui - 0.5)).child(t.replace('\t', "    "));
                let add_bg = p.success.opacity(if p.dark { 0.16 } else { 0.11 });
                let del_bg = p.danger.opacity(if p.dark { 0.16 } else { 0.10 });
                match li {
                    TOP => slot().h(px(row_h)).into_any_element(),
                    HEADER => slot().child(file_header(f, fi, is_folded, viewed.contains(&fi), ix, row_h, ui, p, this.clone(), id, &root, &acts)).into_any_element(),
                    FOOTER => slot().when(!is_folded, |d| d.border_t_1().border_color(p.border)).into_any_element(),
                    // A picture: every row draws all of it, shifted up by its own band, so together they show it whole.
                    BINARY if ri != BINARY => {
                        let (file, t) = (root.join(&f.path), this.clone());
                        let pic = file.clone();
                        slot().id(("chpic", ix)).relative().overflow_hidden().bg(p.card).cursor_pointer()
                            .child(div().absolute().left_0().right_0().top(px(-(ri as f32) * row_h)).h(px(PICTURE_ROWS as f32 * row_h)).p_2()
                                .child(img(pic).size_full().object_fit(ObjectFit::Contain)))
                            .on_click(move |_, w, cx| { let file = file.clone(); let _ = t.update(cx, |ws, cx| ws.open_local_preview(file, w, cx)); })
                            .into_any_element()
                    }
                    BINARY => {
                        let (file, t) = (root.join(&f.path), this.clone());
                        // Anything the app can show another way (PDF, a design file, a thumbnail) opens from here.
                        let can = f.status != 'D' && acts.1.is_none() && file.is_file();
                        let row = line().pl(px(40.)).gap_1p5().text_size(px(ui - 1.)).text_color(p.faint).child("Binary file not shown")
                            .when(can, |d| d.cursor_pointer().child(div().text_color(p.accent).child("· Preview"))
                                .on_click(move |_, w, cx| { let file = file.clone(); let _ = t.update(cx, |ws, cx| ws.open_local_preview(file, w, cx)); }));
                        slot().child(row).into_any_element()
                    }
                    _ if ri == NONE => {
                        // One column.
                        let row = match &f.lines[li as usize] {
                            DiffLine::Hunk(h) => hunk_row(line(), h, f, ix, 104., ui, p, &mono, &this, &root, &acts),
                            DiffLine::Context(o, n, t) => line().text_color(p.text).child(num(Some(*o))).child(num(Some(*n))).child(mark(" ", p.faint)).child(text(t)),
                            DiffLine::Add(n, t) => line().bg(add_bg).text_color(p.text).child(num(None)).child(num(Some(*n))).child(mark("+", p.success)).child(text(t)),
                            DiffLine::Del(o, t) => line().bg(del_bg).text_color(p.text).child(num(Some(*o))).child(num(None)).child(mark("-", p.danger)).child(text(t)),
                            DiffLine::More(n) => line().pl(px(104.)).text_size(px(ui - 1.)).text_color(p.faint).child(format!("… {n} more line{} not shown", if *n == 1 { "" } else { "s" })),
                        };
                        slot().child(row).into_any_element()
                    }
                    _ => {
                        // Side by side: old on the left, new on the right; headings and "more" notes span both.
                        let half = || div().flex_1().min_w_0().h_full().flex().items_center().overflow_hidden();
                        let side = |l: u32, left: bool| {
                            if l == NONE { return half().bg(p.hover); }
                            match &f.lines[l as usize] {
                                DiffLine::Context(o, n, t) => half().text_color(p.text).child(num(Some(if left { *o } else { *n }))).child(mark(" ", p.faint)).child(text(t)),
                                DiffLine::Add(n, t) => half().bg(add_bg).text_color(p.text).child(num(Some(*n))).child(mark("+", p.success)).child(text(t)),
                                DiffLine::Del(o, t) => half().bg(del_bg).text_color(p.text).child(num(Some(*o))).child(mark("-", p.danger)).child(text(t)),
                                _ => half(),
                            }
                        };
                        let row = match (li == ri).then(|| &f.lines[li as usize]) {
                            Some(DiffLine::Hunk(h)) => hunk_row(line(), h, f, ix, 60., ui, p, &mono, &this, &root, &acts),
                            Some(DiffLine::More(n)) => line().pl(px(60.)).text_size(px(ui - 1.)).text_color(p.faint).child(format!("… {n} more line{} not shown", if *n == 1 { "" } else { "s" })),
                            _ => line().child(side(li, true)).child(div().w(px(1.)).h_full().flex_shrink_0().bg(p.border)).child(side(ri, false)),
                        };
                        slot().child(row).into_any_element()
                    }
                }
            }).collect()
        }).track_scroll(&c.scroll).flex_1().min_h_0();
        // The header of the file at the top stays pinned while its lines scroll under it (not while its card's
        // end goes by).
        let offset = -f32::from(c.scroll.0.borrow().base_handle.offset().y);
        let top = (offset / row_h).floor().max(0.) as usize;
        let pinned = (offset > 0.5).then(|| c.rows.get(top).copied()).flatten()
            .filter(|r| r.1 != FOOTER && r.1 != TOP && (r.1 != HEADER || offset % row_h > 0.5))
            .and_then(|r| c.files.get(r.0).map(|f| div().absolute().top_0().left_0().right_0().h(px(row_h))
                .child(file_header(f, r.0, c.folded.contains(&r.0), c.is_viewed(f), usize::MAX - r.0, row_h, ui, p, cx.entity().downgrade(), id, &c.root, &(c.scope, c.commit.as_ref().map(|x| x.0.clone())))
                    .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.3 } else { 0.06 }), offset: point(px(0.), px(2.)), blur_radius: px(4.), spread_radius: px(0.), inset: false }]))));
        v_flex().flex_1().min_h_0().child(toolbar)
            // Room under the list for the card's rounded corners: rows stop before them.
            .child(div().relative().flex_1().min_h_0().flex().flex_col().mb(px(10.)).child(list).children(pinned))
            .into_any_element()
    }
}

/// A file's heading in the Changes view: fold chevron, status, path, line counts and an Open button on hover.
/// `acts`: the view's scope (0 all, 1 staged, 2 not staged, 3 committed) and the commit shown, for the
/// hover actions: stage or unstage and discard for working changes, restore from before for a commit's.
#[allow(clippy::too_many_arguments)]
fn file_header(f: &FileDiff, fi: usize, is_folded: bool, viewed: bool, ix: usize, row_h: f32, ui: f32, p: &Palette, this: WeakEntity<Workspace>, tab: u64, root: &Path, acts: &(u8, Option<String>)) -> Stateful<Div> {
    let (dir, name) = match f.path.rsplit_once('/') { Some((d, n)) => (format!("{d}/"), n.to_string()), None => (String::new(), f.path.clone()) };
    let color = match f.status { 'A' | 'U' => p.success, 'D' => p.danger, _ => p.warning };
    let (t1, t2, t3, open_path) = (this.clone(), this.clone(), this.clone(), root.join(&f.path));
    // A file with a preview (picture, PDF, Markdown, HTML…) can be opened as one; a commit's file may not be there now.
    let previewable = f.status != 'D' && acts.1.is_none() && (preview::is_binary_name(Path::new(&f.path)) || has_rich_view(&name).is_some());
    let (t_preview, preview_path) = (this.clone(), root.join(&f.path));
    let act = |id: (&'static str, usize), icon: IconName, tip: String| div().id(id).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).tip(tip)
        .child(Icon::new(icon).size(px(12.)).text_color(p.icon));
    let (scope, commit) = acts.clone();
    let (r, file, label) = (root.to_path_buf(), root.join(&f.path), format!("\"{name}\""));
    let actions: Vec<AnyElement> = match commit {
        // A commit's file: take back what that commit changed in it, keeping everything else.
        Some(hash) => vec![act(("chrestore", ix), IconName::RotateCcw, "Undo this commit's change to the file".into()).on_click({ let (t, r, file, label) = (this.clone(), r.clone(), file.clone(), label.clone()); move |_, w, cx| {
            cx.stop_propagation();
            let (r, file, hash) = (r.clone(), file.clone(), hash.clone());
            let _ = t.update(cx, |ws, cx| dialogs::confirm_here(ws, format!("Undo this commit's change to {label}?"), "Only what this commit changed in the file is taken back, in your working tree. Later changes and your edits stay; nothing is committed.".into(), "Undo", move |ws, _, cx| { let (r, f, h) = (r.clone(), file.clone(), hash.clone()); ws.run_git(r, move |root| crate::git::undo_in_file(root, &h, &f), cx) }, w, cx));
        } }).into_any_element()],
        None if scope == 3 => vec![],
        None => vec![
            if scope == 1 { act(("chunstage", ix), IconName::Minus, "Unstage".into()).on_click({ let (t, r, file) = (this.clone(), r.clone(), file.clone()); move |_, _, cx| { cx.stop_propagation(); let (r, f) = (r.clone(), file.clone()); let _ = t.update(cx, |ws, cx| ws.git_unstage_files(r, vec![f], cx)); } }).into_any_element() }
            else { act(("chstage", ix), IconName::Plus, "Stage".into()).on_click({ let (t, r, file) = (this.clone(), r.clone(), file.clone()); move |_, _, cx| { cx.stop_propagation(); let (r, f) = (r.clone(), file.clone()); let _ = t.update(cx, |ws, cx| ws.git_stage_files(r, vec![f], cx)); } }).into_any_element() },
            act(("chdiscard", ix), IconName::RotateCcw, "Discard changes".into()).on_click({ let (t, r, file, label) = (this.clone(), r.clone(), file.clone(), label.clone()); move |_, w, cx| { cx.stop_propagation(); let (r, f, l) = (r.clone(), file.clone(), label.clone()); let _ = t.update(cx, |ws, cx| ws.git_discard_files(r, vec![f], l, w, cx)); } }).into_any_element(),
        ],
    };
    div().id(("chhead", ix)).relative().h(px(row_h)).w_full().flex().items_center().whitespace_nowrap().overflow_hidden()
        // A full-width bar, no rounding: the file's lines follow straight under it.
        .group("chhead").px_3().gap_2().bg(p.window_solid).border_b_1().border_color(p.border)
        // The toolbar's line already sits above the first header and the pinned one.
        // Opaque on hover too: the header also floats over the lines as the sticky one.
        .when(fi > 0 && ix != usize::MAX - fi, |d| d.border_t_1()).cursor_pointer().hover(|d| d.bg(p.row_solid))
        .child(Icon::new(if is_folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)).text_color(p.faint))
        // The reader's tick: a file ticked off folds away and counts in the toolbar. A file not loaded yet shows none.
        .when(!f.deferred, |d| d.child(div().id(("chview", ix)).size(px(14.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(4.)).cursor_pointer()
            .border_1().border_color(if viewed { p.success } else { p.border_strong }).when(viewed, |d| d.bg(p.success.opacity(0.18))).hover(|d| d.bg(p.control_hover))
            .tip(if viewed { "Seen: click to look at it again" } else { "Mark as seen" })
            .when(viewed, |d| d.child(Icon::new(IconName::Check).size(px(10.)).text_color(p.success)))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, _, cx| { cx.stop_propagation(); let _ = t3.update(cx, |ws, cx| ws.toggle_viewed(tab, fi, cx)); })))
        .child(div().w(px(10.)).text_size(px(ui - 1.5)).font_weight(FontWeight::SEMIBOLD).text_color(color).child(f.status.to_string()))
        .child(icons::file_icon_el(&name, false, false, 14., p.icon))
        .child(h_flex().min_w_0().flex_shrink(1.).overflow_hidden().text_size(px(ui))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(if viewed { p.faint } else { p.text }).child(name))
            .child(div().ml_1p5().text_color(p.faint).truncate().child(dir)))
        .child(div().flex_1())
        .when(f.deferred, |d| d.child(div().text_size(px(ui - 1.)).text_color(p.faint).child("Load diff")))
        .when(f.added > 0, |d| d.child(div().text_size(px(ui - 1.)).text_color(p.success).child(format!("+{}", f.added))))
        .when(f.removed > 0, |d| d.child(div().text_size(px(ui - 1.)).text_color(p.danger).child(format!("-{}", f.removed))))
        // Hover actions overlay the row's end (over the counts), fading in from the left; they take no width.
        .child(h_flex().absolute().top_0().bottom_0().right(px(8.)).pl(px(28.)).gap_0p5().items_center()
            .bg(linear_gradient(90., linear_color_stop(p.row_solid.opacity(0.), 0.), linear_color_stop(p.row_solid, 0.35)))
            .opacity(0.).group_hover("chhead", |s| s.opacity(1.))
            .children(actions)
            .when(previewable, |d| d.child(act(("chpreview", ix), IconName::Eye, "Preview".into())
                .on_click(move |_, w, cx| { cx.stop_propagation(); let path = preview_path.clone(); let _ = t_preview.update(cx, |ws, cx| ws.open_local_preview(path, w, cx)); })))
            .when(f.status != 'D', |d| d.child(div().id(("chopen", ix)).size(px(22.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).tip("Open file")
                .child(Icon::new(IconName::FilePen).size(px(12.)).text_color(p.icon))
                .on_click(move |_, w, cx| { cx.stop_propagation(); let path = open_path.clone(); let _ = t2.update(cx, |ws, cx| ws.open_local_file(path, w, cx)); }))))
        .on_click(move |_, _, cx| { let _ = t1.update(cx, |ws, cx| ws.toggle_change_fold(tab, fi, cx)); })
}

/// "Lines 12–20" and the function or section git names after the numbers, from an `@@ -a,b +c,d @@ context`
/// line: the numbers of the file as it is now.
fn hunk_label(h: &str) -> (String, String) {
    let mut parts = h.splitn(4, ' ');
    let (_, _, new, rest) = (parts.next(), parts.next(), parts.next(), parts.next());
    let Some(new) = new.and_then(|n| n.strip_prefix('+')) else { return (h.to_string(), String::new()) };
    let mut n = new.split(',');
    let Some(start) = n.next().and_then(|n| n.parse::<u32>().ok()) else { return (h.to_string(), String::new()) };
    let count = n.next().and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
    let label = if count <= 1 { format!("Line {start}") } else { format!("Lines {start}\u{2013}{}", start + count - 1) };
    (label, rest.unwrap_or("").trim_start_matches("@@").trim().to_string())
}

/// A hunk's heading row: where in the file it is and what it sits in, with stage / unstage / revert for just
/// this hunk on hover (working changes of a modified file only). `pad` lines it up with the number columns.
#[allow(clippy::too_many_arguments)]
fn hunk_row(row: Stateful<Div>, h: &str, f: &FileDiff, ix: usize, pad: f32, ui: f32, p: &Palette, mono: &SharedString, this: &WeakEntity<Workspace>, root: &Path, acts: &(u8, Option<String>)) -> Stateful<Div> {
    let (label, context) = hunk_label(h);
    let (scope, commit) = acts;
    // The tint over the card, as one solid colour, so the hover actions can fade into it.
    let bar = p.card.blend(hsla(215. / 360., 0.45, 0.55, if p.dark { 0.16 } else { 0.10 }));
    let row = row.relative().group("chunk").bg(bar).text_color(p.muted)
        .child(div().w(px(pad)).flex_shrink_0())
        .child(div().flex_shrink_0().text_size(px(ui - 1.)).child(label))
        .child(div().min_w_0().flex_1().ml_2().truncate().font_family(mono.clone()).text_size(px(ui - 1.5)).text_color(p.faint).child(context));
    if commit.is_some() || *scope == 3 || f.status != 'M' || f.binary { return row; }
    let (scope, path, heading) = (*scope, f.path.clone(), h.to_string());
    let go = |id: &'static str, icon: IconName, tip: &'static str, act: crate::git::HunkAct, ask: Option<&'static str>| {
        let (this, root, path, heading) = (this.clone(), root.to_path_buf(), path.clone(), heading.clone());
        super::view::hover_action((id, ix), icon, tip, p, move |_, w, cx| {
            cx.stop_propagation();
            let (root, path, heading) = (root.clone(), path.clone(), heading.clone());
            let _ = this.update(cx, |ws, cx| match ask {
                None => ws.hunk_action(root, scope, path, heading, act, cx),
                Some(button) => {
                    let name = path.rsplit('/').next().unwrap_or(&path).to_string();
                    dialogs::confirm_here(ws, format!("Revert this change in \"{name}\"?"), "The lines of this one change go back to how they were; the rest of the file stays. This can't be undone.".into(), button,
                        move |ws, _, cx| ws.hunk_action(root.clone(), scope, path.clone(), heading.clone(), act, cx), w, cx);
                }
            });
        })
    };
    use crate::git::HunkAct;
    let mut actions = vec![];
    match scope {
        1 => actions.push(go("chunk-unstage", IconName::Minus, "Unstage this change", HunkAct::Unstage, None).into_any_element()),
        2 => { actions.push(go("chunk-stage", IconName::Plus, "Stage this change", HunkAct::Stage, None).into_any_element()); actions.push(go("chunk-revert", IconName::RotateCcw, "Revert this change", HunkAct::Revert, Some("Revert")).into_any_element()); }
        _ => actions.push(go("chunk-revert", IconName::RotateCcw, "Revert this change", HunkAct::Revert, Some("Revert")).into_any_element()),
    }
    row.child(h_flex().absolute().top_0().bottom_0().right(px(8.)).pl(px(28.)).gap_0p5().items_center()
        .bg(linear_gradient(90., linear_color_stop(bar.opacity(0.), 0.), linear_color_stop(bar, 0.35)))
        .opacity(0.).group_hover("chunk", |s| s.opacity(1.)).children(actions))
}

#[cfg(test)]
mod tests {
    use super::hunk_label;

    #[test]
    fn hunk_headings_read_as_lines_and_context() {
        assert_eq!(hunk_label("@@ -10,6 +10,9 @@ fn main() {"), ("Lines 10\u{2013}18".into(), "fn main() {".into()));
        assert_eq!(hunk_label("@@ -0,0 +1,50 @@"), ("Lines 1\u{2013}50".into(), String::new()));
        assert_eq!(hunk_label("@@ -5 +5 @@"), ("Line 5".into(), String::new()));
        assert_eq!(hunk_label("@@ -7,3 +6,0 @@ x"), ("Line 6".into(), "x".into()));
        assert_eq!(hunk_label("@@"), ("@@".into(), String::new()));
    }
}
