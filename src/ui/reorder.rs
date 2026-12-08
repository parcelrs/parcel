//! Reordering by dragging, the same way everywhere: take a row and the others make way as the pointer passes
//! over them, gliding to their new places; let go and the order stays. Projects in the sidebar
//! (the order is kept per workspace and switches the sort to "My order"), connections (dropping on one in a
//! group moves it into that group), the tabs of the tab row, and in Settings the workspaces and a workspace's
//! folders.
use super::*;
use super::theme::Palette;

#[derive(Clone, PartialEq)]
pub(crate) enum DragKind {
    /// A project: (the key of its workspace's order, project key).
    Project(String, String),
    /// A global connection, by its index in the connections file.
    Connection(usize),
    /// A Parcel workspace, by id.
    Workspace(String),
    /// A folder of a Parcel workspace: (workspace id, index).
    Folder(String, usize),
    /// A tab of the tab row, by id.
    Tab(u64),
    /// A terminal tab of the bottom panel, by its view's entity id.
    Bottom(u64),
}

/// A drag under way: what, the list it reorders (`group`) and its key there, the key whose place it has taken
/// so far, and the projects that were expanded in the sidebar (all fold while a project is dragged).
pub(crate) struct DragState { pub kind: DragKind, pub group: String, pub from: String, pub over: Option<String>, pub expanded: Option<HashSet<String>>,
    /// Rows that just changed place: how many rows away they were (+ below, − above) and since when, so they
    /// glide to the new place instead of jumping.
    pub moved: HashMap<String, (f32, std::time::Instant)>,
    /// A dragged tab: the row of tabs and the pointer as last seen over or near it, how hard the pointer presses
    /// on the row's ends (-1 left, +1 right) and whether something keeps the row scrolling that way.
    pub strip: Option<(Bounds<Pixels>, Point<Pixels>)>, pub edge: f32, pub scrolling: bool }

/// What is being dragged, and the small label that follows the pointer.
#[derive(Clone)]
#[allow(dead_code)] // the label is read by the drag preview of the kinds that show one
pub(crate) struct Dragged { pub kind: DragKind, pub label: SharedString }

impl Render for Dragged {
    // Nothing follows the pointer: projects move in the list as you drag, other rows tint where they'd land.
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() }
}

/// Eased progress of a glide that started `at` (180 ms, ease-out).
fn glide(at: std::time::Instant) -> f32 { let t = (at.elapsed().as_secs_f32() / 0.18).min(1.); 1. - (1. - t).powi(3) }

/// Makes `row` draggable as `kind` and a drop target for rows of the same sort; a drop reorders through the
/// workspace (from the sidebar or from Settings, which is its own view).
pub(super) fn draggable(row: Stateful<Div>, kind: DragKind, label: impl Into<SharedString>, p: &Palette, ws: WeakEntity<Workspace>) -> Stateful<Div> {
    let label: SharedString = label.into();
    let target = kind.clone();
    let drop_target = kind.clone();
    let start = ws.clone();
    // Lists reorder live: rows make way as the pointer passes over them, and letting go keeps the order.
    if !matches!(kind, DragKind::Connection(_)) {
        let (over, done, me) = (ws.clone(), ws.clone(), kind.clone());
        return row.on_drag(Dragged { kind, label }, move |d, _, _, cx| { let _ = start.update(cx, |ws, cx| ws.begin_drag(d.kind.clone(), cx)); cx.new(|_| d.clone()) })
            .on_drag_move::<Dragged>(move |ev, _, cx| {
                if ev.bounds.contains(&ev.event.position) {
                    let me = me.clone();
                    let _ = over.update(cx, |ws, cx| ws.drag_over(me, cx));
                }
            })
            .on_drop(move |_: &Dragged, _, cx| { let _ = done.update(cx, |ws, cx| ws.finish_drag(cx)); });
    }
    // Connections (grouped) tint the row they'd land on; nothing moves until the drop.
    let tint = p.accent.opacity(if p.dark { 0.16 } else { 0.10 });
    let same = std::mem::discriminant(&kind);
    let ws_id = match &kind { DragKind::Folder(w, _) => Some(w.clone()), _ => None };
    row.on_drag(Dragged { kind, label }, move |d, _, _, cx| { let _ = start.update(cx, |ws, cx| ws.begin_drag(d.kind.clone(), cx)); cx.new(|_| d.clone()) })
        .drag_over::<Dragged>(move |style, d, _, _| {
            let fits = std::mem::discriminant(&d.kind) == same && d.kind != target
                && match (&d.kind, &ws_id) { (DragKind::Folder(w, _), Some(t)) => w == t, _ => true };
            if fits { style.bg(tint).rounded(px(8.)) } else { style }
        })
        .on_drop(move |d: &Dragged, window, cx| { let t = drop_target.clone(); let _ = ws.update(cx, |ws, cx| ws.drop_on(d.kind.clone(), t, window, cx)); })
}

/// Makes a tab draggable. Tabs sit side by side and differ in width, so a tab can't ask "is the pointer over me?"
/// the way the rows of a list do: the row of tabs works out the place under the pointer itself
/// (`tabs_drag_over`), and the drag ends like any other (`finish_drag`).
pub(super) fn tab_draggable(tab: Stateful<Div>, kind: DragKind, label: impl Into<SharedString>, ws: WeakEntity<Workspace>) -> Stateful<Div> {
    tab.on_drag(Dragged { kind, label: label.into() }, move |d, _, _, cx| { let _ = ws.update(cx, |ws, cx| ws.begin_drag(d.kind.clone(), cx)); cx.new(|_| d.clone()) })
}

/// The place (0 = first) a tab dragged with the pointer at `x` (from the left edge of the row's content) takes
/// among `widths`, the tabs' widths in order with the dragged one at `dragged`: as many places as the other tabs
/// whose middle the pointer is past. Judged on the other tabs alone, laid end to end, so a tab that has made way
/// never claims its place back: tabs differ in width, and after a swap the pointer can sit over the tab that just
/// moved.
pub(crate) fn tab_slot(widths: &[f32], dragged: usize, x: f32) -> usize {
    let (mut left, mut slot) = (0., 0);
    for (i, w) in widths.iter().enumerate() {
        if i == dragged { continue; }
        if x > left + w / 2. { slot += 1; }
        left += w;
    }
    slot
}

impl Workspace {
    /// A drag started: for projects, the sidebar's open projects fold for the duration.
    fn begin_drag(&mut self, kind: DragKind, cx: &mut Context<Self>) {
        if self.reorder_drag.is_some() { return; }
        let (group, from) = self.place(&kind);
        let expanded = matches!(kind, DragKind::Project(..)).then(|| std::mem::take(&mut self.expanded));
        // Nothing pops up beside the sidebar while dragging, and no half-noted drop into the Files tree is left over.
        self.project_picker = None; self.picker_pinned = false; self.project_menu = None;
        self.files_drag_end(cx);
        self.reorder_drag = Some(DragState { kind, group, from, over: None, expanded, moved: HashMap::new(), strip: None, edge: 0., scrolling: false });
        cx.notify();
    }

    /// The list a dragged thing reorders and its key in it: a workspace's projects, the workspaces, or one
    /// workspace's folders (by index).
    fn place(&self, kind: &DragKind) -> (String, String) {
        match kind {
            DragKind::Project(ws, key) => (ws.clone(), key.clone()),
            DragKind::Workspace(id) => ("ws:local".into(), id.clone()),
            DragKind::Folder(w, i) => (format!("folder:{w}"), format!("{w}:{i}")),
            DragKind::Connection(i) => ("connections".into(), i.to_string()),
            DragKind::Tab(id) => ("tabs".into(), id.to_string()),
            DragKind::Bottom(id) => ("bottom".into(), id.to_string()),
        }
    }

    /// A list's keys in their saved order (see `place`).
    fn group_keys(&self, group: &str, cx: &App) -> Vec<String> {
        match group {
            "tabs" => self.visible_tabs(cx).iter().map(|id| id.to_string()).collect(),
            "bottom" => self.bottom_terms.iter().map(|t| t.entity_id().as_u64().to_string()).collect(),
            "ws:local" => self.state.workspaces.iter().map(|w| w.id.clone()).collect(),
            g if g.starts_with("folder:") => { let id = &g["folder:".len()..]; self.state.workspaces.iter().find(|w| w.id == id).map(|w| (0..w.folders.len()).map(|i| format!("{id}:{i}")).collect()).unwrap_or_default() }
            ws if ws == self.order_key() => self.projects.iter().map(|p| p.key.clone()).collect(),
            _ => vec![],
        }
    }

    /// The pointer is over `target`'s row: the dragged thing takes the place that row has now, either way.
    fn drag_over(&mut self, target: DragKind, cx: &mut Context<Self>) {
        let (group, key) = self.place(&target);
        let Some(DragState { group: g, from, .. }) = &self.reorder_drag else { return };
        // Another list's row, its own row, or a row still gliding into place (it would hand the place back and forth).
        if *g != group || *from == key || self.slide(&key).abs() > 0.05 { return; }
        let all = self.group_keys(&group, cx);
        let before = self.drag_preview(&group, all.clone());
        let Some(at) = before.iter().position(|k| *k == key) else { return };
        self.drag_to(&group, all, at, cx);
    }

    /// The dragged thing takes the place `at` of the list `group` as it is shown (`all` is the list in its saved
    /// order): the rows between make way, gliding from where they were.
    fn drag_to(&mut self, group: &str, all: Vec<String>, at: usize, cx: &mut Context<Self>) {
        let Some(DragState { from, over, .. }) = &self.reorder_drag else { return };
        let (from, over) = (from.clone(), over.clone());
        let new_over = all.get(at).filter(|k| **k != from).cloned();
        if new_over == over { return; }
        let before = self.drag_preview(group, all.clone());
        let before_pos = self.list_pos(group, &before);
        if let Some(d) = self.reorder_drag.as_mut() { d.over = new_over; }
        let after = self.drag_preview(group, all);
        let after_pos = self.list_pos(group, &after);
        let now = std::time::Instant::now();
        if let Some(d) = self.reorder_drag.as_mut() {
            for (j, k) in after.iter().enumerate() {
                if let Some(i) = before.iter().position(|b| b == k) {
                    // Continue from where it is on screen if it was still gliding.
                    let current = d.moved.get(k).map(|&(rows, at)| rows * (1. - glide(at))).unwrap_or(0.);
                    let rows = before_pos[i] - after_pos[j] + current;
                    if rows.abs() > 0.01 { d.moved.insert(k.clone(), (rows, now)); }
                }
            }
        }
        cx.notify();
    }

    /// Where each of `list`'s keys sits along the list: its row for the vertical lists, its left edge in pixels
    /// for the tabs (they differ in width).
    fn list_pos(&self, group: &str, list: &[String]) -> Vec<f32> {
        let bounds = match group { "tabs" => self.tab_bounds.borrow(), "bottom" => self.bottom_bounds.borrow(), _ => return (0..list.len()).map(|i| i as f32).collect() };
        let mut x = 0.;
        list.iter().map(|k| { let at = x; x += k.parse::<u64>().ok().and_then(|id| bounds.get(&id)).map(|b| f32::from(b.size.width)).unwrap_or(0.); at }).collect()
    }

    /// A tab is being dragged and the pointer is at `pos`; `strip` is the row of tabs (the content tabs, or the bottom
    /// panel's terminals). The tab takes the place the pointer is at (see `tab_slot`), and an end of a row that
    /// overflows scrolls while the pointer presses on it.
    pub(crate) fn tabs_drag_over(&mut self, strip: Bounds<Pixels>, pos: Point<Pixels>, cx: &mut Context<Self>) {
        let (group, dragged) = match self.reorder_drag.as_ref().map(|d| &d.kind) { Some(DragKind::Tab(id)) => ("tabs", *id), Some(DragKind::Bottom(id)) => ("bottom", *id), _ => return };
        // Near the row only: far above or below it, the tab keeps the place it has.
        let band = px(28.);
        let near = pos.y >= strip.top() - band && pos.y <= strip.bottom() + band;
        let zone = 36.;
        let (to_left, to_right) = (f32::from(pos.x - strip.left()), f32::from(strip.right() - pos.x));
        // Only the content tabs' row scrolls.
        let scrolls = group == "tabs" && f32::from(self.tab_scroll.max_offset().x) > 0.;
        let edge = if !near || !scrolls { 0. }
            else if to_left < zone { -((zone - to_left) / zone).clamp(0., 1.) }
            else if to_right < zone { ((zone - to_right) / zone).clamp(0., 1.) }
            else { 0. };
        if let Some(d) = self.reorder_drag.as_mut() { d.strip = Some((strip, pos)); d.edge = edge; }
        if edge != 0. { self.tabs_autoscroll(cx); }
        if !near { return; }
        let all = self.group_keys(group, cx);
        let key = dragged.to_string();
        let Some(from) = all.iter().position(|k| *k == key) else { return };
        let widths: Vec<f32> = {
            let bounds = if group == "tabs" { self.tab_bounds.borrow() } else { self.bottom_bounds.borrow() };
            all.iter().map(|k| k.parse::<u64>().ok().and_then(|id| bounds.get(&id)).map(|b| f32::from(b.size.width)).unwrap_or(0.)).collect()
        };
        let scrolled = if group == "tabs" { f32::from(self.tab_scroll.offset().x) } else { 0. };
        let x = f32::from(pos.x - strip.left()) - scrolled;
        self.drag_to(group, all, tab_slot(&widths, from, x), cx);
    }

    /// Keeps the row of tabs scrolling while the pointer rests on one of its ends; the place under the pointer is
    /// worked out again with every step, since the tabs move under it.
    fn tabs_autoscroll(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.reorder_drag.as_mut() else { return };
        if d.scrolling { return; }
        d.scrolling = true;
        cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(16)).await;
                let go = this.update(cx, |ws, cx| {
                    let edge = ws.reorder_drag.as_ref().map(|d| d.edge).unwrap_or(0.);
                    if edge == 0. || !cx.has_active_drag() {
                        if let Some(d) = ws.reorder_drag.as_mut() { d.scrolling = false; }
                        return false;
                    }
                    let (at, max) = (ws.tab_scroll.offset(), ws.tab_scroll.max_offset().x);
                    let x = (at.x - px(10. * edge)).clamp(-max, px(0.));
                    if x != at.x {
                        ws.tab_scroll.set_offset(point(x, at.y));
                        if let Some((strip, pos)) = ws.reorder_drag.as_ref().and_then(|d| d.strip) { ws.tabs_drag_over(strip, pos, cx); }
                        cx.notify();
                    }
                    true
                });
                if !go.unwrap_or(false) { break; }
            }
        }).detach();
    }

    /// A dragged terminal tab of the bottom panel takes the place of another there, and so in the saved session.
    pub(crate) fn move_bottom_terminal(&mut self, from: u64, to: u64, cx: &mut Context<Self>) {
        let at = |ws: &Self, id: u64| ws.bottom_terms.iter().position(|t| t.entity_id().as_u64() == id);
        let (Some(i), Some(j)) = (at(self, from), at(self, to)) else { return };
        if i == j { return; }
        let view = self.bottom_terms.remove(i);
        self.bottom_terms.insert(j, view);
        self.save_session(cx);
        self.save_state();
        cx.notify();
    }

    /// A dragged tab takes the place of another in the row, and so in the saved session.
    pub(crate) fn move_tab(&mut self, from: u64, to: u64, cx: &mut Context<Self>) {
        let (Some(i), Some(j)) = (self.tabs.iter().position(|t| t.id == from), self.tabs.iter().position(|t| t.id == to)) else { return };
        if i == j { return; }
        let tab = self.tabs.remove(i);
        self.tabs.insert(j, tab);
        self.save_session(cx);
        self.save_state();
        cx.notify();
    }

    /// How far (in rows) a project's row still is from its place while things move during a drag; 0 at rest.
    pub(crate) fn slide(&self, key: &str) -> f32 {
        self.reorder_drag.as_ref().and_then(|d| d.moved.get(key)).map(|&(rows, at)| rows * (1. - glide(at))).unwrap_or(0.)
    }

    /// Whether `key`'s row is the one in hand (it's drawn lifted while the others make way).
    pub(crate) fn is_dragged(&self, key: &str) -> bool { self.reorder_drag.as_ref().is_some_and(|d| d.from == key && !matches!(d.kind, DragKind::Connection(_))) }

    /// The workspace being dragged, if one is (Settings shows the cards folded meanwhile).
    pub(crate) fn dragged_workspace(&self) -> Option<String> { match self.reorder_drag.as_ref().map(|d| &d.kind) { Some(DragKind::Workspace(id)) => Some(id.clone()), _ => None } }

    /// Whether some row is still gliding (the window keeps drawing frames until they land).
    pub(crate) fn sliding(&self) -> bool {
        self.reorder_drag.as_ref().is_some_and(|d| d.moved.values().any(|&(_, at)| glide(at) < 1.))
    }

    /// The drag ended (dropped, or let go anywhere): a project keeps the place it was shown in, and the folded
    /// projects open again.
    pub(crate) fn finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.reorder_drag.take() else { return };
        self.drag_ended = Some(std::time::Instant::now());
        if let Some(expanded) = d.expanded { self.expanded = expanded; }
        if let Some(to) = d.over.as_ref().filter(|to| **to != d.from) {
            match &d.kind {
                DragKind::Project(ws, from) => self.move_project(ws, from, to, cx),
                DragKind::Workspace(from) => self.move_workspace_to(from, to, cx),
                DragKind::Folder(w, from) => { if let Ok(to) = to.rsplit(':').next().unwrap_or(to).parse() { self.move_folder(w, *from, to, cx); } }
                DragKind::Tab(from) => { if let Ok(to) = to.parse() { self.move_tab(*from, to, cx); } }
                DragKind::Bottom(from) => { if let Ok(to) = to.parse() { self.move_bottom_terminal(*from, to, cx); } }
                DragKind::Connection(_) => {}
            }
        }
        cx.notify();
    }

    /// A drag that turned out to be something else (a sideways swipe over the sidebar): everything goes back
    /// as it was, nothing is reordered.
    pub(crate) fn cancel_drag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_active_drag(window);
        let Some(d) = self.reorder_drag.take() else { return };
        self.drag_ended = Some(std::time::Instant::now());
        if let Some(expanded) = d.expanded { self.expanded = expanded; }
        cx.notify();
    }

    /// `keys` (one list, see `place`) as shown: while one of them is dragged over another, already in that place.
    pub(crate) fn drag_preview(&self, group: &str, mut keys: Vec<String>) -> Vec<String> {
        if let Some(DragState { group: g, from, over: Some(to), .. }) = &self.reorder_drag {
            if g == group {
                if let (Some(i), Some(j)) = (keys.iter().position(|k| k == from), keys.iter().position(|k| k == to)) { let k = keys.remove(i); keys.insert(j, k); }
            }
        }
        keys
    }

    /// A drag is under way or just ended (half a second): hover pickers and row clicks stay quiet.
    pub(crate) fn dragging_now(&self) -> bool {
        self.reorder_drag.is_some() || self.drag_ended.is_some_and(|t| t.elapsed().as_millis() < 500)
    }

    /// The sidebar's projects as shown (see `drag_preview`).
    pub(crate) fn sidebar_order(&self) -> Vec<&Project> {
        let keys = self.drag_preview(&self.order_key(), self.projects.iter().map(|p| p.key.clone()).collect());
        keys.iter().filter_map(|k| self.projects.iter().find(|p| &p.key == k)).collect()
    }

    /// The key a workspace's project order and sort are kept under: "local:id", or "" for the loose folders.
    pub(crate) fn order_key(&self) -> String { self.ws_choice.clone().unwrap_or_default() }

    /// The sort of the workspace shown: its own when one was chosen there, else the default.
    pub(crate) fn sort_mode(&self) -> crate::store::SortMode {
        self.state.ws_sort.get(&self.order_key()).copied().unwrap_or(self.state.sort)
    }

    /// Puts the hand-made project order in place (the "My order" sort) after the list is rebuilt: projects it
    /// doesn't list yet, such as one just added, come last in the order the folders were added.
    pub(crate) fn apply_project_order(&self, projects: &mut [Project]) {
        if self.sort_mode() != crate::store::SortMode::Own { return; }
        let Some(order) = self.state.project_order.get(&self.order_key()) else { return };
        projects.sort_by_key(|p| order.iter().position(|k| k == &p.key).unwrap_or(usize::MAX));
    }

    /// `dragged` was dropped on the row of `target`: it takes that row's place.
    fn drop_on(&mut self, dragged: DragKind, target: DragKind, window: &mut Window, cx: &mut Context<Self>) {
        if dragged == target { return; }
        match (dragged, target) {
            (DragKind::Project(w, from), DragKind::Project(w2, to)) if w == w2 => self.move_project(&w, &from, &to, cx),
            (DragKind::Connection(from), DragKind::Connection(to)) => self.move_connection(from, to, window, cx),
            (DragKind::Workspace(from), DragKind::Workspace(to)) => self.move_workspace_to(&from, &to, cx),
            (DragKind::Folder(w, from), DragKind::Folder(w2, to)) if w == w2 => self.move_folder(&w, from, to, cx),
            _ => {}
        }
    }

    pub(crate) fn move_project(&mut self, ws_key: &str, from: &str, to: &str, cx: &mut Context<Self>) {
        let current = ws_key == self.order_key();
        let mut keys: Vec<String> = if current { self.projects.iter().map(|p| p.key.clone()).collect() } else { return };
        let (Some(i), Some(j)) = (keys.iter().position(|k| k == from), keys.iter().position(|k| k == to)) else { return };
        let k = keys.remove(i);
        keys.insert(j, k);
        // "My order" in that workspace only.
        self.state.ws_sort.insert(ws_key.to_string(), crate::store::SortMode::Own);
        self.state.project_order.insert(ws_key.to_string(), keys);
        if current {
            let mut projects = std::mem::take(&mut self.projects);
            self.apply_project_order(&mut projects);
            self.projects = projects;
        }
        self.save_state();
        cx.notify();
    }

    fn move_connection(&mut self, from: usize, to: usize, window: &mut Window, cx: &mut Context<Self>) {
        let group = self.globals.get(to).map(|c| c.group.clone()).unwrap_or_default();
        let before = self.globals.clone();
        if let Err(e) = config::move_global(from, to, &group) { crate::ui::toast(e.to_string(), cx); return; }
        self.reload_globals();
        // A global connection's id and source follow its place in the file: open tabs and upload marks move
        // with it, so a saved password or an edit still lands on the right entry.
        let order: Vec<usize> = { let mut v: Vec<usize> = (0..before.len()).collect(); let x = v.remove(from); v.insert(to, x); v };
        let renamed: HashMap<String, Connection> = order.iter().enumerate()
            .filter_map(|(new_i, &old_i)| Some((before.get(old_i)?.id.clone(), self.globals.get(new_i)?.clone()))).collect();
        for t in &mut self.tabs {
            if let TabKind::Remote(r) = &mut t.kind {
                // The tab keeps a password typed for this session.
                if let Some(c) = renamed.get(&r.conn.id) { let password = r.conn.password.clone().or(c.password.clone()); r.conn = Connection { password, ..c.clone() }; }
            }
        }
        let marks = std::mem::take(&mut self.state.upload_marks);
        self.state.upload_marks = marks.into_iter().map(|(k, m)| {
            let key = k.split_once('|').and_then(|(id, root)| renamed.get(id).map(|c| format!("{}|{root}", c.id))).unwrap_or(k);
            (key, m)
        }).collect();
        self.global_menu = None;
        // An edit form open for a connection that moved would save onto the wrong entry: it closes.
        if self.form_conn.take().is_some_and(|id| renamed.get(&id).is_some_and(|c| c.id != id)) { super::dialogs::close_panel(window, cx); }
        self.save_state();
        cx.notify();
    }

    fn move_workspace_to(&mut self, from: &str, to: &str, cx: &mut Context<Self>) {
        let list = &mut self.state.workspaces;
        let (Some(i), Some(j)) = (list.iter().position(|w| w.id == from), list.iter().position(|w| w.id == to)) else { return };
        let w = list.remove(i);
        list.insert(j, w);
        self.save_state();
        cx.notify();
    }

    fn move_folder(&mut self, ws_id: &str, from: usize, to: usize, cx: &mut Context<Self>) {
        let Some(w) = self.state.workspaces.iter_mut().find(|w| w.id == ws_id) else { return };
        if from >= w.folders.len() || to >= w.folders.len() { return; }
        let f = w.folders.remove(from);
        w.folders.insert(to, f);
        // That workspace's sidebar follows the folders' order.
        self.state.ws_sort.insert(format!("local:{ws_id}"), crate::store::SortMode::Manual);
        self.state.project_order.remove(&format!("local:{ws_id}"));
        self.save_state();
        self.rebuild(cx);
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::tab_slot;

    #[test]
    fn a_tab_takes_the_place_whose_middle_the_pointer_has_passed() {
        let widths = [100., 100., 100.];
        // The first tab dragged: the others lie at 0–100 and 100–200, their middles at 50 and 150.
        assert_eq!([10., 49., 51., 149., 151., 290.].map(|x| tab_slot(&widths, 0, x)), [0, 0, 1, 1, 2, 2]);
        // The last one dragged: the others are the first two.
        assert_eq!([10., 60., 160.].map(|x| tab_slot(&widths, 2, x)), [0, 1, 2]);
        // The middle one dragged.
        assert_eq!([10., 60., 160.].map(|x| tab_slot(&widths, 1, x)), [0, 1, 2]);
    }

    #[test]
    fn a_tab_that_made_way_does_not_take_its_place_back() {
        // A narrow tab dragged over a wide one. Once they've swapped the pointer is over the wide tab, which sits
        // where the narrow one was: the place it asks for must not depend on where the tabs are drawn.
        let widths = [60., 170.];
        assert_eq!(tab_slot(&widths, 0, 62.), 0, "still before the middle of the wide tab");
        assert_eq!(tab_slot(&widths, 0, 90.), 1);
        // After the swap the order is [wide, narrow]; the narrow one is at index 1 and the pointer is at the same 90.
        let swapped = [170., 60.];
        assert_eq!(tab_slot(&swapped, 1, 90.), 1, "it stays where it was put");
        assert_eq!(tab_slot(&swapped, 1, 80.), 0, "and goes back only when the pointer goes back");
    }

    #[test]
    fn moving_the_pointer_right_never_moves_a_tab_left() {
        let widths = [80., 140., 60., 170., 100.];
        for dragged in 0..widths.len() {
            let slots: Vec<usize> = (0..600).map(|x| tab_slot(&widths, dragged, x as f32)).collect();
            assert!(slots.windows(2).all(|w| w[0] <= w[1]), "slots grow with x for tab {dragged}");
            assert_eq!((slots[0], *slots.last().unwrap()), (0, widths.len() - 1), "from the first to the last place");
        }
    }

    #[test]
    fn a_lone_tab_stays_put() {
        assert_eq!(tab_slot(&[120.], 0, 500.), 0);
        assert_eq!(tab_slot(&[], 0, 10.), 0);
    }
}
