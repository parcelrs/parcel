//! A cached, lightweight Changes outline. GPUI only constructs the visible rows.
use super::*;
use super::theme::Palette;
use super::view::{Guides, Tipped as _, change_row, line_counts};
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex, menu::{ContextMenuExt as _, PopupMenuItem}};
use gpui_kit_assets::IconName;
use std::collections::BTreeMap;
use std::rc::Rc;

const ROW_HEIGHT: f32 = 28.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Section { Staged, Unstaged, Committed }
impl Section {
    fn key(self) -> &'static str { match self { Self::Staged => "staged", Self::Unstaged => "unstaged", Self::Committed => "committed" } }
}
#[derive(Clone, Copy, Debug)]
enum Source { Working(usize), Commit(usize, usize) }
struct File<'a> { change: &'a Change, source: Source, stats: Option<(u32, u32)> }
enum Row {
    Heading(Section, usize),
    Directory { key: String, name: String, total: (u32, u32), folded: bool, guides: Guides, indent: usize },
    File { source: Source, section: Section, stats: Option<(u32, u32)>, guides: Guides, indent: usize },
    Commit(usize),
}
#[derive(Default)]
struct Directory { name: String, path: String, dirs: BTreeMap<String, usize>, files: Vec<usize>, total: (u32, u32) }

/// Each file contributes to its ancestors once. No folder rescans the file set.
fn append_files(out: &mut Vec<Row>, files: &[File<'_>], section: Section, scope: &str, tree: bool, folded: &HashSet<String>, indent: usize) {
    if !tree {
        out.extend(files.iter().map(|f| Row::File { source: f.source, section, stats: f.stats, guides: Guides::default(), indent }));
        return;
    }
    let totals_known = files.iter().all(|f| f.stats.is_some());
    let mut dirs = vec![Directory::default()];
    for (i, file) in files.iter().enumerate() {
        let mut parent = 0;
        let mut parts = file.change.path.split('/').peekable();
        while let Some(part) = parts.next() {
            if parts.peek().is_none() { break; }
            let child = if let Some(id) = dirs[parent].dirs.get(part) { *id } else {
                let id = dirs.len();
                let path = if dirs[parent].path.is_empty() { part.to_string() } else { format!("{}/{part}", dirs[parent].path) };
                dirs.push(Directory { name: part.to_string(), path, ..Default::default() });
                dirs[parent].dirs.insert(part.to_string(), id);
                id
            };
            parent = child;
            if let Some((added, removed)) = file.stats {
                dirs[parent].total.0 = dirs[parent].total.0.saturating_add(added);
                dirs[parent].total.1 = dirs[parent].total.1.saturating_add(removed);
            }
        }
        dirs[parent].files.push(i);
    }
    for dir in &mut dirs { dir.files.sort_by(|a, b| files[*a].change.path.cmp(&files[*b].change.path)); }
    enum Entry { Dir(usize), File(usize) }
    fn children(id: usize, dirs: &[Directory]) -> Vec<Entry> {
        dirs[id].dirs.values().copied().map(Entry::Dir).chain(dirs[id].files.iter().copied().map(Entry::File)).collect()
    }
    let root = children(0, &dirs);
    let n = root.len();
    let mut stack: Vec<_> = root.into_iter().enumerate().rev().map(|(i, e)| (e, 0, i + 1 == n, Vec::new())).collect();
    while let Some((entry, depth, last, continues)) = stack.pop() {
        let guides = Guides { depth, last, continues: continues.clone() };
        match entry {
            Entry::File(i) => {
                let file = &files[i];
                out.push(Row::File { source: file.source, section, stats: file.stats, guides, indent });
            }
            Entry::Dir(id) => {
                let dir = &dirs[id];
                let key = format!("{scope}:{}", dir.path);
                let closed = folded.contains(&key);
                out.push(Row::Directory { key, name: dir.name.clone(), total: if totals_known { dir.total } else { (0, 0) }, folded: closed, guides, indent });
                if !closed {
                    let next = children(id, &dirs);
                    let n = next.len();
                    let mut ancestry = continues;
                    ancestry.push(!last);
                    stack.extend(next.into_iter().enumerate().rev().map(|(i, e)| (e, depth + 1, i + 1 == n, ancestry.clone())));
                }
            }
        }
    }
}

#[derive(PartialEq, Eq)]
struct Key {
    root: PathBuf, changes: (usize, usize), commits: (usize, usize), tree: bool,
    folders: HashSet<String>, sections: std::collections::BTreeSet<String>,
}
pub(super) struct Cache { key: Key, rows: Rc<Vec<Row>> }

impl Workspace {
    pub(super) fn render_changes_virtual(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let root = self.current().map(|p| p.root.clone()).unwrap_or_default();
        let key = Key { root: root.clone(), changes: (self.changes.as_ptr() as usize, self.changes.len()),
            commits: (self.committed.as_ptr() as usize, self.committed.len()), tree: self.state.changes_tree,
            folders: self.changes_folded.clone(), sections: self.state.folded_sections.clone() };
        let rows = {
            let mut cache = self.changes_outline.borrow_mut();
            if cache.as_ref().is_none_or(|c| c.key != key) {
                let mut rows = vec![];
                for section in [Section::Staged, Section::Unstaged] {
                    let files: Vec<_> = self.changes.iter().enumerate().filter(|(_, c)| match section {
                        Section::Staged => c.staged,
                        _ => c.unstaged || c.status == 'U' || c.conflicted || !c.staged,
                    }).map(|(i, c)| File { change: c, source: Source::Working(i), stats: (if section == Section::Staged { &self.line_stats.1 } else { &self.line_stats.0 }).get(&c.path).copied() }).collect();
                    if files.is_empty() { continue; }
                    rows.push(Row::Heading(section, files.len()));
                    if !self.state.folded_sections.contains(section.key()) {
                        append_files(&mut rows, &files, section, section.key(), self.state.changes_tree, &self.changes_folded, 0);
                    }
                }
                if !self.committed.is_empty() {
                    rows.push(Row::Heading(Section::Committed, self.committed.len()));
                    if !self.state.folded_sections.contains("committed") {
                        for (ci, commit) in self.committed.iter().enumerate() {
                            rows.push(Row::Commit(ci));
                            if self.state.folded_sections.contains(&format!("open:{}", commit.hash)) {
                                let files: Vec<_> = commit.files.iter().enumerate().map(|(fi, (c, stats))| File { change: c, source: Source::Commit(ci, fi), stats: Some(*stats) }).collect();
                                append_files(&mut rows, &files, Section::Committed, &format!("committed-{}", commit.hash), self.state.changes_tree, &self.changes_folded, 1);
                            }
                        }
                    }
                }
                *cache = Some(Cache { key, rows: Rc::new(rows) });
            }
            cache.as_ref().unwrap().rows.clone()
        };
        // Scrolling moves the rows under a card, so it closes; the next resting pointer opens one again.
        let mut body = v_flex().size_full().min_h_0().on_scroll_wheel(cx.listener(|ws, _: &gpui::ScrollWheelEvent, _, cx| ws.clear_file_hover(cx)))
            .child(div().flex_shrink_0().px_1p5().child(self.render_git_toolbar(p, cx)));
        if rows.is_empty() {
            body = body.child(div().p_3().text_size(px(self.right_ui())).text_color(p.faint).child("No uncommitted changes"));
        } else {
            body = body.child(uniform_list("change-rows", rows.len(), cx.processor(move |ws: &mut Workspace, range: std::ops::Range<usize>, _, cx| {
                let p = Palette::new(cx.theme());
                range.filter_map(|i| rows.get(i).map(|row| ws.change_outline_row(i, row, &root, &p, cx))).collect::<Vec<_>>()
            })).flex_1().min_h_0().px_1p5());
        }
        body.into_any_element()
    }

    fn change_outline_row(&self, index: usize, row: &Row, root: &Path, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.right_ui();
        let content = match row {
            Row::Heading(section, count) => self.change_heading(*section, *count, root, p, cx),
            Row::Directory { key, name, total, folded, guides, indent } => {
                let key = key.clone();
                h_flex().relative().h(px(ROW_HEIGHT)).ml(px(*indent as f32 * 14.)).pl(px(8. + guides.depth as f32 * 14.)).pr_2().gap_1p5().items_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.row_hover))
                    .children(guides.render(p))
                    .child(Icon::new(if *folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(11.)).text_color(p.faint))
                    .child(Icon::new(if *folded { IconName::Folder } else { IconName::FolderOpen }).size(px(14.)).text_color(p.icon))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).child(name.clone()))
                    .child(line_counts(*total, ui, p))
                    .id(SharedString::from(format!("chdir-{key}")))
                    .on_click(cx.listener(move |ws, _, _, cx| { if !ws.changes_folded.remove(&key) { ws.changes_folded.insert(key.clone()); } cx.notify(); })).into_any_element()
            }
            Row::File { source, section, stats, guides, indent } => {
                let change = match source {
                    Source::Working(i) => self.changes.get(*i),
                    Source::Commit(ci, fi) => self.committed.get(*ci).and_then(|c| c.files.get(*fi)).map(|(c, _)| c),
                };
                let Some(change) = change else { return div().h(px(ROW_HEIGHT)).into_any_element() };
                let path = root.join(&change.path);
                let hidden = self.hidden_counts.get(&path).copied().unwrap_or(0);
                let commit = match source { Source::Commit(ci, _) => self.committed.get(*ci).map(|c| c.hash.as_str()), _ => None };
                let spin = self.opening_in_changes(commit).as_deref() == Some(change.path.as_str());
                // A committed file's card shows what that commit recorded; a working file's, what is on disk now.
                let key = match commit { Some(hash) => format!("{}|{hash}|{}", section.key(), change.path), None => format!("{}|{}", section.key(), change.path) };
                let target = match commit {
                    _ if change.status == 'D' => preview::Target::Gone { path: change.path.clone(), note: if commit.is_some() { "Removed in this commit" } else { "Deleted in the working tree" } },
                    Some(hash) => preview::Target::Blob { root: root.to_path_buf(), hash: hash.to_string(), path: change.path.clone() },
                    None => preview::Target::File(path.clone()),
                };
                let row = div().id(("ch-hover", index)).relative().pl(px(*indent as f32 * 14.)).child(self.departing_row(&path,
                    change_row(change, root, &self.picked, self.can_upload(), section.key(), ui, guides, hidden, *stats, spin, p, cx).into_any_element()));
                self.hover_wire(row, key, target, cx).into_any_element()
            }
            Row::Commit(i) => {
                let Some(commit) = self.committed.get(*i) else { return div().h(px(ROW_HEIGHT)).into_any_element() };
                let key = format!("open:{}", commit.hash);
                let open = self.state.folded_sections.contains(&key);
                let this = cx.entity().downgrade();
                let ci = *i;
                let root = root.to_path_buf();
                h_flex().id(SharedString::from(format!("commit-row-{}", commit.hash))).h(px(ROW_HEIGHT)).pl(px(22.)).pr_2().gap_1p5().items_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.row_hover))
                    .tip(format!("{} · {}", &commit.hash[..7.min(commit.hash.len())], commit.subject))
                    .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(11.)).text_color(p.faint))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).child(commit.subject.clone()))
                    .child(line_counts((commit.added, commit.removed), ui, p))
                    .on_click(cx.listener(move |ws, _, _, cx| { if !ws.state.folded_sections.remove(&key) { ws.state.folded_sections.insert(key.clone()); } ws.save_state(); cx.notify(); }))
                    .context_menu(move |menu, _, cx| {
                        let Some(entity) = this.upgrade() else { return menu };
                        let ws = entity.read(cx);
                        // Paths are collected only when this menu opens, never while drawing a commit.
                        let files: Vec<_> = ws.committed.get(ci).into_iter().flat_map(|c| &c.files).filter(|(c, _)| c.status != 'D').map(|(c, _)| root.join(&c.path)).collect();
                        let conns = ws.current().map(|p| p.connections.clone()).unwrap_or_default();
                        if conns.is_empty() || files.is_empty() { return menu.item(PopupMenuItem::new("No files or servers to upload").disabled(true)); }
                        let mut menu = menu;
                        for conn in conns {
                            let (this, files) = (this.clone(), files.clone());
                            menu = menu.item(PopupMenuItem::new(format!("Upload {} files to {}", files.len(), conn.name)).icon(Icon::new(IconName::Upload))
                                .on_click(move |_, w, cx| { let (c, f) = (conn.clone(), files.clone()); let _ = this.update(cx, |ws, cx| ws.upload_to_conn(c, f, w, cx)); }));
                        }
                        menu
                    }).into_any_element()
            }
        };
        div().id(("change-outline-row", index)).h(px(ROW_HEIGHT)).w_full().child(content).into_any_element()
    }

    fn change_heading(&self, section: Section, count: usize, root: &Path, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let key = section.key();
        let folded = self.state.folded_sections.contains(key);
        let title = match section { Section::Staged => "Staged", Section::Unstaged => "Uncommitted", Section::Committed => "Committed" };
        let group: SharedString = format!("{key}-section").into();
        let mut heading = h_flex().id(SharedString::from(format!("section-{key}"))).group(group.clone()).relative().h(px(ROW_HEIGHT)).px_2().items_center().gap_1().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.row_hover))
            .child(Icon::new(if folded { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(11.)).text_color(p.faint))
            .child(div().flex_1().text_size(px((self.right_ui() - 1.5).max(10.))).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(format!("{title} ({count})")))
            .on_click(cx.listener(move |ws, _, _, cx| { if !ws.state.folded_sections.remove(key) { ws.state.folded_sections.insert(key.to_string()); } ws.save_state(); cx.notify(); }));
        let mut actions = h_flex().absolute().right_0().top_0().bottom_0().items_center().gap_0p5().pl(px(18.)).pr_2().opacity(0.).group_hover(group, |d| d.opacity(1.));
        match section {
            Section::Staged => {
                let root = root.to_path_buf();
                actions = actions.child(super::view::hover_action("unstage-all-section", IconName::Minus, "Unstage all", p,
                    cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); let paths = ws.changes.iter().filter(|c| c.staged).map(|c| root.join(&c.path)).collect(); ws.git_unstage_files(root.clone(), paths, cx); })));
            }
            Section::Unstaged => {
                let (r1, r2, r3) = (root.to_path_buf(), root.to_path_buf(), root.to_path_buf());
                if !self.hidden_counts.is_empty() {
                    actions = actions.child(super::view::hover_action("clean-hidden-section", IconName::Eraser, "Clean hidden characters", p,
                        cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); let files = ws.hidden_counts.keys().cloned().collect(); ws.clean_hidden(r3.clone(), files, cx); })));
                }
                actions = actions
                    .child(super::view::hover_action("discard-all-section", IconName::RotateCcw, "Discard all changes", p,
                        cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); let paths = unstaged_paths(ws, &r1); ws.git_discard_files(r1.clone(), paths, format!("all {count} files"), w, cx); })))
                    .child(super::view::hover_action("stage-all-section", IconName::Plus, "Stage all", p,
                        cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); let paths = unstaged_paths(ws, &r2); ws.git_stage_files(r2.clone(), paths, cx); })));
            }
            Section::Committed => {
                let counts = self.committed.iter().fold((0u32, 0u32), |a, c| (a.0.saturating_add(c.added), a.1.saturating_add(c.removed)));
                heading = heading.child(line_counts(counts, self.right_ui(), p));
            }
        }
        if section == Section::Committed { heading.into_any_element() } else { heading.child(actions).into_any_element() }
    }
}

fn unstaged_paths(ws: &Workspace, root: &Path) -> Vec<PathBuf> {
    ws.changes.iter().filter(|c| c.unstaged || c.status == 'U' || c.conflicted || !c.staged).map(|c| root.join(&c.path)).collect()
}

#[cfg(test)]
mod tests {
    use super::{append_files, Change, File, HashSet, Row, Section, Source};
    #[test]
    fn fifty_thousand_changes_keep_every_file_and_compute_folder_totals_once() {
        let changes: Vec<_> = (0..50_000).map(|i| Change { path: format!("dir{:03}/file{i:05}.txt", i / 1000), status: 'U', staged: false, unstaged: true, conflicted: false }).collect();
        let files: Vec<_> = changes.iter().enumerate().map(|(i, c)| File { change: c, source: Source::Working(i), stats: Some((2, 1)) }).collect();
        let start = std::time::Instant::now();
        let mut rows = vec![];
        append_files(&mut rows, &files, Section::Unstaged, "unstaged", true, &HashSet::new(), 0);
        eprintln!("50,000-file outline built in {:?}", start.elapsed());
        assert_eq!(rows.len(), 50_050);
        assert_eq!(rows.iter().filter(|r| matches!(r, Row::File { .. })).count(), 50_000);
        assert_eq!(rows.iter().filter(|r| matches!(r, Row::Directory { total: (2000, 1000), .. })).count(), 50);
        assert!(matches!(rows.last(), Some(Row::File { source: Source::Working(49_999), .. })));
        let mut folded = vec![];
        append_files(&mut folded, &files, Section::Unstaged, "unstaged", true, &HashSet::from(["unstaged:dir000".into()]), 0);
        assert_eq!(folded.len(), 49_050);
        let mut flat = vec![];
        append_files(&mut flat, &files, Section::Unstaged, "unstaged", false, &HashSet::new(), 0);
        assert_eq!(flat.len(), 50_000);
    }
    #[test]
    fn nested_folders_include_only_their_descendants() {
        let changes: Vec<_> = ["src/deep/a.rs", "src/b.rs", "other/c.rs"].into_iter().map(|path| Change { path: path.into(), status: 'M', staged: true, unstaged: false, conflicted: false }).collect();
        let files: Vec<_> = changes.iter().enumerate().map(|(i, c)| File { change: c, source: Source::Working(i), stats: Some((1, 0)) }).collect();
        let mut rows = vec![];
        append_files(&mut rows, &files, Section::Staged, "staged", true, &HashSet::from(["staged:src/deep".into()]), 0);
        assert!(rows.iter().any(|r| matches!(r, Row::Directory { name, total: (2, 0), .. } if name == "src")));
        assert!(!rows.iter().any(|r| matches!(r, Row::File { source: Source::Working(0), .. })));
        assert!(rows.iter().any(|r| matches!(r, Row::File { source: Source::Working(1), .. })));
    }
}
