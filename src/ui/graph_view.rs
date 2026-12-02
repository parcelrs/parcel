//! The Commit Graph: History opened up in the content area, in the spirit of GitLens's graph. Every commit in
//! a row with its lane in the graph, branches and tags, message, author, what it changed, when, and its hash;
//! a search that dims what doesn't match (so the graph stays whole); and a details panel for the selected
//! commit with its message, parents and files, each opening its diff.
use super::*;
use super::theme::Palette;
use super::view::{Tipped as _, small_button};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{ActiveTheme as _, Sizable as _, Icon, h_flex, v_flex, input::{Input, InputEvent, InputState}, menu::ContextMenuExt as _};
use gpui_kit_assets::IconName;
use std::sync::Arc;

/// Commits loaded at first, and how many more each "Load more" adds.
const PAGE: usize = 400;
const ROW_H: f32 = 30.;

pub struct GraphTab {
    pub root: PathBuf,
    /// Every branch, or only what HEAD reaches.
    pub all: bool,
    pub limit: usize,
    pub commits: Arc<Vec<Commit>>,
    pub rows: Arc<Vec<super::graph::Row>>,
    pub lanes: usize,
    /// Files, lines added, lines removed.
    pub stats: Arc<HashMap<String, (u32, u32, u32)>>,
    pub unpushed: Arc<HashSet<String>>,
    pub loading: bool,
    pub selected: Option<String>,
    pub files: Vec<git::Change>,
    pub message: String,
    pub author_mail: String,
    pub query: Option<Entity<InputState>>,
    pub scroll: UniformListScrollHandle,
}

impl GraphTab {
    fn new(root: PathBuf, all: bool) -> Self {
        Self { root, all, limit: PAGE, commits: Arc::new(vec![]), rows: Arc::new(vec![]), lanes: 0, stats: Arc::new(HashMap::new()), unpushed: Arc::new(HashSet::new()),
            loading: true, selected: None, files: vec![], message: String::new(), author_mail: String::new(), query: None, scroll: UniformListScrollHandle::new() }
    }
}

impl Workspace {
    fn graph_tab(&self, id: u64) -> Option<&GraphTab> { self.tabs.iter().find(|t| t.id == id).and_then(|t| match &t.kind { TabKind::Graph(g) => Some(&**g), _ => None }) }
    fn graph_tab_mut(&mut self, id: u64) -> Option<&mut GraphTab> { self.tabs.iter_mut().find(|t| t.id == id).and_then(|t| match &mut t.kind { TabKind::Graph(g) => Some(&mut **g), _ => None }) }

    /// Opens the project's Commit Graph (one per project), or brings it forward.
    pub(crate) fn open_graph(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.welcome_open = false;
        self.settings_page = None;
        if let Some(id) = self.tabs.iter().find(|t| matches!(&t.kind, TabKind::Graph(g) if g.root == root)).map(|t| t.id) {
            self.activate_tab(id, cx);
            self.reveal_tab.set(true);
            self.load_graph(id, cx);
            return;
        }
        let id = self.next_id;
        self.next_id += 1;
        self.tabs.push(Tab { id, kind: TabKind::Graph(Box::new(GraphTab::new(root, self.state.history_all))) });
        self.active_tab = Some(id);
        self.reveal_tab.set(true);
        self.load_graph(id, cx);
        cx.notify();
    }

    /// Reads the commits, their stats and what isn't pushed, and lays out the graph, all off the UI thread.
    pub(crate) fn load_graph(&mut self, id: u64, cx: &mut Context<Self>) {
        let Some(g) = self.graph_tab_mut(id) else { return };
        g.loading = true;
        let (root, all, limit) = (g.root.clone(), g.all, g.limit);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let loaded = cx.background_spawn(async move {
                let commits = if all { git::log_all(&root, limit) } else { git::log(&root, limit) }.unwrap_or_default();
                let (rows, lanes) = super::graph::layout(commits.iter().map(|c| (c.hash.as_str(), c.parents.as_slice())));
                let stats = git::commit_stats(&root, all, limit);
                let unpushed = git::unpushed(&root).unwrap_or_default();
                (commits, rows, lanes, stats, unpushed)
            }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(g) = ws.graph_tab_mut(id) else { return };
                let (commits, rows, lanes, stats, unpushed) = loaded;
                if g.all != all || g.limit != limit { return; }
                g.commits = Arc::new(commits); g.rows = Arc::new(rows); g.lanes = lanes; g.stats = Arc::new(stats); g.unpushed = Arc::new(unpushed);
                g.loading = false;
                cx.notify();
            });
        }).detach();
    }

    fn set_graph_all(&mut self, id: u64, all: bool, cx: &mut Context<Self>) {
        let Some(g) = self.graph_tab_mut(id) else { return };
        if g.all == all { return; }
        g.all = all;
        g.limit = PAGE;
        self.load_graph(id, cx);
    }

    fn select_graph_commit(&mut self, id: u64, hash: String, cx: &mut Context<Self>) {
        let Some(g) = self.graph_tab_mut(id) else { return };
        if g.selected.as_ref() == Some(&hash) { return; }
        g.selected = Some(hash.clone());
        g.files.clear(); g.message.clear(); g.author_mail.clear();
        let root = g.root.clone();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let h = hash.clone();
            let (files, message, author) = cx.background_spawn(async move {
                (git::commit_files(&root, &h).unwrap_or_default(), git::commit_message(&root, &h).unwrap_or_default(), git::commit_author(&root, &h))
            }).await;
            let _ = this.update(cx, |ws, cx| {
                let Some(g) = ws.graph_tab_mut(id) else { return };
                if g.selected.as_ref() != Some(&hash) { return; }
                g.files = files; g.message = message; g.author_mail = author.map(|a| a.1).unwrap_or_default();
                cx.notify();
            });
        }).detach();
    }

    /// Moves the selection one commit up or down (arrow keys), keeping it on screen.
    fn step_graph_selection(&mut self, id: u64, down: bool, cx: &mut Context<Self>) {
        let Some(g) = self.graph_tab(id) else { return };
        let n = g.commits.len();
        if n == 0 { return; }
        let at = g.selected.as_ref().and_then(|h| g.commits.iter().position(|c| &c.hash == h));
        let next = match at { None => 0, Some(i) if down => (i + 1).min(n - 1), Some(i) => i.saturating_sub(1) };
        let hash = g.commits[next].hash.clone();
        g.scroll.scroll_to_item(next, gpui::ScrollStrategy::Center);
        self.select_graph_commit(id, hash, cx);
    }

    fn open_graph_search(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let input = match self.graph_tab(id).and_then(|g| g.query.clone()) {
            Some(i) => i,
            None => {
                let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search message, author, hash, branch"));
                cx.subscribe_in(&input, window, |_, _, ev: &InputEvent, _, cx| if matches!(ev, InputEvent::Change) { cx.notify(); }).detach();
                if let Some(g) = self.graph_tab_mut(id) { g.query = Some(input.clone()); }
                input
            }
        };
        input.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub(super) fn render_graph_tab(&self, id: u64, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let Some(g) = self.graph_tab(id) else { return div().into_any_element() };
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let query = g.query.as_ref().map(|i| i.read(cx).value().trim().to_lowercase()).unwrap_or_default();
        let matches: Arc<Vec<bool>> = Arc::new(g.commits.iter().map(|c| query.is_empty() || matches_query(c, &query)).collect());
        let found = if query.is_empty() { 0 } else { matches.iter().filter(|m| **m).count() };
        let name = self.known_of(&g.root).map(|k| k.name.clone()).unwrap_or_else(|| g.root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());

        // Toolbar: the project, This branch · All branches, the search, refresh.
        let this = cx.entity().downgrade();
        let toolbar = h_flex().flex_shrink_0().h(px(44.)).px_3().gap_3().border_b_1().border_color(p.border)
            .child(h_flex().gap_2().min_w_0()
                .child(Icon::new(IconName::GitGraph).size(px(15.)).text_color(p.icon))
                .child(div().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Commit Graph"))
                .child(div().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(name)))
            .child(super::metrics::segmented("graph-scope", &["This branch", "All branches"], g.all as usize, small, p, window, cx,
                move |i, _, cx| { let _ = this.update(cx, |ws, cx| ws.set_graph_all(id, i == 1, cx)); }))
            .child(div().flex_1())
            .child(match &g.query {
                Some(input) => h_flex().w(px(260.)).h(px(28.)).px_2().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card)
                    .child(Icon::new(IconName::Search).size(px(13.)).text_color(p.icon))
                    .child(div().flex_1().min_w_0().child(Input::new(input).appearance(false).small()))
                    .when(!query.is_empty(), |d| d.child(div().flex_shrink_0().text_size(px(small - 0.5)).text_color(p.faint).child(format!("{found}"))))
                    .into_any_element(),
                None => bar_icon("graph-search", IconName::Search, "Search commits", p).on_click(cx.listener(move |ws, _, w, cx| ws.open_graph_search(id, w, cx))).into_any_element(),
            })
            .child(if g.loading { div().size(px(24.)).flex().items_center().justify_center().child(super::icons::spinner(13., p.icon)).into_any_element() }
                else { bar_icon("graph-refresh", IconName::RefreshCw, "Refresh", p).on_click(cx.listener(move |ws, _, _, cx| ws.load_graph(id, cx))).into_any_element() });

        // Column header.
        let gw = super::graph::width(g.lanes).max(28.);
        let header = h_flex().flex_shrink_0().h(px(28.)).px_3().gap_3().border_b_1().border_color(p.border).text_size(px(small - 0.5)).text_color(p.faint)
            .child(div().flex_shrink_0().w(px(gw)).whitespace_nowrap().overflow_hidden().child(if gw >= 44. { "Graph" } else { "" }))
            .child(div().flex_1().min_w_0().child("Message"))
            .child(div().flex_shrink_0().w(px(140.)).child("Author"))
            .child(div().flex_shrink_0().w(px(96.)).child("Changes"))
            .child(div().flex_shrink_0().w(px(118.)).child("Date"))
            .child(div().flex_shrink_0().w(px(64.)).child("SHA"));

        let list: AnyElement = if g.commits.is_empty() {
            div().p_4().text_size(px(ui)).text_color(p.faint).child(if g.loading { "Reading the history…" } else { "No commits" }).into_any_element()
        } else {
            let (commits, rows, stats, unpushed, lanes, selected) = (g.commits.clone(), g.rows.clone(), g.stats.clone(), g.unpushed.clone(), g.lanes, g.selected.clone());
            let more = g.commits.len() >= g.limit;
            let count = commits.len() + more as usize;
            uniform_list(("graph-rows", id as usize), count, cx.processor(move |ws: &mut Workspace, range: std::ops::Range<usize>, _, cx| {
                let p = Palette::new(cx.theme());
                range.map(|i| match commits.get(i) {
                    Some(c) => ws.graph_row(id, c, &rows[i], lanes, gw, stats.get(&c.hash).copied(), unpushed.contains(&c.hash), selected.as_ref() == Some(&c.hash), matches[i], &p, cx),
                    None => h_flex().id("graph-more").h(px(ROW_H)).px_3().justify_center().child(small_button("graph-more-btn", "Load more", &p)
                        .on_click(cx.listener(move |ws, _, _, cx| { if let Some(g) = ws.graph_tab_mut(id) { g.limit += PAGE; } ws.load_graph(id, cx); }))).into_any_element(),
                }).collect::<Vec<_>>()
            })).track_scroll(&g.scroll).flex_1().min_h_0().into_any_element()
        };

        let details = g.selected.as_ref().and_then(|h| g.commits.iter().find(|c| &c.hash == h)).map(|c| self.graph_details(id, g, c, p, cx));
        h_flex().id(("graph-tab", id as usize)).size_full().min_w_0().min_h_0().items_stretch().overflow_hidden().bg(p.card)
            .track_focus(&self.graph_focus)
            .on_key_down(cx.listener(move |ws, ev: &KeyDownEvent, _, cx| match ev.keystroke.key.as_str() {
                "down" | "j" => ws.step_graph_selection(id, true, cx),
                "up" | "k" => ws.step_graph_selection(id, false, cx),
                _ => {}
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|ws, _, w, cx| w.focus(&ws.graph_focus, cx)))
            .child(v_flex().flex_1().min_w_0().min_h_0().child(toolbar).child(header).child(list))
            .children(details)
            .into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn graph_row(&self, id: u64, c: &Commit, row: &super::graph::Row, lanes: usize, gw: f32, stats: Option<(u32, u32, u32)>, unpushed: bool, selected: bool, matched: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let dark = p.dark;
        let lane_color = super::graph::color(row.color, dark);
        let hash = c.hash.clone();
        let (h2, sh, su) = (c.hash.clone(), c.short.clone(), c.subject.clone());
        let mark = if unpushed { super::view::Mark::Unpushed } else { super::view::Mark::None };
        // Full width, so the message column takes what the fixed columns leave (a row sized to its content
        // would put Author, Changes and Date wherever each subject ends).
        h_flex().id(SharedString::from(format!("graph-{}", c.hash))).w_full().min_w_0().h(px(ROW_H)).px_3().gap_3().items_stretch().overflow_hidden().cursor_pointer()
            .when(selected, |d| d.bg(p.selected)).when(!selected, |d| d.hover(|d| d.bg(p.hover)))
            .when(!matched, |d| d.opacity(0.35))
            .child(div().flex_shrink_0().w(px(gw)).flex().child(super::graph::cell(row, lanes, ROW_H / 2., false, dark, p.card)))
            .child(h_flex().flex_1().min_w_0().gap_1p5().items_center()
                .children(c.head.then(|| div().flex_shrink_0().size(px(6.)).rounded_full().bg(p.accent)))
                .children(c.refs.iter().take(4).map(|r| ref_pill(r, lane_color, small, p)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(c.subject.clone()))
                .when(unpushed, |d| d.child(div().id(SharedString::from(format!("graph-up-{}", c.hash))).flex_shrink_0().tip("Not pushed yet").child(Icon::new(IconName::CircleArrowUp).size(px(12.)).text_color(p.ship_text)))))
            .child(div().flex_shrink_0().w(px(140.)).flex().items_center().min_w_0().child(div().truncate().text_size(px(small)).text_color(p.muted).child(c.author.clone())))
            .child(h_flex().flex_shrink_0().w(px(96.)).gap_1p5().items_center().text_size(px(small - 0.5))
                .when_some(stats.filter(|s| s.0 > 0), |d, (f, a, r)| d
                    .child(h_flex().gap(px(2.)).text_color(p.faint).child(format!("{f}")).child(Icon::new(IconName::File).size(px(10.)).text_color(p.faint)))
                    .when(a > 0, |d| d.child(div().text_color(p.success).child(format!("+{a}"))))
                    .when(r > 0, |d| d.child(div().text_color(p.danger).child(format!("−{r}"))))))
            .child(div().flex_shrink_0().w(px(118.)).flex().items_center().text_size(px(small)).text_color(p.muted).child(git::local_datetime(c.time)))
            .child(div().flex_shrink_0().w(px(64.)).flex().items_center().text_size(px(small - 0.5)).text_color(p.faint).font_family(cx.theme().mono_font_family.clone()).child(c.short.clone()))
            .on_click(cx.listener(move |ws, ev: &ClickEvent, _, cx| {
                if ev.click_count() >= 2 { ws.open_commit_changes(h2.clone(), sh.clone(), su.clone(), None, cx); return; }
                ws.select_graph_commit(id, hash.clone(), cx);
            }))
            .context_menu(self.commit_menu(c, mark, cx))
            .into_any_element()
    }

    /// The selected commit's details beside the graph: its message, who and when, its hash and parents, its
    /// branches, and the files it changed (each opens its diff).
    fn graph_details(&self, id: u64, g: &GraphTab, c: &Commit, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 1.5).max(10.);
        let mono = cx.theme().mono_font_family.clone();
        let root = g.root.clone();
        let (hash, short, subject) = (c.hash.clone(), c.short.clone(), c.subject.clone());
        let message = if g.message.is_empty() { c.subject.clone() } else { g.message.clone() };
        let (title, body) = match message.split_once('\n') { Some((t, b)) => (t.to_string(), b.trim().to_string()), None => (message.clone(), String::new()) };
        let label = |t: &'static str| div().pt_3().pb_1().text_size(px(small - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.faint).child(t);
        let lane = g.commits.iter().position(|x| x.hash == c.hash).and_then(|i| g.rows.get(i)).map_or(p.muted, |r| super::graph::color(r.color, p.dark));
        let (copy_hash, open_all) = (c.hash.clone(), (hash.clone(), short.clone(), subject.clone()));
        let mut files = v_flex().gap(px(1.));
        for f in &g.files {
            let (h, sh, su, path) = (hash.clone(), short.clone(), subject.clone(), root.join(&f.path));
            let (dir, file) = match f.path.rsplit_once('/') { Some((d, n)) => (d.to_string(), n.to_string()), None => (String::new(), f.path.clone()) };
            let color = match f.status { 'A' => p.success, 'D' => p.danger, _ => p.accent };
            files = files.child(h_flex().id(SharedString::from(format!("graph-file-{}", f.path))).h(px(24.)).px_1p5().gap_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .tip_side(f.path.clone())
                .child(div().flex_shrink_0().w(px(12.)).text_size(px(small - 1.)).font_weight(FontWeight::BOLD).text_color(color).child(f.status.to_string()))
                .child(div().flex_shrink_0().max_w(px(170.)).truncate().text_size(px(small)).text_color(if f.status == 'D' { p.muted } else { p.text }).when(f.status == 'D', |d| d.line_through()).child(file))
                .child(div().flex_1().min_w_0().truncate().text_size(px(small - 1.)).text_color(p.faint).child(dir))
                .on_click(cx.listener(move |ws, _, _, cx| ws.open_commit_changes(h.clone(), sh.clone(), su.clone(), Some(path.clone()), cx))));
        }
        let parents = h_flex().gap_1().flex_wrap().children(c.parents.iter().map(|par| {
            let par2 = par.clone();
            div().id(SharedString::from(format!("graph-parent-{par}"))).px_1p5().py_0p5().rounded(px(4.)).bg(p.hover_strong).cursor_pointer().hover(|d| d.bg(p.row_active))
                .text_size(px(small - 0.5)).font_family(mono.clone()).text_color(p.text).tip("Select this parent").child(par[..par.len().min(7)].to_string())
                .on_click(cx.listener(move |ws, _, _, cx| {
                    if let Some(i) = ws.graph_tab(id).and_then(|g| g.commits.iter().position(|c| c.hash == par2)) {
                        if let Some(g) = ws.graph_tab(id) { g.scroll.scroll_to_item(i, gpui::ScrollStrategy::Center); }
                    }
                    ws.select_graph_commit(id, par2.clone(), cx);
                }))
        }));
        v_flex().id("graph-details").flex_shrink_0().w(px(330.)).h_full().min_h_0().border_l_1().border_color(p.border).bg(p.card).overflow_y_scroll()
            .child(v_flex().p_4().gap_1()
                .child(h_flex().gap_2().items_start()
                    .child(div().flex_1().min_w_0().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).line_height(px(ui + 6.)).text_color(p.text).whitespace_normal().child(title))
                    .child(bar_icon("graph-details-close", IconName::X, "Close", p).on_click(cx.listener(move |ws, _, _, cx| { if let Some(g) = ws.graph_tab_mut(id) { g.selected = None; } cx.notify(); }))))
                .when(!body.is_empty(), |d| d.child(div().pt_1().text_size(px(small)).line_height(px(small + 6.)).text_color(p.muted).whitespace_normal().child(body)))
                .when(!c.refs.is_empty(), |d| d.child(h_flex().pt_2().gap_1().flex_wrap().children(c.refs.iter().map(|r| ref_pill(r, lane, small, p)))))
                .child(label("Author"))
                .child(div().text_size(px(small)).text_color(p.text).child(c.author.clone()))
                .when(!g.author_mail.is_empty(), |d| d.child(div().text_size(px(small - 0.5)).text_color(p.faint).child(g.author_mail.clone())))
                .child(div().text_size(px(small - 0.5)).text_color(p.faint).child(format!("{} · {}", git::local_datetime(c.time), c.when)))
                .child(label("Commit"))
                .child(h_flex().gap_1p5()
                    .child(div().flex_1().min_w_0().truncate().text_size(px(small - 0.5)).font_family(mono.clone()).text_color(p.text).child(c.hash.clone()))
                    .child(bar_icon("graph-copy-hash", IconName::Copy, "Copy hash", p).on_click(move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(copy_hash.clone())); crate::ui::toast("Hash copied", cx); })))
                .when(!c.parents.is_empty(), |d| d.child(label(if c.parents.len() > 1 { "Parents · merge" } else { "Parent" })).child(parents))
                .child(h_flex().pt_3().pb_1().gap_2()
                    .child(div().flex_1().text_size(px(small - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.faint).child(if g.files.is_empty() { "Files".to_string() } else { format!("{} files changed", g.files.len()) }))
                    .child(small_button("graph-open-all", "Open changes", p).on_click(cx.listener(move |ws, _, _, cx| ws.open_commit_changes(open_all.0.clone(), open_all.1.clone(), open_all.2.clone(), None, cx)))))
                .child(files))
            .into_any_element()
    }
}

fn matches_query(c: &Commit, q: &str) -> bool {
    c.subject.to_lowercase().contains(q) || c.author.to_lowercase().contains(q) || c.hash.starts_with(q) || c.refs.iter().any(|r| r.to_lowercase().contains(q))
}

/// A branch or tag as a small pill tinted with its lane.
fn ref_pill(r: &str, lane: Hsla, size: f32, p: &Palette) -> Div {
    let (icon, name) = match r.strip_prefix("tag: ") { Some(t) => (IconName::Tag, t.to_string()), None => (IconName::GitBranch, r.to_string()) };
    h_flex().flex_shrink_0().max_w(px(160.)).h(px(18.)).px_1().gap(px(3.)).rounded(px(4.)).bg(lane.opacity(0.14)).text_size(px((size - 0.5).max(9.5))).text_color(p.text)
        .child(Icon::new(icon).size(px(10.)).text_color(lane)).child(div().min_w_0().truncate().child(name))
}

/// A 24 px icon button for the toolbar and the details panel.
fn bar_icon(id: &'static str, icon: IconName, tip: &'static str, p: &Palette) -> Stateful<Div> {
    div().id(id).size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).tip(tip)
        .child(Icon::new(icon).size(px(14.)).text_color(p.icon))
}
