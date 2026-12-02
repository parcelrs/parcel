//! The Disk page: how full the disk is, what developer tools have left behind (global caches, each project's
//! build output) and cleaning it after a confirmation. Scanning and deleting live in `crate::cleanup`.
use super::*;
use super::theme::Palette;
use super::view::{Tipped as _, bar_button_tip, hover_action};
use crate::cleanup::{self, Disk, Event, Item, Section, Wipe};
use crate::transfer::{human_size, human_time};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

struct Row { item: Item, size: Option<u64>, used: Option<SystemTime>, measured: bool, cleaning: bool, error: Option<String> }

/// The page's state, one per workspace (its tab is reused). The scan starts when the page is first shown and
/// stops when the tab closes.
pub struct DiskView {
    home: PathBuf,
    /// The workspace's projects: (name, folder).
    roots: Vec<(String, PathBuf)>,
    disk: Option<Disk>,
    rows: Vec<Row>,
    /// Whether each section has been listed (sizes may still be coming).
    listed: [bool; 2],
    selected: HashSet<String>,
    cancel: Arc<AtomicBool>,
    generation: u64,
    started: bool,
}

impl Drop for DiskView { fn drop(&mut self) { self.cancel.store(true, Ordering::Relaxed); } }

fn index(s: Section) -> usize { match s { Section::Caches => 0, Section::Projects => 1 } }

impl DiskView {
    pub(crate) fn new(roots: Vec<(String, PathBuf)>) -> Self {
        Self { home: dirs::home_dir().unwrap_or_default(), roots, disk: None, rows: vec![], listed: [false; 2], selected: HashSet::new(), cancel: Arc::new(AtomicBool::new(false)), generation: 0, started: false }
    }

    /// The workspace's projects changed: their build output is looked for again.
    pub(crate) fn set_roots(&mut self, roots: Vec<(String, PathBuf)>, cx: &mut Context<Self>) {
        if roots == self.roots { return; }
        self.roots = roots;
        if self.started { self.scan(cx); }
    }

    fn scanning(&self) -> bool { !self.listed.iter().all(|l| *l) || self.rows.iter().any(|r| !r.measured) }

    /// Starts over: the disk, the caches and the projects, sizes arriving as each one is measured.
    fn scan(&mut self, cx: &mut Context<Self>) {
        if self.rows.iter().any(|r| r.cleaning) { return; }
        self.cancel.store(true, Ordering::Relaxed);
        let cancel = Arc::new(AtomicBool::new(false));
        self.cancel = cancel.clone();
        self.started = true;
        self.generation += 1;
        self.rows.clear();
        self.selected.clear();
        self.listed = [false; 2];
        let generation = self.generation;
        let rx = cleanup::scan(self.home.clone(), self.roots.clone(), cancel.clone());
        cx.notify();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let mut events = vec![];
            let closed = loop {
                match rx.try_recv() {
                    Ok(e) => events.push(e),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break false,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => break true,
                }
            };
            let live = this.update(cx, |v, cx| {
                if v.generation != generation { return false; }
                if !events.is_empty() { for e in events { v.apply(e); } cx.notify(); }
                true
            }).unwrap_or(false);
            if !live { cancel.store(true, Ordering::Relaxed); break; }
            if closed { break; }
        }).detach();
    }

    fn apply(&mut self, e: Event) {
        match e {
            Event::Disk(d) => self.disk = Some(d),
            Event::Item(item) => if !self.rows.iter().any(|r| r.item.key == item.key) { self.rows.push(Row { item, size: None, used: None, measured: false, cleaning: false, error: None }); },
            Event::Listed(s) => self.listed[index(s)] = true,
            Event::Size(key, size) => if let Some(r) = self.rows.iter_mut().find(|r| r.item.key == key) {
                r.measured = true;
                match size { Ok(s) => { r.size = Some(s.bytes); r.used = s.used; } Err(e) => r.error = Some(e) }
            },
        }
    }

    fn toggle(&mut self, key: &str, cx: &mut Context<Self>) {
        if !self.selected.remove(key) { self.selected.insert(key.to_string()); }
        cx.notify();
    }

    /// Picks every measured row of a section that holds something, or none if all are picked.
    fn toggle_all(&mut self, section: Section, cx: &mut Context<Self>) {
        let keys: Vec<String> = self.rows.iter().filter(|r| r.item.section == section && !r.cleaning && !r.item.needed && r.size.is_some_and(|s| s > 0)).map(|r| r.item.key.clone()).collect();
        if !keys.is_empty() && keys.iter().all(|k| self.selected.contains(k)) { for k in &keys { self.selected.remove(k); } } else { self.selected.extend(keys); }
        cx.notify();
    }

    /// Asks in a side panel before anything is deleted: what goes, how much, and what each tool does to get it back.
    fn confirm(&mut self, keys: Vec<String>, window: &mut Window, cx: &mut Context<Self>) {
        let keys: Vec<String> = keys.into_iter().filter(|k| self.rows.iter().any(|r| &r.item.key == k && !r.cleaning)).collect();
        if keys.is_empty() { return; }
        let view = cx.entity().downgrade();
        let volumes = std::rc::Rc::new(std::cell::Cell::new(false));
        super::dialogs::open_panel(window, cx, move |panel, _, cx| {
            let p = Palette::new(cx.theme());
            let ui = metrics::body();
            let small = metrics::small();
            let Some(v) = view.upgrade() else { return panel };
            let v = v.read(cx);
            let rows: Vec<(Item, Option<u64>)> = keys.iter().filter_map(|k| v.rows.iter().find(|r| &r.item.key == k)).map(|r| (r.item.clone(), r.size)).collect();
            let total: u64 = rows.iter().filter_map(|r| r.1).sum();
            let docker = rows.iter().any(|r| r.0.wipe == Wipe::Docker);
            let title = match rows.as_slice() { [(one, _)] => format!("Clean {}", one.label), _ => format!("Clean {} items", rows.len()) };
            let mut list = v_flex().rounded(px(10.)).border_1().border_color(p.border).overflow_hidden();
            for (i, (item, size)) in rows.iter().enumerate() {
                let how = match &item.wipe {
                    Wipe::Run(bin, args) => format!("Runs {bin} {}. {}", args.join(" "), item.note),
                    Wipe::Docker => format!("Runs docker system prune -af. {}", item.note),
                    Wipe::Simulators => format!("Runs xcrun simctl delete unavailable. {}", item.note),
                    Wipe::Empty => format!("Emptied, the folder stays. {}", item.note),
                    Wipe::Remove => item.note.clone(),
                };
                list = list.child(v_flex().px_3().py_2().gap_0p5().when(i > 0, |d| d.border_t_1().border_color(p.border))
                    .child(h_flex().gap_2().text_size(px(ui))
                        .child(div().flex_1().min_w_0().truncate().text_color(p.text).child(item.label.clone()))
                        .child(div().flex_shrink_0().text_color(p.muted).child(size.map(human_size).unwrap_or_else(|| "—".into()))))
                    .child(div().truncate().text_size(px(small)).text_color(p.faint).child(item.detail.clone()))
                    .child(div().text_size(px(small)).text_color(if item.needed { p.warning } else { p.muted }).child(how)));
            }
            let option = docker.then(|| {
                let cell = volumes.clone();
                let on = cell.get();
                h_flex().id("disk-docker-volumes").gap_2().items_start().cursor_pointer()
                    .child(div().mt(px(2.)).child(tick(on, &p)))
                    .child(v_flex().child(div().text_size(px(ui)).text_color(p.text).child("Also remove unused volumes"))
                        .child(div().text_size(px(small)).text_color(p.warning).child("Data in volumes no container uses is lost.")))
                    .on_click(move |_, w, _| { cell.set(!cell.get()); w.refresh(); })
            });
            let (view, keys, volumes) = (view.clone(), keys.clone(), volumes.clone());
            panel.title(metrics::heading(title)).size(px(420.))
                .child(div().text_size(px(ui)).text_color(p.muted).child("Deleted for good, not moved to the Trash."))
                .child(list)
                .children(option)
                .footer(h_flex().w_full().justify_end().child(metrics::button("disk-clean-ok").danger().label(format!("Clean {}", human_size(total)))
                    .on_click(move |_, w, cx| {
                        super::dialogs::close_panel(w, cx);
                        let _ = view.update(cx, |v, cx| v.clean(keys.clone(), volumes.get(), cx));
                    })))
        });
    }

    /// Cleans the rows one after another in the background; each shows its new size, and a toast sums it up.
    fn clean(&mut self, keys: Vec<String>, volumes: bool, cx: &mut Context<Self>) {
        let mut items = vec![];
        for r in self.rows.iter_mut().filter(|r| keys.contains(&r.item.key) && !r.cleaning) { r.cleaning = true; r.error = None; items.push(r.item.clone()); }
        for k in &keys { self.selected.remove(k); }
        if items.is_empty() { return; }
        let home = self.home.clone();
        let roots: Vec<PathBuf> = self.roots.iter().map(|r| r.1.clone()).collect();
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (mut freed, mut failed) = (0u64, Vec::<String>::new());
            for item in items {
                let key = item.key.clone();
                let (home, roots) = (home.clone(), roots.clone());
                let done = cx.background_spawn(async move { cleanup::clean(&item, &home, &roots, volumes) }).await;
                freed += done.freed;
                if let Some(e) = done.errors.first() { failed.push(e.clone()); }
                let _ = this.update(cx, |v, cx| {
                    if let Some(r) = v.rows.iter_mut().find(|r| r.item.key == key) {
                        r.cleaning = false;
                        r.measured = true;
                        r.size = Some(done.left.bytes);
                        r.used = done.left.used;
                        r.error = done.errors.first().cloned();
                    }
                    cx.notify();
                });
            }
            let msg = match failed.as_slice() {
                [] => format!("Freed {}", human_size(freed)),
                [one] => format!("Freed {}. One item could not be cleaned: {one}", human_size(freed)),
                [first, ..] => format!("Freed {}. {} items could not be cleaned: {first}", human_size(freed), failed.len()),
            };
            let _ = cx.update(|cx| crate::ui::toast(msg, cx));
        }).detach();
    }

    /// One section: its rows by size, a box to pick them all, and its total.
    fn section(&self, section: Section, title: &str, empty: &str, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let (ui, small) = (metrics::body(), metrics::small());
        let mut rows: Vec<&Row> = self.rows.iter().filter(|r| r.item.section == section).collect();
        rows.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)).then(b.measured.cmp(&a.measured)).then_with(|| a.item.label.cmp(&b.item.label)));
        let total: u64 = rows.iter().filter_map(|r| r.size).sum();
        let busy = !self.listed[index(section)] || rows.iter().any(|r| !r.measured || r.cleaning);
        let pickable: Vec<&&Row> = rows.iter().filter(|r| !r.cleaning && !r.item.needed && r.size.is_some_and(|s| s > 0)).collect();
        let all = !pickable.is_empty() && pickable.iter().all(|r| self.selected.contains(&r.item.key));
        let id = match section { Section::Caches => "caches", Section::Projects => "projects" };
        let header = h_flex().h(px(40.)).px_4().gap_3()
            .child(div().id(SharedString::from(format!("disk-all-{id}"))).flex_shrink_0().when(pickable.is_empty(), |d| d.opacity(0.35))
                .when(!pickable.is_empty(), |d| d.cursor_pointer().tip(if all { "Pick none" } else { "Pick all" }).on_click(cx.listener(move |v, _, _, cx| v.toggle_all(section, cx))))
                .child(tick(all, p)))
            .child(div().text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title.to_string()))
            .child(div().text_size(px(small)).text_color(p.faint).child(rows.len().to_string()))
            .child(div().flex_1())
            .when(busy, |d| d.child(super::icons::spinner(12., p.icon)))
            .child(div().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(human_size(total)));
        let mut list = v_flex().rounded(px(12.)).border_1().border_color(p.border).overflow_hidden().child(header);
        if rows.is_empty() && self.listed[index(section)] {
            list = list.child(div().px_4().py_3().border_t_1().border_color(p.border).text_size(px(small)).text_color(p.faint).child(empty.to_string()));
        }
        // Hover-only actions fade into the hovered row's background.
        let ground = { let mut c = p.card.blend(p.hover); c.a = 1.; c };
        for r in rows {
            let key = r.item.key.clone();
            let on = self.selected.contains(&key);
            let size: AnyElement = if r.cleaning || !r.measured { super::icons::spinner(12., p.icon).into_any_element() }
                else { div().text_size(px(ui)).text_color(if r.size == Some(0) { p.faint } else { p.text }).child(r.size.map(human_size).unwrap_or_else(|| "—".into())).into_any_element() };
            let when = if r.cleaning { "Cleaning…".to_string() } else { r.used.map(human_time).unwrap_or_default() };
            let (detail, detail_color) = match &r.error { Some(e) => (e.clone(), p.warning), None => (r.item.detail.clone(), p.faint) };
            let (k1, k2) = (key.clone(), key.clone());
            let row = h_flex().id(SharedString::from(format!("disk-row-{key}"))).group("disk-row").relative().px_4().h(px(46.)).gap_3()
                .border_t_1().border_color(p.border)
                .when(on, |d| d.bg(p.hover))
                .when(!r.cleaning, |d| d.cursor_pointer().hover(|d| d.bg(p.hover)).on_click(cx.listener(move |v, _, _, cx| v.toggle(&k1, cx))))
                .when(r.cleaning, |d| d.opacity(0.6))
                .child(tick(on, p))
                .child(v_flex().flex_1().min_w_0()
                    .child(h_flex().gap_2().min_w_0()
                        .child(div().id(SharedString::from(format!("disk-name-{key}"))).min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(r.item.label.clone()).tip(r.item.note.clone()))
                        .when(r.item.needed, |d| d.child(div().flex_shrink_0().px_1p5().rounded(px(4.)).bg(p.warning.opacity(0.14)).text_size(px(metrics::caption())).text_color(p.warning).child("needed to run"))))
                    .child(div().truncate().text_size(px(small)).text_color(detail_color).child(detail)))
                .child(div().w(px(110.)).flex_shrink_0().text_size(px(small)).text_color(p.muted).child(when))
                .child(h_flex().w(px(76.)).flex_shrink_0().justify_end().child(size))
                .when(!r.cleaning && r.measured, |d| d.child(h_flex().absolute().top_0().bottom_0().right_0().pl(px(28.)).pr_4().items_center()
                    .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.4)))
                    .opacity(0.).group_hover("disk-row", |s| s.opacity(1.))
                    .child(hover_action(SharedString::from(format!("disk-clean-{key}")), IconName::Trash, "Clean", p, cx.listener(move |v, _, w, cx| v.confirm(vec![k2.clone()], w, cx))))));
            list = list.child(row);
        }
        list.into_any_element()
    }
}

/// A row's box, ticked or not (drawn only; the row takes the click).
fn tick(on: bool, p: &Palette) -> Div {
    div().size(px(14.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(4.)).border_1()
        .when(on, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(10.)).text_color(gpui::white())))
        .when(!on, |d| d.border_color(p.border_strong))
}

impl Render for DiskView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.started { self.scan(cx); }
        let p = Palette::new(cx.theme());
        let (ui, small) = (metrics::body(), metrics::small());
        let scanning = self.scanning();
        let reclaim: u64 = self.rows.iter().filter(|r| !r.item.needed).filter_map(|r| r.size).sum();

        // The disk: free space, a bar of what's used with what could be freed at its end.
        let (headline, sub, used, freeable) = match self.disk {
            Some(d) if d.total > 0 => {
                let used = d.total.saturating_sub(d.free);
                (format!("{} free", human_size(d.free)), format!("{} used of {}", human_size(used), human_size(d.total)),
                    used as f32 / d.total as f32, (reclaim.min(used) as f32 / d.total as f32))
            }
            _ => ("Disk".to_string(), if scanning { "Reading the disk…".to_string() } else { "Couldn't read the disk's size".to_string() }, 0., 0.),
        };
        let bar_color = if used > 0.92 { p.danger } else if used > 0.82 { p.warning } else { p.text.opacity(0.7) };
        let status = if scanning {
            h_flex().gap_2().text_size(px(small)).text_color(p.muted).child(super::icons::spinner(12., p.icon)).child("Scanning…").into_any_element()
        } else {
            h_flex().gap_1().text_size(px(ui)).text_color(p.muted)
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.success).child(human_size(reclaim))).child("reclaimable").into_any_element()
        };
        let header = v_flex().p_4().gap_3().rounded(px(12.)).border_1().border_color(p.border)
            .child(h_flex().gap_3()
                .child(div().size(px(36.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(9.)).bg(p.hover_strong)
                    .child(Icon::new(IconName::HardDrive).size(px(18.)).text_color(p.icon)))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(ui + 6.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(headline))
                    .child(div().truncate().text_size(px(small)).text_color(p.muted).child(sub)))
                .child(status)
                .child(bar_button_tip("disk-rescan", IconName::RefreshCw, "Scan again", &p, cx.listener(|v, _, _, cx| v.scan(cx)))))
            .child(h_flex().h(px(6.)).w_full().rounded_full().overflow_hidden().bg(p.hover_strong)
                .child(div().h_full().bg(bar_color).w(relative((used - freeable).clamp(0., 1.))))
                .child(div().h_full().bg(p.success.opacity(0.7)).w(relative(freeable.clamp(0., 1.)))));

        let picked: Vec<String> = self.rows.iter().filter(|r| self.selected.contains(&r.item.key) && !r.cleaning).map(|r| r.item.key.clone()).collect();
        let picked_size: u64 = self.rows.iter().filter(|r| picked.contains(&r.item.key)).filter_map(|r| r.size).sum();
        let n = picked.len();
        let footer = h_flex().gap_3()
            .child(div().flex_1().min_w_0().text_size(px(small)).text_color(p.faint)
                .child(if n == 0 { "Pick rows to clean several at once. Nothing is deleted without asking.".to_string() } else { format!("{n} picked · deleted for good, not moved to the Trash") }))
            .child(metrics::button("disk-clean-picked").primary().disabled(n == 0).label(format!("Clean selected ({})", human_size(picked_size)))
                .on_click(cx.listener(move |v, _, w, cx| v.confirm(picked.clone(), w, cx))));

        let no_projects = if self.roots.is_empty() { "Open a project to look for its build output." } else { "No build output found in this workspace's projects." };
        div().id("disk-scroll").flex_1().min_h_0().size_full().overflow_y_scroll().overflow_x_hidden().child(v_flex().w_full().min_w_0().max_w(px(1000.)).mx_auto().p_6().gap_4()
            .child(header)
            .child(self.section(Section::Caches, "Developer caches", "No developer caches found.", &p, cx))
            .child(self.section(Section::Projects, "Project build output", no_projects, &p, cx))
            .child(footer))
    }
}

impl Workspace {
    /// The Disk page, as one tab reused like Goals.
    pub(crate) fn open_disk(&mut self, cx: &mut Context<Self>) {
        self.welcome_open = false;
        self.settings_page = None;
        let roots: Vec<(String, PathBuf)> = self.projects.iter().map(|p| (p.name.clone(), p.root.clone())).collect();
        match self.tabs.iter().find_map(|t| match &t.kind { TabKind::Disk(d) => Some((t.id, d.clone())), _ => None }) {
            Some((id, view)) => {
                view.update(cx, |v, cx| v.set_roots(roots, cx));
                self.active_tab = Some(id);
            }
            None => {
                let id = self.next_id;
                self.next_id += 1;
                let view = cx.new(|_| DiskView::new(roots));
                self.tabs.push(Tab { id, kind: TabKind::Disk(view) });
                self.active_tab = Some(id);
            }
        }
        self.reveal_tab.set(true);
        cx.notify();
    }
}
