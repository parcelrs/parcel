//! ⌘K command palette over projects, connections and workspaces.
use super::{Workspace, icons, theme::Palette};
use super::metrics;
use crate::config::Connection;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex, input::{Input, InputEvent, InputState}};
use gpui_kit_assets::IconName;

#[derive(Clone)]
enum Hit {
    Project { key: String, name: String, path: String },
    Connection { conn: Connection, project: String },
    Workspace { choice: Option<String>, name: String },
    File { path: std::path::PathBuf, rel: String },
    Deploy { target: crate::deploy::Target },
}

impl Hit {
    fn rank(&self) -> u8 { match self { Self::Connection { .. } | Self::Deploy { .. } => 0, Self::Project { .. } => 1, Self::File { .. } => 2, Self::Workspace { .. } => 3 } }
    fn section(&self) -> &'static str {
        match self { Hit::Project { .. } => "Projects", Hit::Connection { .. } | Hit::Deploy { .. } => "Connections", Hit::Workspace { .. } => "Workspaces", Hit::File { .. } => "Files" }
    }
    fn text(&self) -> String {
        match self {
            Hit::Project { name, path, .. } => format!("{name} {path}"),
            Hit::Connection { conn, project } => format!("{} {} {} {project}", conn.name, conn.host, conn.username),
            Hit::Workspace { name, .. } => name.clone(),
            Hit::File { rel, .. } => rel.clone(),
            Hit::Deploy { target } => format!("{} {} deploy", target.name, target.kind.label()),
        }
    }
}

struct IndexedHit { hit: Hit, text: String }
impl From<Hit> for IndexedHit {
    fn from(hit: Hit) -> Self { let text = hit.text().to_lowercase(); Self { hit, text } }
}

pub struct SearchView {
    workspace: WeakEntity<Workspace>, input: Entity<InputState>, items: Vec<IndexedHit>, cursor: usize,
    scanning: bool, scroll: ScrollHandle, reveal_cursor: bool,
}

impl SearchView {
    fn hits(&self, cx: &App) -> Vec<Hit> {
        let q = self.input.read(cx).value().to_lowercase();
        let words: Vec<_> = q.split_whitespace().collect();
        self.items.iter().filter(|entry| {
            if q.is_empty() && matches!(entry.hit, Hit::File { .. }) { return false; }
            words.iter().all(|w| entry.text.contains(*w))
        }).take(60).map(|entry| entry.hit.clone()).collect()
    }

    fn close(&self, window: &mut Window, cx: &mut App) {
        let _ = self.workspace.update(cx, |ws, cx| { ws.search = None; ws.refocus(window, cx); cx.notify(); });
    }

    fn choose(&mut self, hit: Hit, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        let _ = self.workspace.update(cx, |ws, cx| match hit {
            Hit::Project { key, .. } => ws.select_project(key, cx),
            Hit::Connection { conn, .. } => ws.open_tab(conn, cx),
            Hit::Workspace { choice, .. } => ws.choose_workspace(choice, cx),
            Hit::File { path, .. } => ws.open_local_file(path, window, cx),
            Hit::Deploy { target } => ws.open_deploy(target, cx),
        });
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        match ev.keystroke.key.as_str() {
            "down" => { self.cursor = (self.cursor + 1).min(self.hits(cx).len().saturating_sub(1)); self.reveal_cursor = true; cx.stop_propagation(); cx.notify(); }
            "up" => { self.cursor = self.cursor.saturating_sub(1); self.reveal_cursor = true; cx.stop_propagation(); cx.notify(); }
            "enter" => { if let Some(h) = self.hits(cx).get(self.cursor).cloned() { self.choose(h, window, cx); } cx.stop_propagation(); }
            "escape" => { self.close(window, cx); cx.stop_propagation(); }
            _ => {}
        }
    }
}

impl Render for SearchView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let hits = self.hits(cx);
        self.cursor = self.cursor.min(hits.len().saturating_sub(1));
        let mut list = v_flex().id("search-results").w_full().p_1p5().flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll);
        let mut section = "";
        let mut row_index = 0;
        let mut selected_row = 0;
        if hits.is_empty() { list = list.child(div().px_3().py_4().text_center().text_size(px(metrics::body())).text_color(p.faint).child(if self.scanning { "Searching files…" } else { "No matches" })); }
        for (i, hit) in hits.into_iter().enumerate() {
            if hit.section() != section {
                section = hit.section();
                list = list.child(div().px_2p5().pt_2().pb_1().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child(section));
                row_index += 1;
            }
            let (icon, title, sub) = match &hit {
                Hit::Project { name, path, .. } => (IconName::Folder, name.clone(), path.clone()),
                Hit::Connection { conn, project } => (if conn.is_global() { IconName::Globe } else { IconName::Server }, conn.name.clone(), if project.is_empty() { conn.summary() } else { format!("{project} · {}", conn.summary()) }),
                Hit::Workspace { name, .. } => (IconName::LayoutGrid, name.clone(), "Workspace".into()),
                Hit::File { rel, .. } => (icons::file_icon(rel, false, false), rel.rsplit('/').next().unwrap_or(rel).to_string(), rel.clone()),
                Hit::Deploy { target } => (IconName::Cloud, target.name.clone(), format!("{} · {}", target.kind.label(), target.dir.display())),
            };
            let active = i == self.cursor;
            if active { selected_row = row_index; }
            row_index += 1;
            list = list.child(h_flex().id(("hit", i)).flex_shrink_0().h(px(32.)).px_2().gap_2().rounded(px(6.)).cursor_pointer()
                .when(active, |d| d.bg(p.selected))
                .on_mouse_move(cx.listener(move |v, _, _, cx| if v.cursor != i { v.cursor = i; cx.notify(); }))
                .child(Icon::new(icon).size(px(15.)).text_color(p.icon))
                .child(div().min_w_0().max_w(relative(0.55)).truncate().text_size(px(metrics::body())).text_color(p.text).child(title))
                .child(div().flex_1().min_w_0().text_size(px(metrics::small())).text_color(p.faint).truncate().child(sub))
                .when(active, |d| d.child(Icon::new(IconName::CornerDownLeft).size(px(13.)).text_color(p.faint)))
                .on_click(cx.listener(move |v, _, w, cx| v.choose(hit.clone(), w, cx))));
        }
        if self.reveal_cursor { self.scroll.scroll_to_item(selected_row); self.reveal_cursor = false; }
        let key = |k: &str, label: &str| h_flex().gap_1().child(div().px_1().rounded(px(4.)).bg(p.hover).text_color(p.muted).child(k.to_string())).child(label.to_string());
        v_flex().w(metrics::width(window, 540.)).max_h(metrics::height(window, 420.)).bg(p.peek).rounded(px(metrics::POPUP_RADIUS)).border_1().border_color(p.card_border).overflow_hidden().occlude()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .shadow(super::view::popup_shadow(&p))
            .capture_key_down(cx.listener(Self::on_key))
            .child(h_flex().flex_shrink_0().h(px(40.)).px_3().gap_2().border_b_1().border_color(p.border)
                .child(Icon::new(IconName::Search).size(px(16.)).text_color(p.icon))
                .child(div().flex_1().min_w_0().child(Input::new(&self.input).appearance(false).text_size(px(metrics::body())))))
            .child(list)
            .child(h_flex().flex_shrink_0().h(px(26.)).px_3().gap_3().border_t_1().border_color(p.border).text_size(px(metrics::caption())).text_color(p.faint)
                .child(key("↑↓", "navigate")).child(key("↵", "open")).child(key("esc", "close")))
    }
}

pub fn open(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    if ws.search.is_some() { ws.search = None; cx.notify(); return; }
    let mut items = vec![];
    for project in ws.projects() {
        for c in &project.connections { items.push(Hit::Connection { conn: c.clone(), project: project.name.clone() }); }
    }
    for c in ws.globals() { items.push(Hit::Connection { conn: c.clone(), project: String::new() }); }
    for project in ws.projects() { for t in ws.deploy_targets(&project.root) { items.push(Hit::Deploy { target: t.clone() }); } }
    // Projects used last first.
    let mut recent: Vec<_> = ws.projects().iter().map(|p| (ws.project_recency(&p.key, cx), p)).collect();
    recent.sort_by_key(|(r, _)| std::cmp::Reverse(*r));
    for (_, project) in recent { items.push(Hit::Project { key: project.key.clone(), name: project.name.clone(), path: project.root.display().to_string() }); }
    let root = ws.current_project().map(|p| p.root.clone());
    for (choice, name, _) in ws.workspace_list() { items.push(Hit::Workspace { choice, name }); }
    items.sort_by_key(Hit::rank);
    let weak = cx.entity().downgrade();
    let view = cx.new(|cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search connections, projects and files"));
        cx.subscribe(&input, |v: &mut SearchView, _, ev: &InputEvent, cx| if matches!(ev, InputEvent::Change) { v.cursor = 0; v.reveal_cursor = true; cx.notify(); }).detach();
        SearchView { workspace: weak, input, items: items.into_iter().map(IndexedHit::from).collect(), cursor: 0, scanning: root.is_some(), scroll: ScrollHandle::new(), reveal_cursor: false }
    });
    let input = view.read(cx).input.clone();
    input.focus_handle(cx).focus(window, cx);
    if let Some(root) = root {
        view.update(cx, |_, cx| {
            cx.spawn(async move |this, cx| {
                let files = cx.background_spawn(async move {
                    crate::local::walk(&root, 4000).into_iter().map(|path| {
                        let rel = path.strip_prefix(&root).unwrap_or(&path).display().to_string();
                        IndexedHit::from(Hit::File { path, rel })
                    }).collect::<Vec<_>>()
                }).await;
                let _ = this.update(cx, |view, cx| {
                    view.items.extend(files); view.items.sort_by_key(|entry| entry.hit.rank());
                    view.scanning = false; view.cursor = 0; view.reveal_cursor = true; cx.notify();
                });
            }).detach();
        });
    }
    ws.search = Some(view);
    cx.notify();
}

/// Popup next to a project row: search its connections and deploy targets.
pub struct ProjectPicker { workspace: WeakEntity<Workspace>, pub key: String, name: String, root: std::path::PathBuf, pub(crate) input: Entity<InputState>, items: Vec<Hit>, cursor: usize, scroll: ScrollHandle, reveal_cursor: bool }

impl ProjectPicker {
    fn hits(&self, cx: &App) -> Vec<Hit> {
        let q = self.input.read(cx).value().to_lowercase();
        let words: Vec<_> = q.split_whitespace().collect();
        self.items.iter().filter(|h| { let text = h.text().to_lowercase(); words.iter().all(|w| text.contains(*w)) }).cloned().collect()
    }
    fn close(&self, window: &mut Window, cx: &mut App) {
        let _ = self.workspace.update(cx, |ws, cx| { ws.project_picker = None; ws.refocus(window, cx); cx.notify(); });
    }
    fn choose(&mut self, hit: Option<Hit>, window: &mut Window, cx: &mut Context<Self>) {
        self.close(window, cx);
        let root = self.root.clone();
        let _ = self.workspace.update(cx, |ws, cx| match hit {
            Some(Hit::Connection { conn, .. }) => ws.open_tab(conn, cx),
            Some(Hit::Deploy { target }) => ws.open_deploy(target, cx),
            _ => super::form::open(ws, None, Some(root), window, cx),
        });
    }
}

impl Render for ProjectPicker {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let hits = self.hits(cx);
        self.cursor = self.cursor.min(hits.len());
        let mut list = v_flex().id("picker-list").w_full().p_1().gap(px(1.)).flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.scroll);
        for (i, hit) in hits.iter().cloned().enumerate() {
            let (icon, title, sub) = match &hit {
                Hit::Connection { conn, .. } => (if conn.is_global() { IconName::Globe } else { IconName::Server }, conn.name.clone(), conn.summary()),
                Hit::Deploy { target } => (IconName::Cloud, target.name.clone(), target.kind.label().to_string()),
                _ => continue,
            };
            let active = i == self.cursor;
            list = list.child(h_flex().id(("pick", i)).flex_shrink_0().h(px(32.)).px_2p5().gap_2().rounded(px(7.)).cursor_pointer()
                .when(active, |d| d.bg(p.card).shadow_xs())
                .on_mouse_move(cx.listener(move |v, _, _, cx| if v.cursor != i { v.cursor = i; cx.notify(); }))
                .child(Icon::new(icon).size(px(15.)).text_color(p.icon))
                .child(div().flex_1().min_w_0().text_size(px(metrics::body() - 0.5)).text_color(p.text).truncate().child(title))
                .child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).truncate().max_w(px(120.)).child(sub))
                .on_click(cx.listener(move |v, _, w, cx| v.choose(Some(hit.clone()), w, cx))));
        }
        let add_ix = hits.len();
        let add_active = self.cursor == add_ix;
        list = list.child(h_flex().id("pick-add").flex_shrink_0().h(px(30.)).px_2p5().gap_2().rounded(px(7.)).cursor_pointer()
            .when(add_active, |d| d.bg(p.card).shadow_xs())
            .on_mouse_move(cx.listener(move |v, _, _, cx| if v.cursor != add_ix { v.cursor = add_ix; cx.notify(); }))
            .child(Icon::new(IconName::Plus).size(px(14.)).text_color(p.icon))
            .child(div().text_size(px(metrics::body() - 0.5)).text_color(p.muted).child("Add server"))
            .on_click(cx.listener(|v, _, w, cx| v.choose(None, w, cx))));
        if self.reveal_cursor { self.scroll.scroll_to_item(self.cursor); self.reveal_cursor = false; }
        v_flex().id("project-picker").w(metrics::width(window, 280.)).max_h(metrics::height(window, 300.)).bg(p.peek).rounded(px(metrics::POPUP_RADIUS)).border_1().border_color(p.card_border).overflow_hidden().occlude()
            .on_hover(cx.listener(|v, hovered: &bool, _, cx| { let h = *hovered; let _ = v.workspace.update(cx, |ws, cx| { ws.picker_hovered = h; if !h && !ws.picker_pinned { ws.project_picker = None; } cx.notify(); }); }))
            .shadow(super::view::popup_shadow(&p))
            .capture_key_down(cx.listener(|v, ev: &KeyDownEvent, w, cx| match ev.keystroke.key.as_str() {
                "down" => { v.cursor = (v.cursor + 1).min(v.hits(cx).len()); v.reveal_cursor = true; cx.stop_propagation(); cx.notify(); }
                "up" => { v.cursor = v.cursor.saturating_sub(1); v.reveal_cursor = true; cx.stop_propagation(); cx.notify(); }
                "enter" => { let h = v.hits(cx).get(v.cursor).cloned(); v.choose(h, w, cx); cx.stop_propagation(); }
                "escape" => { v.close(w, cx); cx.stop_propagation(); }
                _ => {}
            }))
            .child(h_flex().flex_shrink_0().h(px(34.)).px_3().gap_2().border_b_1().border_color(p.border)
                .child(Icon::new(IconName::Search).size(px(13.)).text_color(p.icon))
                .child(div().flex_1().child(Input::new(&self.input).appearance(false).text_size(px(metrics::body() - 0.5)))))
            .child(list)
    }
}

/// Opens the picker for a project. `pinned` (a click) focuses its search and keeps it open until dismissed;
/// otherwise (hover) it follows the pointer and closes when the pointer leaves.
pub fn open_project(ws: &mut Workspace, key: String, y: Pixels, pinned: bool, window: &mut Window, cx: &mut Context<Workspace>) {
    if ws.project_picker.as_ref().is_some_and(|(p, _)| p.read(cx).key == key) {
        if pinned { if ws.picker_pinned { ws.project_picker = None; } else { ws.picker_pinned = true; if let Some((p, _)) = &ws.project_picker { p.read(cx).input.focus_handle(cx).focus(window, cx); } } }
        cx.notify();
        return;
    }
    let Some(project) = ws.projects().iter().find(|p| p.key == key).cloned() else { return };
    let mut items: Vec<Hit> = project.connections.iter().map(|c| Hit::Connection { conn: c.clone(), project: project.name.clone() }).collect();
    let deploys = ws.deploy_targets(&project.root);
    let mut dirs: Vec<&std::path::Path> = vec![];
    for t in deploys {
        if !dirs.contains(&t.dir.as_path()) {
            dirs.push(&t.dir);
        }
    }
    for dir in dirs {
        if let Some(t) = deploys.iter().filter(|t| t.dir == dir).find(|t| t.kind.is_platform()).or_else(|| deploys.iter().find(|t| t.dir == dir)) {
            items.push(Hit::Deploy { target: t.clone() });
        }
    }
    let weak = cx.entity().downgrade();
    let name = project.name.clone();
    let view = cx.new(|cx| {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder(format!("Search apps and servers in {name}")));
        cx.subscribe(&input, |v: &mut ProjectPicker, _, ev: &InputEvent, cx| if matches!(ev, InputEvent::Change) { v.cursor = 0; v.reveal_cursor = true; cx.notify(); }).detach();
        ProjectPicker { workspace: weak, key: key.clone(), name: name.clone(), root: project.root.clone(), input, items, cursor: 0, scroll: ScrollHandle::new(), reveal_cursor: false }
    });
    let _ = &view.read(cx).name;
    if pinned { view.read(cx).input.focus_handle(cx).focus(window, cx); }
    ws.picker_pinned = pinned;
    ws.picker_hovered = false;
    ws.project_picker = Some((view, y));
    cx.notify();
}
