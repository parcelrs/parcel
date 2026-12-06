//! Full-page settings: categories on the left, grouped rows on the right.
//! The Connections page doubles as the connection manager for project-independent connections.
use super::metrics;
use super::{Workspace, dialogs, form, theme::Palette};
use crate::config::{self, Connection};
use crate::store::Settings;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex, input::{Input, InputEvent, InputState}};
use gpui_kit_assets::IconName;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Copy, PartialEq)]
enum Page { General, Workspaces, Appearance, Panels, Terminal, Actions, Notifications, Connections, Phone, Updates, Keyboard, About }

const PAGES: [(Page, &str, IconName); 12] = [
    (Page::General, "General", IconName::Settings),
    (Page::Workspaces, "Workspaces", IconName::LayoutGrid),
    (Page::Appearance, "Appearance", IconName::Palette),
    (Page::Panels, "Panels", IconName::PanelLeft),
    (Page::Terminal, "Terminal", IconName::SquareTerminal),
    (Page::Actions, "Actions", IconName::Route),
    (Page::Notifications, "Notifications", IconName::Bell),
    (Page::Connections, "Connections", IconName::Server),
    (Page::Phone, "Phone", IconName::Smartphone),
    (Page::Updates, "Updates", IconName::ArrowDownToLine),
    (Page::Keyboard, "Keyboard", IconName::Keyboard),
    (Page::About, "About", IconName::Info),
];

pub struct SettingsPage {
    workspace: WeakEntity<Workspace>,
    page: Page,
    settings: Settings,
    shell: Entity<InputState>,
    terminal_font: Entity<InputState>,
    relay: Entity<InputState>,
    confirm_delete: Option<usize>,
    /// The Mac's password dialog for Keep awake is open: its switch waits.
    awake_busy: bool,
    /// The workspace whose icon picker is open in its card ("local:id").
    icon_for: Option<String>,
    /// The ship step shown in Actions' "Route selected action" card (index in `store::ACTIONS`).
    route_action: usize,
    scroll: ScrollHandle,
    /// Each workspace card's height and its header's, as last drawn (the cards fold while one is dragged).
    card_sizes: Rc<RefCell<HashMap<String, (f32, f32)>>>,
    /// While a workspace is dragged: its id and the padding above the cards that keeps it under the pointer
    /// (what folding the cards above took away, less what scrolling could give back).
    drag_anchor: Option<(String, f32)>,
}

impl SettingsPage {
    pub fn create(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) -> Entity<Self> {
        let weak = cx.entity().downgrade();
        let this = cx.entity();
        let settings = ws.settings().clone();
        cx.new(|cx| {
            // Drawn again when the workspace changes: a drag (cards fold, rows move) and a new order show at once.
            cx.observe(&this, |_, _, cx| cx.notify()).detach();
            let shell = cx.new(|cx| InputState::new(window, cx).placeholder("Login shell").default_value(settings.shell.clone()));
            let terminal_font = cx.new(|cx| InputState::new(window, cx).placeholder("Menlo").default_value(settings.terminal_font_family.clone()));
            let relay = cx.new(|cx| InputState::new(window, cx).placeholder("wss://relay.example.com").default_value(settings.relay_url.clone()));
            for (input, set) in [(shell.clone(), (|s: &mut Settings, v: String| s.shell = v) as fn(&mut Settings, String)), (terminal_font.clone(), |s: &mut Settings, v: String| s.terminal_font_family = v), (relay.clone(), |s: &mut Settings, v: String| s.relay_url = v)] {
                cx.subscribe_in(&input, window, move |view: &mut SettingsPage, input, ev: &InputEvent, window, cx| {
                    if matches!(ev, InputEvent::Change) { let v = input.read(cx).value().to_string(); view.update(|s| set(s, v), window, cx); }
                }).detach();
            }
            SettingsPage { workspace: weak, page: Page::General, settings, shell, terminal_font, relay, confirm_delete: None, awake_busy: false, icon_for: None, route_action: 0, scroll: ScrollHandle::new(), card_sizes: Default::default(), drag_anchor: None }
        })
    }

    /// Keep awake: off at once; on at once when allowed before, else after the system asks for the Mac's password
    /// once (it can't be asked from the phone).
    fn toggle_keep_awake(&mut self, cx: &mut Context<Self>) {
        let Some(ws) = self.workspace.upgrade() else { return };
        if ws.read(cx).settings().keep_awake { ws.update(cx, |ws, cx| ws.set_keep_awake(false, cx)); return; }
        if crate::awake::ready() { ws.update(cx, |ws, cx| ws.set_keep_awake(true, cx)); return; }
        self.awake_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { crate::awake::allow() }).await;
            let _ = this.update(cx, |v, cx| {
                v.awake_busy = false;
                match result {
                    Ok(()) => { if let Some(ws) = v.workspace.upgrade() { ws.update(cx, |ws, cx| ws.set_keep_awake(true, cx)); } }
                    Err(e) if crate::awake::cancelled(&e) => {}
                    Err(e) => { eprintln!("keep awake: {e:#}"); crate::ui::toast("Could not set it up: nothing was changed on your Mac", cx); }
                }
                cx.notify();
            });
        }).detach();
    }

    /// Takes the permission away again (the password once more) and switches Keep awake off.
    fn forget_keep_awake(&mut self, cx: &mut Context<Self>) {
        if let Some(ws) = self.workspace.upgrade() { ws.update(cx, |ws, cx| ws.set_keep_awake(false, cx)); }
        self.awake_busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_spawn(async { crate::awake::forget() }).await;
            let _ = this.update(cx, |v, cx| {
                v.awake_busy = false;
                if let Err(e) = result { if !crate::awake::cancelled(&e) { eprintln!("keep awake: {e:#}"); crate::ui::toast("Could not remove it: it is still allowed", cx); } }
                cx.notify();
            });
        }).detach();
    }

    fn update(&mut self, f: impl FnOnce(&mut Settings), window: &mut Window, cx: &mut Context<Self>) {
        // Keep awake is switched by the phone too, and by its own handlers below: it stays what the Mac has.
        if let Some(ws) = self.workspace.upgrade() { self.settings.keep_awake = ws.read(cx).settings().keep_awake; }
        f(&mut self.settings);
        let s = self.settings.clone();
        let _ = self.workspace.update(cx, |ws, cx| ws.apply_settings(s, window, cx));
        cx.notify();
    }

}

fn group(title: &str, p: &Palette) -> Div {
    v_flex().gap_2()
        .child(div().px_1().text_size(px(metrics::small())).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(title.to_string()))
}

fn rows(p: &Palette) -> Div { v_flex().rounded(px(10.)).border_1().border_color(p.border).bg(p.card) }

fn row(first: bool, label: &str, hint: &str, control: impl IntoElement, p: &Palette) -> Div {
    h_flex().px_3().py_2p5().gap_3().when(!first, |d| d.border_t_1().border_color(p.border))
        .child(v_flex().flex_1().min_w_0().gap_0p5()
            .child(div().text_size(px(metrics::body())).text_color(p.text).child(label.to_string()))
            .when(!hint.is_empty(), |d| d.child(div().text_size(px(metrics::small())).text_color(p.faint).child(hint.to_string()))))
        .child(control)
}

fn toggle(id: &'static str, on: bool, enabled: bool, p: &Palette, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).w(px(34.)).h(px(20.)).rounded_full().p(px(2.)).flex_shrink_0().bg(if on { p.accent } else { p.hover_strong })
        .when(!enabled, |d| d.opacity(0.45)).when(enabled, |d| d.cursor_pointer().on_click(f))
        .child(div().size(px(16.)).rounded_full().bg(gpui::white()).shadow_xs().when(on, |d| d.ml(px(14.))))
}

impl Render for SettingsPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        let (nav_w, nav_hidden) = self.workspace.upgrade().map(|ws| { let ws = ws.read(cx); (ws.left_w(), ws.state.layout.left_hidden) }).unwrap_or((px(240.), false));
        // Laid out like the app's sidebar: same width, same rows, on the window background.
        let mut nav = v_flex().w(nav_w).flex_shrink_0().h_full().px_2().gap(px(2.))
            // A plain section label, like the sidebar's "Projects": not a row, nothing to click.
            .child(h_flex().h(px(30.)).px_2p5().text_size(px(metrics::small())).font_weight(FontWeight::MEDIUM).text_color(p.faint).child("Settings"));
        for (page, label, icon) in PAGES {
            let active = self.page == page;
            nav = nav.child(h_flex().id(label).h(px(34.)).px_2p5().gap_2p5().rounded(px(9.)).cursor_pointer()
                .when(active, |d| d.bg(p.row_active)).when(!active, |d| d.hover(|d| d.bg(p.row_hover)))
                .child(Icon::new(icon).size(px(15.)).text_color(if active { p.text } else { p.icon }))
                .child(div().text_size(px(metrics::body())).font_weight(if active { FontWeight::MEDIUM } else { FontWeight::NORMAL }).text_color(if active { p.text } else { p.muted }).child(label))
                .on_click(cx.listener(move |v, _, _, cx| { v.page = page; cx.notify(); })));
        }
        let title = PAGES.iter().find(|(pg, ..)| *pg == self.page).map(|(_, l, _)| *l).unwrap_or_default();
        let content = match self.page {
            Page::General => self.general(&p, window, cx).into_any_element(),
            Page::Appearance => self.appearance(&p, cx).into_any_element(),
            Page::Panels => self.panels(&p, cx).into_any_element(),
            Page::Terminal => self.terminal(&p, cx).into_any_element(),
            Page::Actions => self.actions(&p, window, cx).into_any_element(),
            Page::Notifications => self.notifications(&p, cx).into_any_element(),
            Page::Connections => self.connections(&p, cx).into_any_element(),
            Page::Workspaces => self.workspaces(&p, cx).into_any_element(),
            Page::Phone => self.phone(&p, cx).into_any_element(),
            Page::Updates => self.updates(&p, cx).into_any_element(),
            Page::Keyboard => keyboard(&p).into_any_element(),
            Page::About => about(&p, cx).into_any_element(),
        };
        h_flex().size_full().items_start()
            // The title bar's sidebar button shows and hides the categories, like the project list.
            .when(!nav_hidden, |d| d.child(nav).child(div().w(px(4.)).flex_shrink_0()))
            .when(nav_hidden, |d| d.pl_2())
            .child(super::view::card(&p).flex_1().min_w_0().h_full().mr_2().child(div().id("settings-scroll").size_full().overflow_y_scroll().overflow_x_hidden().track_scroll(&self.scroll).child(
                v_flex().w_full().max_w(px(680.)).mx_auto().px_6().py_5().gap_4()
                    // Breadcrumb: Settings › Page. "Settings" goes back to General.
                    .child(h_flex().gap_1p5().items_center()
                        .child(div().id("crumb-settings").px_1().rounded(px(5.)).cursor_pointer().text_size(px(metrics::body() + 1.)).text_color(p.muted).hover(|d| d.text_color(p.text).bg(p.hover))
                            .child("Settings").on_click(cx.listener(|v, _, _, cx| { v.page = Page::General; cx.notify(); })))
                        .child(Icon::new(IconName::ChevronRight).size(px(13.)).text_color(p.faint))
                        .child(div().flex_1().text_size(px(metrics::body() + 1.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(super::view::swap_in(&format!("settings-title-{title}"), div().child(title))))
                        .child(div().id("close-settings").size(px(28.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                            .child(Icon::new(IconName::X).size(px(15.)).text_color(p.icon))
                            .on_click(cx.listener(|v, _, w, cx| { let _ = v.workspace.update(cx, |ws, cx| ws.toggle_settings(w, cx)); }))))
                    // Each page eases in as it opens: a short rise and fade, like the app's popovers.
                    .child(div().child(content).with_animation(ElementId::Name(format!("settings-page-{title}").into()),
                        Animation::new(std::time::Duration::from_millis(260)).with_easing(|t| 1. - (1. - t).powi(3)),
                        |d, t| d.opacity(t).relative().top(px(10. * (1. - t))))))))
    }
}

impl SettingsPage {
    /// Parcel's own workspaces: name, icon, order and folders.
    fn workspaces(&mut self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ws) = self.workspace.upgrade() else { return div().into_any_element() };
        // In the order shown while one is dragged (the others make way), else the saved one.
        let (list, active) = { let w = ws.read(cx);
            let ids = w.drag_preview("ws:local", w.state.workspaces.iter().map(|x| x.id.clone()).collect());
            (ids.iter().filter_map(|id| w.state.workspaces.iter().find(|x| &x.id == id).cloned()).collect::<Vec<_>>(), w.ws_choice.clone()) };
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        // While a workspace is dragged, every card shows only its header. The cards above the one in hand
        // fold too, which would pull it up from under the pointer: the view scrolls up by as much, and what
        // scrolling can't give back pads the list on top. Dropping it undoes both, so it stays where it was let go.
        let sizes = self.card_sizes.clone();
        let fold_above = |id: &str| -> f32 { let s = sizes.borrow(); list.iter().take_while(|w| w.id != id).map(|w| s.get(&w.id).map(|&(full, head)| (full - head).max(0.)).unwrap_or(0.)).sum() };
        let dragged = ws.read(cx).dragged_workspace();
        let folded = dragged.is_some();
        match (&dragged, self.drag_anchor.take()) {
            (Some(id), None) => {
                let shrink = fold_above(id);
                let off = self.scroll.offset();
                let scrolled = (-f32::from(off.y)).clamp(0., shrink);
                self.scroll.set_offset(point(off.x, off.y + px(scrolled)));
                self.drag_anchor = Some((id.clone(), shrink - scrolled));
            }
            (Some(_), Some(a)) => self.drag_anchor = Some(a),
            (None, Some((id, spacer))) => {
                let off = self.scroll.offset();
                self.scroll.set_offset(point(off.x, (off.y - px(fold_above(&id)) + px(spacer)).min(px(0.))));
            }
            (None, None) => {}
        }
        let spacer = self.drag_anchor.as_ref().map(|a| a.1).unwrap_or(0.);
        // A folded card is its header plus the border; rows glide by that and the gap.
        let step = dragged.as_deref().and_then(|id| sizes.borrow().get(id).map(|s| s.1)).filter(|h| *h > 0.).unwrap_or(52.) + 18.;
        let measure = |key: String, head: bool| { let sizes = sizes.clone(); canvas(move |b, _, _| {
            let h = f32::from(b.size.height);
            let mut s = sizes.borrow_mut();
            let e = s.entry(key.clone()).or_insert((0., 0.));
            if head { e.1 = h; } else { e.0 = h; }
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() };
        let mut out = v_flex().gap_4()
            .child(div().text_size(px(metrics::small())).text_color(p.muted).child("A workspace is a set of project folders. Switch between them from the icon above the project list, or swipe the list with two fingers."));
        let mut cards = v_flex().gap_4().pt(px(spacer));
        if list.is_empty() {
            cards = cards.child(rows(p).child(row(true, "No workspaces yet", "Create one and add the folders you work on together.", div(), p)));
        }
        for w in list.into_iter() {
            let glide = ws.read(cx).slide(&w.id);
            let is_active = active.as_deref() == Some(&format!("local:{}", w.id));
            let id = w.id.clone();
            let (i1, i4, i5, i6, i7) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
            let (name, icon) = (w.name.clone(), w.icon.clone());
            let icon_el = match &w.icon { Some(e) => div().text_size(px(18.)).child(e.clone()).into_any_element(), None => Icon::new(IconName::LayoutGrid).size(px(17.)).text_color(p.icon).into_any_element() };
            // Drag a workspace by its row to reorder; the handle shows on hover.
            let mut card = rows(p).relative().top(px(glide * step)).when(ws.read(cx).is_dragged(&w.id), |d| d.border_color(p.border_strong))
                // Measured unfolded only, so the fold knows how much each card gave up.
                .when(!folded, |d| d.child(measure(id.clone(), false)))
                .child(super::reorder::draggable(h_flex().id(SharedString::from(format!("wsrow-{id}"))), super::reorder::DragKind::Workspace(id.clone()), w.name.clone(), p, self.workspace.clone())
                    .group("ws-row").relative().cursor_grab().px_3().pl(px(24.)).py_2p5().gap_3()
                    .child(measure(id.clone(), true))
                    .child(div().absolute().left(px(7.)).top_0().bottom_0().flex().items_center().opacity(0.5).group_hover("ws-row", |s| s.opacity(1.))
                        .cursor_grab().child(Icon::new(IconName::GripVertical).size(px(12.)).text_color(p.faint)))
                    .child(div().id(SharedString::from(format!("wsi-{id}"))).size(px(32.)).flex_shrink_0().rounded(px(8.)).bg(p.hover).flex().items_center().justify_center().cursor_pointer().hover(|d| d.bg(p.hover_strong))
                        .child(icon_el)
                        .on_click(cx.listener(move |v, _, _, cx| { let k = format!("local:{}", i1); v.icon_for = if v.icon_for.as_ref() == Some(&k) { None } else { Some(k) }; cx.notify(); })))
                    .child(v_flex().flex_1().min_w_0()
                        .child(h_flex().gap_2().child(div().text_size(px(metrics::body() + 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).truncate().child(w.name.clone()))
                            .when(is_active, |d| d.child(div().px_1p5().rounded(px(4.)).bg(p.hover_strong).text_size(px(metrics::caption())).text_color(p.muted).child("Active"))))
                        .child(div().text_size(px(metrics::small())).text_color(p.faint).child(format!("{} folder{}", w.folders.len(), if w.folders.len() == 1 { "" } else { "s" }))))
                    .child(ghost_button(SharedString::from(format!("wsr-{id}")), "Rename", p).on_click(cx.listener(move |v, _, w, cx| { let (id, n) = (i4.clone(), name.clone()); let _ = v.workspace.update(cx, |ws, cx| dialogs::prompt(ws, "Rename workspace", String::new(), n, "Rename", move |ws, v, cx| ws.rename_workspace(&id, v, cx), w, cx)); })))
                    .when(!is_active, |d| d.child(small_button(SharedString::from(format!("wso-{id}")), "Open", p).on_click(cx.listener(move |v, _, w, cx| { let id = i5.clone(); let _ = v.workspace.update(cx, |ws, cx| { ws.choose_workspace(Some(format!("local:{id}")), cx); ws.toggle_settings(w, cx); }); })))));
            if self.icon_for.as_deref() == Some(format!("local:{id}").as_str()) { card = card.child(self.icon_grid(format!("local:{id}"), icon.is_some(), p, cx)); }
            let order: Vec<usize> = ws.read(cx).drag_preview(&format!("folder:{}", w.id), (0..w.folders.len()).map(|i| format!("{}:{i}", w.id)).collect()).iter().filter_map(|k| k.rsplit(':').next()?.parse().ok()).collect();
            for (k, folder) in order.into_iter().filter_map(|k| w.folders.get(k).map(|f| (k, f))).filter(|_| !folded) {
                let fkey = format!("{}:{k}", w.id);
                let fglide = ws.read(cx).slide(&fkey);
                let (f, wid) = (folder.clone(), id.clone());
                card = card.child(super::reorder::draggable(h_flex().id(SharedString::from(format!("wsfold-{id}-{k}"))), super::reorder::DragKind::Folder(id.clone(), k), folder.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), p, self.workspace.clone())
                    .group("ws-folder").relative().cursor_grab().top(px(fglide * 35.)).when(ws.read(cx).is_dragged(&fkey), |d| d.bg(p.row_active)).pl(px(24.))
                    .child(div().absolute().left(px(7.)).top_0().bottom_0().flex().items_center().opacity(0.5).group_hover("ws-folder", |s| s.opacity(1.))
                        .cursor_grab().child(Icon::new(IconName::GripVertical).size(px(12.)).text_color(p.faint)))
                    .px_3().pl(px(24.)).h(px(34.)).gap_2p5().border_t_1().border_color(p.border)
                    .child(Icon::new(IconName::Folder).size(px(14.)).text_color(p.icon))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(metrics::small())).text_color(if folder.is_dir() { p.text } else { p.faint }).child(folder.display().to_string().replacen(&home, "~", 1)))
                    .when(!folder.is_dir(), |d| d.child(div().text_size(px(metrics::caption())).text_color(p.danger).child("missing")))
                    .child(div().id(SharedString::from(format!("wsf-{id}-{k}"))).size(px(22.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().opacity(0.).group_hover("ws-folder", |s| s.opacity(1.)).hover(|d| d.bg(p.hover))
                        .child(Icon::new(IconName::X).size(px(12.)).text_color(p.icon))
                        .on_click(cx.listener(move |v, _, _, cx| { let _ = v.workspace.update(cx, |ws, cx| ws.remove_folder_from(&wid, &f, cx)); }))));
            }
            if folded { cards = cards.child(card); continue; }
            card = card.child(h_flex().px_3().py_2().gap_2().border_t_1().border_color(p.border)
                .child(small_button(SharedString::from(format!("wsa-{id}")), "Add folders…", p).on_click(cx.listener(move |v, _, _, cx| { let id = i6.clone(); let _ = v.workspace.update(cx, |ws, cx| ws.add_folders_to(id, cx)); })))
                .child(div().flex_1())
                .child(ghost_button(SharedString::from(format!("wsx-{id}")), "Delete workspace", p).on_click(cx.listener(move |v, _, w, cx| {
                    let id = i7.clone();
                    let _ = v.workspace.update(cx, |ws, cx| dialogs::confirm_here(ws, "Delete this workspace?".into(), "The folders stay on disk; only the workspace goes.".into(), "Delete", move |ws, _, cx| ws.remove_workspace(&id, cx), w, cx));
                }))));
            cards = cards.child(card);
        }
        out = out.child(cards);
        out = out.child(h_flex().child(small_button("ws-new".into(), "New workspace", p).on_click(cx.listener(|v, _, w, cx| { let _ = v.workspace.update(cx, |ws, cx| dialogs::new_workspace(ws, w, cx)); }))));
        // Projects other apps on this machine know about, picked folder by folder.
        let synced = ws.read(cx).state.imported_sources.iter().any(|k| matches!(k.as_str(), "se" | "local" | "herd" | "valet" | "ddev"));
        out = out.child(v_flex().gap_2().pt_2()
            .child(div().text_size(px(metrics::body())).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Import projects"))
            .child(div().text_size(px(metrics::small())).text_color(p.muted).child("Folders the apps on this Mac know: editors, coding agents, local site managers, super.engineering. Tick what to bring in; each app's list becomes a workspace here. Nothing is changed in those apps."))
            .child(ws.read(cx).import_panel(self.workspace.clone(), p, cx))
            .when(synced, |d| d.child(rows(p).child(row(true, "Keep in sync", "Apps that keep a workspace list of their own (super.engineering, Orca, Local, Herd, DDEV) are read again at launch and every few minutes: projects added there show up, ones removed there go. Folders added here stay.",
                toggle("ws-sync", self.settings.sync_workspaces, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.sync_workspaces = !s.sync_workspaces, w, cx))), p)))));
        out.into_any_element()
    }

    /// A workspace's icon picker, inside its card: emoji, and Default when one is set.
    fn icon_grid(&self, key: String, has_icon: bool, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let set = move |v: &mut Self, icon: Option<String>, key: &str, cx: &mut Context<Self>| {
            let key = key.to_string();
            if let Some(id) = key.strip_prefix("local:") { let _ = v.workspace.update(cx, |ws, cx| ws.set_icon_of(id, icon, cx)); }
            v.icon_for = None;
            cx.notify();
        };
        let mut grid = h_flex().flex_wrap().gap_0p5().px_2().py_2().border_t_1().border_color(p.border);
        for (i, e) in super::view::WORKSPACE_EMOJI.iter().enumerate() {
            let (e, k) = (e.to_string(), key.clone());
            grid = grid.child(div().id(SharedString::from(format!("icon-{key}-{i}"))).size(px(30.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .text_size(px(17.)).child(e.clone()).on_click(cx.listener(move |v, _, _, cx| set(v, Some(e.clone()), &k, cx))));
        }
        if has_icon {
            let k = key.clone();
            grid = grid.child(div().id(SharedString::from(format!("icon-{key}-reset"))).h(px(30.)).px_2().flex().items_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .text_size(px(metrics::small())).text_color(p.muted).child("Default").on_click(cx.listener(move |v, _, _, cx| set(v, None, &k, cx))));
        }
        grid.into_any_element()
    }

    fn general(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        let this = cx.entity().downgrade();
        let deck_scope = metrics::segmented("deck-scope", &["All workspaces", "This workspace"], if s.deck_scope == "workspace" { 1 } else { 0 }, metrics::small(), p, window, cx, move |i, w, cx| {
            let _ = this.update(cx, |v, cx| v.update(|s| s.deck_scope = if i == 1 { "workspace".into() } else { "all".into() }, w, cx));
        });
        // What the Mac has: the phone can switch it while this page is open.
        let keep_awake = self.workspace.upgrade().map(|ws| ws.read(cx).settings().keep_awake).unwrap_or(s.keep_awake);
        v_flex().gap_4()
            // The first-run setup, any time.
            .child(group("Setup", p).child(rows(p)
                .child(row(true, "Set up Parcel", "Projects, servers, the look and your coding agents, step by step.",
                    small_button("open-setup".into(), "Open", p).on_click(cx.listener(|v, _, _, cx| { let _ = v.workspace.update(cx, |ws, cx| { ws.settings_page = None; ws.setup_open = true; cx.notify(); }); })), p))))
            .child(group("Menu bar", p).child(rows(p)
                .child(row(true, "Show dev processes in the menu bar", "Dev servers, watchers, running lint and test checks and the programs using the most memory, one click away.",
                    toggle("menu-bar-servers", s.menu_bar_servers, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.menu_bar_servers = !s.menu_bar_servers, w, cx))), p))))
            // macOS only: the Mac stays awake with the lid closed while agents work (see awake.rs).
            .when(crate::awake::supported(), |d| d.child(group("Sleep", p).child(rows(p)
                .child(row(true, "Keep the Mac awake while agents work", "Closing the lid doesn't stop a working agent, and the Mac sleeps again soon after it finishes. It gets warm, so not in a bag. Asks for your Mac password once (the window says \"osascript\"); the phone can switch it too.",
                    toggle("keep-awake", keep_awake, !self.awake_busy, p, cx.listener(|v, _, _, cx| v.toggle_keep_awake(cx))), p))
                .when(crate::awake::ready(), |d| d.child(row(false, "Allowed without a password", "Parcel can change only the sleep setting, without asking again. Removing it asks for your password once more.",
                    small_button("keep-awake-forget".into(), "Remove", p).when(self.awake_busy, |d| d.opacity(0.45)).when(!self.awake_busy, |d| d.on_click(cx.listener(|v, _, _, cx| v.forget_keep_awake(cx)))), p))))))
            .child(group("Goals", p).child(rows(p)
                .child(row(true, "Open goals at once", "Across projects. Another one can be set once one of them is reached.",
                    stepper("max-goals", s.max_open_goals as f32, |s, d| s.max_open_goals = (s.max_open_goals as f32 + d).clamp(1., 10.) as usize, p, cx), p))
                .child(row(false, "Deck", "Projects with agents running peek out behind the card.", deck_scope, p))
                .child(row(false, "Recent sessions", "How many the agents list's Recent shows, the one used last on top.",
                    stepper("recent-count", s.recent_count as f32, |s, d| s.recent_count = (s.recent_count as f32 + d).clamp(1., 50.) as usize, p, cx), p))))
            .child(group("Data", p).child(rows(p)
                .child(row(true, "Settings folder", &crate::store::dir().display().to_string(), div(), p))))
    }

    fn appearance(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.settings.clone();
        let seg = |id: &'static str, value: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let active = s.theme_mode == value;
            div().id(id).px_3().py_1().rounded(px(6.)).text_size(px(metrics::small())).cursor_pointer()
                .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted))
                .child(label).on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.theme_mode = value.into(), w, cx)))
        };
        v_flex().gap_4()
            .child(group("Theme", p).child(rows(p)
                .child(row(true, "Appearance", "",
                    h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover)
                        .child(seg("t-system", "system", "System", cx)).child(seg("t-light", "light", "Light", cx)).child(seg("t-dark", "dark", "Dark", cx)), p))))
            .child(group("Preview", p).child(theme_preview(p)))
            .child(group("File icons", p).child(rows(p)
                .child(row(true, "Icon theme", &match super::icon_theme::available() { Some(src) => format!("Colorful file and folder icons: {src}."), None => "The icon theme could not be unpacked.".into() },
                    h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover)
                        .child(icon_seg("fi-default", "default", "Default", &s.file_icons, true, p, cx))
                        .child(icon_seg("fi-symbols", "symbols", "Symbols", &s.file_icons, super::icon_theme::available().is_some(), p, cx)), p))
                .child(h_flex().px_3().py_2p5().gap_3().border_t_1().border_color(p.border).flex_wrap()
                    .children(["src", "package.json", "index.ts", "styles.css", "README.md", ".env", "logo.svg"].into_iter().map(|n| {
                        h_flex().gap_1p5().child(super::icons::file_icon_el(n, n == "src", false, 15., p.icon)).child(div().text_size(px(metrics::small())).text_color(p.muted).child(n))
                    })))))
            .child(group("Text", p).child(rows(p)
                .child(row(true, "Interface text size", "Sidebar, tabs, file lists.", stepper("ui-size", s.ui_font_size, |s, d| s.ui_font_size = (s.ui_font_size + d).clamp(11., 18.), p, cx), p))
                .child(h_flex().px_4().py_3().gap_2p5().border_t_1().border_color(p.border)
                    .child(div().size(px(22.)).rounded(px(5.)).bg(p.hover_strong).flex().items_center().justify_center().text_size(px(metrics::caption())).text_color(p.muted).child("A"))
                    .child(v_flex().child(div().text_size(px(s.ui_font_size)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Acme Store"))
                        .child(div().text_size(px(s.ui_font_size - 2.)).text_color(p.faint).child("SFTP · deploy@example.com"))))))
    }

    fn panels(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4().child(group("Sidebars", p).child(rows(p)
            .child(row(true, "Auto-hide sidebars", "Hidden sidebars slide in when the pointer reaches the window edge.",
                toggle("auto-hide", self.settings.auto_hide_sidebars, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.auto_hide_sidebars = !s.auto_hide_sidebars, w, cx))), p))
            .child(row(false, "Resize", "Drag the edge between panels. Double-click it to reset.", div(), p))))
    }

    /// Which system notifications to send. Few by default, and only while Parcel is in the background.
    fn notifications(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let s = &self.settings;
        type Flag = fn(&mut Settings) -> &mut bool;
        let item = |first: bool, id: &'static str, label: &str, hint: &str, on: bool, flag: Flag, cx: &mut Context<Self>|
            row(first, label, hint, toggle(id, on, true, p, cx.listener(move |v, _, w, cx| v.update(|s| { let b = flag(s); *b = !*b; }, w, cx))), p);
        v_flex().gap_4()
            .child(group("Tell me when", p).child(rows(p)
                .child(item(true, "n-waiting", "An agent needs me", "It asks for approval or has a question.", s.notify_waiting, |s| &mut s.notify_waiting, cx))
                .child(item(false, "n-done", "An agent finishes", "A turn that ran for a while; the notification shows what it said last.", s.notify_done, |s| &mut s.notify_done, cx))
                .child(item(false, "n-failed", "A long command fails", "Commands that ran for 30 seconds or more, such as builds and deploys.", s.notify_failed, |s| &mut s.notify_failed, cx))
                .child(item(false, "n-uploads", "An upload or download finishes", "", s.notify_uploads, |s| &mut s.notify_uploads, cx))
                .child(item(false, "n-github", "GitHub has news", "The branch's checks finish, your pull request is reviewed, or someone asks you for a review. Read with the gh CLI.", s.notify_github, |s| &mut s.notify_github, cx))
                .child(item(false, "n-limits", "A plan limit is almost used up", "Once per window, at 90%.", s.notify_limits, |s| &mut s.notify_limits, cx))))
            .child(group("How", p).child(rows(p)
                .child(item(true, "n-background", "Only when Parcel is in the background", "Off: also while Parcel is in front, except for the tab you're looking at.", s.notify_background_only, |s| &mut s.notify_background_only, cx))
                .child(item(false, "n-sound", "Play a sound", "", s.notify_sound, |s| &mut s.notify_sound, cx))
                .child(row(false, "Grouping", "Several at once arrive as one (\"3 agents need you\"), and the same tab notifies at most once a minute. Clicking a notification opens its tab. Focus and Do Not Disturb are respected.", div(), p))))
            .child(group("Preview", p).child(self.notification_preview(p)))
    }

    /// What a notification looks like with these settings: the first kind that's on, and how several at
    /// once arrive as one.
    fn notification_preview(&self, p: &Palette) -> AnyElement {
        let s = &self.settings;
        let sample = [(s.notify_waiting, "Claude Code needs your approval"), (s.notify_done, "Claude Code finished: the tests pass now"), (s.notify_failed, "Failed with status 1 after 2 min"),
            (s.notify_uploads, "Uploaded 12 files to Production"), (s.notify_github, "Checks passed on main"), (s.notify_limits, "Claude weekly limit: 10% left")]
            .into_iter().find(|(on, _)| *on).map(|(_, t)| t);
        let Some(body) = sample else {
            return div().px_4().py_3().text_size(px(metrics::small())).text_color(p.faint).child("Nothing above is on, so Parcel sends no notifications.").into_any_element();
        };
        let icon = std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../../assets/Parcel-128.png").to_vec()));
        let card = |title: &str, text: &str, faint: bool| h_flex().w(px(340.)).p_2p5().gap_2p5().items_start().rounded(px(12.)).bg(p.peek).border_1().border_color(p.border)
            .when(faint, |d| d.opacity(0.6))
            .shadow(super::view::popup_shadow(p))
            .child(img(icon.clone()).size(px(30.)).flex_shrink_0())
            .child(v_flex().flex_1().min_w_0()
                .child(h_flex().child(div().flex_1().text_size(px(metrics::small())).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title.to_string()))
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("now")))
                .child(div().text_size(px(metrics::small())).text_color(p.muted).truncate().child(text.to_string())));
        v_flex().px_4().py_4().gap_2().items_center()
            .child(card("my-app", body, false))
            .when(s.notify_waiting, |d| d.child(card("3 agents need you", "api, web, docs", true)))
            .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(match (s.notify_background_only, s.notify_sound) {
                (true, true) => "Only while Parcel is in the background, with a sound.",
                (true, false) => "Only while Parcel is in the background, silently.",
                (false, true) => "Also while Parcel is in front (not for the tab on screen), with a sound.",
                (false, false) => "Also while Parcel is in front (not for the tab on screen), silently.",
            }))
            .into_any_element()
    }

    fn terminal(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex().gap_4()
            .child(group("Agents", p).child(rows(p)
                .child(row(true, "Bypass CLI permissions", "Start Claude Code, Codex, Antigravity and other CLI agents with permission prompts bypassed by default (--dangerously-skip-permissions, --dangerously-bypass-approvals-and-sandbox, --yolo…).",
                    toggle("bypass-perms", self.settings.bypass_permissions, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.bypass_permissions = !s.bypass_permissions, w, cx))), p))
                .child(row(false, "Second opinion rounds", "After a second opinion, the review goes back to the agent and its answer to the reviewer, by themselves, until the reviewer has nothing left. Past this many reviews they stop and ask you.",
                    stepper("review-rounds", self.settings.review_rounds as f32, |s, d| s.review_rounds = (s.review_rounds as f32 + d).clamp(1., 10.) as usize, p, cx), p))
                .child(row(false, "Agent icons on tabs", "Tabs running a CLI agent show its icon before their name. Off, the name gets the room and a dot still shows when the agent works or waits.",
                    toggle("tab-agent-icons", self.settings.tab_agent_icons, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.tab_agent_icons = !s.tab_agent_icons, w, cx))), p))
                .child(row(false, "Reopen tabs on launch", "Every tab comes back as it was: terminals in their folders, each CLI agent (Claude Code, Codex, Antigravity, Copilot, Cursor, OpenCode…) in its own conversation with the same permission mode, the bottom panel's terminals, files, diffs, Changes and commits, project pages. Connections wait for a click. Off: Parcel starts with no tabs.",
                    toggle("restore-session", self.settings.restore_session, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.restore_session = !s.restore_session, w, cx))), p))
                .child(row(false, "Hide agent credits in commits", "Removes lines like \"Co-Authored-By: Claude …\" and \"Generated with Claude Code\" (also Codex, Antigravity, Copilot, Cursor…) from messages you commit in Parcel, and turns off Claude Code's own commit and PR credit (its attribution setting), wherever it runs.",
                    toggle("hide-credits", self.settings.hide_agent_credits, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.hide_agent_credits = !s.hide_agent_credits, w, cx))), p))
                .child(row(false, "Clean hidden characters", "Removes zero-width spaces, bidi controls and odd spaces from commit messages and from the files a commit stages. Emoji are kept.",
                    toggle("clean-hidden", self.settings.clean_hidden_chars, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.clean_hidden_chars = !s.clean_hidden_chars, w, cx))), p))
                .child(row(false, "Commit messages", "The agent that drafts a message when you commit. It reads the diff in the project folder.", {
                    let current = self.settings.commit_agent.clone();
                    let mut seg = h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover);
                    for (key, name) in crate::ai::AGENTS {
                        let active = current == *key;
                        let label = if *key == "claude" { "Claude" } else { name };
                        seg = seg.child(div().id(SharedString::from(format!("ca-{key}"))).px_2p5().py_1().rounded(px(6.)).text_size(px(metrics::small())).cursor_pointer()
                            .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                            .child(label).on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.commit_agent = key.to_string(), w, cx))));
                    }
                    seg
                }, p))
                .child(row(false, "Commit message style", "The project's style follows its recent commits; Conventional Commits writes feat:, fix:, chore: and so on.", {
                    let current = self.settings.commit_style.clone();
                    let mut seg = h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover);
                    for (key, label) in [("repo", "Project's style"), ("conventional", "Conventional")] {
                        let active = current == key;
                        seg = seg.child(div().id(SharedString::from(format!("cs-{key}"))).px_2p5().py_1().rounded(px(6.)).text_size(px(metrics::small())).cursor_pointer()
                            .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                            .child(label).on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.commit_style = key.to_string(), w, cx))));
                    }
                    seg
                }, p))
                // How a commit message comes out with these settings.
                .child({
                    let conventional = self.settings.commit_style == "conventional";
                    let hide = self.settings.hide_agent_credits;
                    let mono = self.workspace.upgrade().map(|ws| ws.read(cx).terminal_font(cx).0).unwrap_or_default();
                    v_flex().px_4().py_3().gap_0p5().border_t_1().border_color(p.border).font(mono).text_size(px(metrics::small()))
                        .child(div().text_color(p.text).child(if conventional { "feat(auth): add sign-in with a magic link" } else { "Add sign-in with a magic link" }))
                        .child(div().h(px(6.)))
                        .child(div().text_color(p.muted).child("Sends a one-time link by email instead of asking for a password."))
                        .child(div().h(px(6.)))
                        .child(h_flex().gap_2()
                            .child(div().text_color(if hide { p.faint } else { p.muted }).when(hide, |d| d.line_through()).child("Co-Authored-By: Claude <noreply@anthropic.com>"))
                            .when(hide, |d| d.child(div().px_1().rounded(px(4.)).bg(p.hover_strong).text_size(px(metrics::caption())).text_color(p.muted).child("removed"))))
                })))
            .child(group("Terminal", p).child(rows(p)
                .child(row(true, "Font size", "",
                    div().child(stepper("term-size", self.settings.terminal_font_size, |s, d| s.terminal_font_size = (s.terminal_font_size + d).clamp(9., 24.), p, cx)), p))
                .child(row(false, "Font family", "Missing fonts fall back to the system monospace font.", div().w(px(200.)).child(div().p(px(3.)).child(Input::new(&self.terminal_font))), p))
                .child(row(false, "Shell", "Empty uses your login shell.", div().w(px(200.)).child(div().p(px(3.)).child(Input::new(&self.shell))), p))
                .child({
                    let (font, size) = self.workspace.upgrade().map(|ws| ws.read(cx).terminal_font(cx)).unwrap_or((Font::default(), px(12.)));
                    v_flex().px_4().py_3().gap_0p5().border_t_1().border_color(p.border).font(font).text_size(size)
                        .child(h_flex().gap_2().child(div().text_color(p.success).child("~/project")).child(div().text_color(p.text).child("ls -la")))
                        .child(div().text_color(p.muted).child("drwxr-xr-x  12 deploy  staff   384 Nov  1 13:20 public"))
                })))
    }

    /// Actions: how each ship step an agent can do is routed ("Route selected action"):
    /// the agent and model a new tab starts with, what a click and a ⌘-click do, for every project or this one.
    fn actions(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::store::{ACTIONS, ROUTE_MODES};
        let Some(ws) = self.workspace.upgrade() else { return div().into_any_element() };
        let (routes, tools, project, scoped, commit_agent) = {
            let w = ws.read(cx);
            let routes: Vec<crate::store::ActionRoute> = ACTIONS.iter().map(|(k, _)| w.action_route(k)).collect();
            let tools: Vec<(String, String, String)> = w.cli_tools.iter().filter(|t| t.key != "ssh").take(5)
                .map(|t| (t.key.clone(), t.name.clone(), crate::resume::base(&t.command).to_string())).collect();
            let key = w.route_scope_key();
            let scoped: Vec<bool> = ACTIONS.iter().map(|(a, _)| key.as_ref().and_then(|k| w.state.project_action_routes.get(k)).is_some_and(|m| m.contains_key(*a))).collect();
            (routes, tools, w.current().map(|pr| pr.name.clone()), scoped, w.state.settings.commit_agent.clone())
        };
        let mode_name = |m: &str| ROUTE_MODES.iter().find(|(k, _)| *k == m).map(|(_, n)| *n).unwrap_or("");
        let agent_name = |a: &str| if a.is_empty() { "Commit agent".to_string() } else { tools.iter().find(|t| t.0 == a).map(|t| t.1.clone()).unwrap_or_else(|| a.to_string()) };

        // Every step with how it's routed now; the chosen one is edited in the card below.
        let mut list = rows(p);
        for (i, (_, name)) in ACTIONS.iter().enumerate() {
            let r = &routes[i];
            let chosen = i == self.route_action;
            list = list.child(h_flex().id(("route-row", i)).px_3().py_2().gap_3().cursor_pointer().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .when(chosen, |d| d.bg(p.row_active)).when(!chosen, |d| d.hover(|d| d.bg(p.row_hover)))
                .when(i == 0, |d| d.rounded_t(px(10.))).when(i == ACTIONS.len() - 1, |d| d.rounded_b(px(10.)))
                .child(div().flex_1().min_w_0().truncate().text_size(px(metrics::body())).text_color(p.text).when(chosen, |d| d.font_weight(FontWeight::MEDIUM)).child(name.to_string()))
                .child(div().flex_shrink_0().text_size(px(metrics::small())).text_color(p.faint)
                    .child(format!("{} · {}{}", mode_name(&r.click), agent_name(&r.agent), if scoped[i] { " · this project" } else { "" })))
                .on_click(cx.listener(move |v, _, _, cx| { v.route_action = i; cx.notify(); })));
        }

        // The chosen step's card.
        let i = self.route_action.min(ACTIONS.len() - 1);
        let (action, name) = ACTIONS[i];
        let r = routes[i].clone();
        let weak = cx.entity().downgrade();
        let dialog_ok = matches!(action, "commit_push" | "commit" | "create_pr");
        let modes: Vec<(&str, &str)> = ROUTE_MODES.iter().copied().filter(|(k, _)| dialog_ok || *k != "dialog").collect();
        let labels: Vec<&str> = modes.iter().map(|(_, n)| *n).collect();
        let pick_mode = |cmd: bool| { let (weak, modes) = (weak.clone(), modes.clone()); move |idx: usize, w: &mut Window, cx: &mut App| {
            let m = modes[idx].0.to_string();
            let _ = weak.update(cx, |v, cx| v.edit_route(action, move |r| if cmd { r.cmd_click = m } else { r.click = m }, w, cx));
        } };
        let click = metrics::segmented("route-click", &labels, modes.iter().position(|(k, _)| *k == r.click).unwrap_or(0), metrics::small(), p, window, cx, pick_mode(false));
        let cmd_click = metrics::segmented("route-cmd-click", &labels, modes.iter().position(|(k, _)| *k == r.cmd_click).unwrap_or(0), metrics::small(), p, window, cx, pick_mode(true));
        // Agent: the commit-message agent, or one of those installed.
        let mut agent_keys = vec![String::new()];
        agent_keys.extend(tools.iter().map(|t| t.0.clone()));
        let agent_labels: Vec<String> = agent_keys.iter().map(|k| if k.is_empty() { format!("Default ({})", crate::ai::label(&commit_agent)) } else { agent_name(k) }).collect();
        let agent_refs: Vec<&str> = agent_labels.iter().map(String::as_str).collect();
        let agent = { let (weak, keys) = (weak.clone(), agent_keys.clone());
            metrics::segmented("route-agent", &agent_refs, agent_keys.iter().position(|k| *k == r.agent).unwrap_or(0), metrics::small(), p, window, cx, move |idx, w, cx| {
                let k = keys[idx].clone();
                let _ = weak.update(cx, |v, cx| v.edit_route(action, move |r| { r.agent = k; r.model.clear(); }, w, cx));
            }) };
        // Model: the agent's models Parcel knows (its default first); other agents keep their own default.
        let base = if r.agent.is_empty() { commit_agent.clone() } else { tools.iter().find(|t| t.0 == r.agent).map(|t| t.2.clone()).unwrap_or_else(|| r.agent.clone()) };
        let mut models: Vec<(String, String)> = vec![(String::new(), "Default".into())];
        models.extend(crate::agents::models(&base));
        // A model picked before that is no longer listed stays shown, so it can be seen and changed.
        if !r.model.is_empty() && !models.iter().any(|(id, _)| *id == r.model) { models.push((r.model.clone(), r.model.clone())); }
        let model: AnyElement = if models.len() > 1 {
            let labels: Vec<&str> = models.iter().map(|(_, n)| n.as_str()).collect();
            let (weak, ids) = (weak.clone(), models.iter().map(|(id, _)| id.clone()).collect::<Vec<_>>());
            metrics::segmented("route-model", &labels, models.iter().position(|(k, _)| *k == r.model).unwrap_or(0), metrics::small(), p, window, cx, move |idx, w, cx| {
                let m = ids[idx].clone();
                let _ = weak.update(cx, |v, cx| v.edit_route(action, move |r| r.model = m, w, cx));
            })
        } else { div().text_size(px(metrics::small())).text_color(p.faint).child("The agent's own default").into_any_element() };
        // Scope: every project, or only the one open now (its worktrees included).
        let scope_labels: Vec<String> = vec!["Global".into(), project.clone().map(|n| format!("This project ({n})")).unwrap_or_else(|| "This project".into())];
        let scope_refs: Vec<&str> = scope_labels.iter().map(String::as_str).collect();
        let scope = if project.is_some() {
            let weak = weak.clone();
            metrics::segmented("route-scope", &scope_refs, scoped[i] as usize, metrics::small(), p, window, cx, move |idx, w, cx| {
                let _ = weak.update(cx, |v, cx| v.set_route_scope(action, idx == 1, w, cx));
            })
        } else { div().text_size(px(metrics::small())).text_color(p.faint).child("Global · open a project to set one of its own").into_any_element() };
        let line = |first: bool, label: &str, control: AnyElement| h_flex().px_4().py_2p5().gap_3().when(!first, |d| d.border_t_1().border_color(p.border))
            .child(div().flex_1().min_w_0().text_size(px(metrics::body())).text_color(p.muted).child(label.to_string()))
            .child(control);
        let card = rows(p)
            .child(h_flex().px_4().py_3().gap_3()
                .child(div().size(px(32.)).flex().items_center().justify_center().rounded_full().border_1().border_color(p.border).bg(p.hover)
                    .child(Icon::new(IconName::Route).size(px(15.)).text_color(p.icon)))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("ROUTE SELECTED ACTION"))
                    .child(div().text_size(px(metrics::body() + 1.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(name.to_string())))
                .child(div().px_2().py_0p5().rounded_full().border_1().border_color(p.border).text_size(px(metrics::caption())).text_color(p.faint)
                    .child(if scoped[i] { "THIS PROJECT" } else { "GLOBAL" })))
            .child(line(false, "Agent", agent))
            .child(line(false, "Model", model))
            .child(line(false, "Click", click))
            .child(line(false, if cfg!(target_os = "macos") { "⌘Click" } else { "Ctrl+Click" }, cmd_click))
            .child(line(false, "Scope", scope));

        v_flex().gap_4()
            .child(group("Ship steps", p)
                .child(div().px_1().text_size(px(metrics::small())).text_color(p.faint).child("What the ship button does for steps an agent can take on. Reuse tab works in the agent already open in the project (prepare puts the prompt there for you to send with Return); New tab starts the agent below. Dialog keeps Parcel's own commit and pull request windows."))
                .child(list))
            .child(group("Route selected action", p).child(card))
            .into_any_element()
    }

    /// Changes one step's routing where its scope says: this project's own when it has one, else the global one.
    fn edit_route(&mut self, action: &'static str, f: impl FnOnce(&mut crate::store::ActionRoute), window: &mut Window, cx: &mut Context<Self>) {
        let mut f = Some(f);
        let handled = self.workspace.update(cx, |ws, _| {
            let Some(key) = ws.route_scope_key() else { return false };
            let Some(entry) = ws.state.project_action_routes.get_mut(&key).and_then(|m| m.get_mut(action)) else { return false };
            if let Some(f) = f.take() { f(entry); }
            ws.save_state();
            true
        }).unwrap_or(false);
        if !handled { if let Some(f) = f.take() { self.update(|s| f(s.action_routes.entry(action.to_string()).or_default()), window, cx); } }
        cx.notify();
    }

    /// Gives a step a routing of its own in this project (starting from the global one), or drops it.
    fn set_route_scope(&mut self, action: &'static str, project: bool, _window: &mut Window, cx: &mut Context<Self>) {
        let global = self.settings.action_routes.get(action).cloned().unwrap_or_default();
        let _ = self.workspace.update(cx, |ws, cx| {
            let Some(key) = ws.route_scope_key() else { return };
            let map = ws.state.project_action_routes.entry(key.clone()).or_default();
            if project { map.entry(action.to_string()).or_insert(global); } else { map.remove(action); }
            if map.is_empty() { ws.state.project_action_routes.remove(&key); }
            ws.save_state();
            cx.notify();
        });
        cx.notify();
    }

    /// Phone: the relay to go through, the link's state, and pairing by QR code.
    fn phone(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(ws) = self.workspace.upgrade() else { return div().into_any_element() };
        let (online, paired, qr_open, relay_set, error) = { let w = ws.read(cx); (w.companion_online, w.state.companion_secret.is_some(), w.companion_qr, !w.state.settings.relay_url.trim().is_empty(), w.companion_error.clone()) };
        let status: (String, Hsla) = if !relay_set { ("No relay set".into(), p.muted) } else if !paired { ("Pair a phone to start".into(), p.muted) } else if online { ("Connected to the relay".into(), p.success) } else if !error.is_empty() { (format!("Can't reach the relay: {error}"), p.danger) } else { ("Connecting…".into(), p.warning) };
        let mut out = v_flex().gap_4()
            .child(div().text_size(px(metrics::small())).text_color(p.muted).child("Send prompts, read what agents say and answer their questions from the Parcel iPhone app. Parcel keeps one outgoing connection to a relay you run; nothing listens on this Mac, the relay serves no page, and every message is encrypted end to end with a key only your phone and this Mac have."))
            .child(group("Relay", p).child(rows(p)
                .child(row(true, "Relay address", "Run parcel-relay (in the repository's relay folder) behind TLS and put its address here.", div().w(px(260.)).child(div().p(px(3.)).child(Input::new(&self.relay))), p))
                .child(row(false, "Status", "", h_flex().gap_2().items_center().child(div().size(px(8.)).rounded_full().bg(status.1)).child(div().text_size(px(metrics::small())).text_color(p.muted).child(status.0.clone())), p))));
        if relay_set {
            let link = ws.read(cx).companion_link();
            out = out.child(group("Phone", p).child(rows(p)
                .child(row(true, if paired { "Pairing" } else { "Pair a phone" }, if paired { "Your phone has the key. Pair again to show the code once more, or forget it to cut every phone off." } else { "Shows a QR code; scan it in the Parcel iPhone app (Pair with Parcel)." },
                    h_flex().gap_2()
                        .child(small_button("phone-pair".into(), if qr_open { "Hide code" } else if paired { "Show code" } else { "Pair a phone" }, p).on_click(cx.listener(|v, _, _, cx| { let _ = v.workspace.update(cx, |ws, cx| ws.toggle_companion_qr(cx)); })))
                        .when(paired, |d| d.child(ghost_button("phone-forget".into(), "Forget", p).on_click(cx.listener(|v, _, _, cx| { let _ = v.workspace.update(cx, |ws, cx| ws.forget_companion(cx)); })))), p))
                .when(qr_open, |d| d.child(v_flex().gap_2().px_3().py_3().border_t_1().border_color(p.border).items_center()
                    .child(super::companion_view::qr_code(&link, p))
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("The link holds the key: only scan or copy it on devices you trust."))
                    .child(ghost_button("phone-copy".into(), "Copy link", p).on_click(cx.listener(move |_, _, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(link.clone())); crate::ui::toast("Link copied", cx); })))))));
        }
        out.into_any_element()
    }

    fn updates(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        use super::UpdateStatus;
        let status = self.workspace.upgrade().map(|ws| ws.read(cx).update.clone()).unwrap_or(UpdateStatus::Idle);
        let managed = crate::update::managed_reason();
        let channel = self.settings.update_channel.clone();
        let seg = |id: &'static str, value: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let active = channel == value;
            div().id(id).px_3().py_1().rounded(px(6.)).text_size(px(metrics::small())).cursor_pointer()
                .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted))
                .child(label).on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.update_channel = value.into(), w, cx)))
        };
        let (status_text, action): (String, Option<(&str, u8)>) = match &status {
            UpdateStatus::Idle => ("Not checked yet".into(), Some(("Check now", 0))),
            UpdateStatus::Checking => ("Checking…".into(), None),
            UpdateStatus::UpToDate => ("Parcel is up to date".into(), Some(("Check now", 0))),
            UpdateStatus::Available(r) => (format!("Version {} is available", r.version), Some(("Download", 1))),
            UpdateStatus::Downloading(r, f) => (format!("Downloading {} · {:.0}%", r.version, f * 100.), None),
            UpdateStatus::Ready(r, _) => (format!("Version {} is ready · restart from the title bar", r.version), None),
            UpdateStatus::Failed(e) => (e.clone(), Some(("Retry", 0))),
        };
        let notes: Vec<String> = match &status { UpdateStatus::Available(r) | UpdateStatus::Downloading(r, _) | UpdateStatus::Ready(r, _) => r.notes.clone(), _ => vec![] };
        let failed = matches!(status, UpdateStatus::Failed(_));
        v_flex().gap_4()
            .child(group("Updates", p).child(rows(p)
                .child(row(true, "Current version", &format!("Parcel {} · {}", crate::update::VERSION, crate::update::target()), div(), p))
                .child(row(false, "Status", "", h_flex().gap_3()
                    .child(div().max_w(px(280.)).text_size(px(metrics::small())).text_color(if failed { p.danger } else { p.muted }).child(status_text))
                    .when_some(action.filter(|_| managed.is_none() || matches!(status, UpdateStatus::Idle | UpdateStatus::UpToDate | UpdateStatus::Failed(_))), |d, (label, kind)| d.child(
                        div().id("update-action").px_3().py_1().rounded(px(7.)).cursor_pointer().text_size(px(metrics::small()))
                            .when(kind == 2, |d| d.bg(p.text).text_color(p.card)).when(kind != 2, |d| d.border_1().border_color(p.border).bg(p.card).text_color(p.text).hover(|d| d.bg(p.hover)))
                            .child(label)
                            .on_click(cx.listener(move |v, _, w, cx| { let _ = v.workspace.update(cx, |ws, cx| match (kind, ws.update.clone()) {
                                (1, UpdateStatus::Available(r)) => ws.download_update(r, cx),
                                (2, _) => ws.restart_to_update(w, cx),
                                _ => ws.check_updates(true, cx),
                            }); cx.notify(); })))), p))
                .child(row(false, "Channel", "Nightly gets new builds first.", h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover)
                    .child(seg("ch-stable", "stable", "Stable", cx)).child(seg("ch-nightly", "nightly", "Nightly", cx)), p))
                .child(row(false, "Check automatically", "Once a day; updates download in the background and install when you restart.",
                    toggle("auto-update", self.settings.auto_update, true, p, cx.listener(|v, _, w, cx| v.update(|s| s.auto_update = !s.auto_update, w, cx))), p))
                .when_some(managed, |d, why| d.child(row(false, "Installation", why, div(), p)))))
            .when(!notes.is_empty(), |d| { let mut list = rows(p); for (i, n) in notes.iter().enumerate() { list = list.child(row(i == 0, n, "", div(), p)); } d.child(group("Release notes", p).child(list)) })
    }

    fn connections(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let (globals, project): (Vec<Connection>, Option<(String, Vec<Connection>)>) = self.workspace.upgrade()
            .map(|ws| { let ws = ws.read(cx); (ws.globals().to_vec(), ws.current_project().map(|p| (p.name.clone(), p.connections.clone()))) })
            .unwrap_or_default();
        let conn_row = |c: &Connection, first: bool, index: Option<usize>, cx: &mut Context<Self>| {
            let (edit, open) = (c.clone(), c.clone());
            let confirming = index.is_some() && self.confirm_delete == index;
            h_flex().px_4().py_2p5().gap_3().when(!first, |d| d.border_t_1().border_color(p.border))
                .child(Icon::new(if c.is_global() { IconName::Globe } else { IconName::Server }).size(px(15.)).text_color(p.icon))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(metrics::body())).text_color(p.text).truncate().child(c.name.clone()))
                    .child(div().text_size(px(metrics::small())).text_color(p.faint).truncate().child(format!("{} · {}", c.summary(), c.remote_path))))
                .child(small_button(SharedString::from(format!("open-{}", c.id)), "Open", p).on_click(cx.listener(move |v, _, _, cx| { let c = open.clone(); let _ = v.workspace.update(cx, |ws, cx| ws.open_tab(c, cx)); })))
                .when(c.editable(), |d| d.child(ghost_button(SharedString::from(format!("edit-{}", c.id)), "Edit", p).on_click(cx.listener(move |v, _, w, cx| { let c = edit.clone(); let _ = v.workspace.update(cx, |ws, cx| form::open(ws, Some(c), None, w, cx)); }))))
                .when_some(index, |d, i| d.child(if confirming {
                    small_button(SharedString::from(format!("del-{i}")), "Confirm delete", p).text_color(p.danger).on_click(cx.listener(move |v, _, _w, cx| {
                        v.confirm_delete = None;
                        match config::remove_global(i) { Ok(()) => { let _ = v.workspace.update(cx, |ws, cx| ws.reload_connections(cx)); } Err(e) => crate::ui::toast(e.to_string(), cx) }
                        cx.notify();
                    }))
                } else {
                    ghost_button(SharedString::from(format!("del-{i}")), "Delete", p).on_click(cx.listener(move |v, _, _, cx| { v.confirm_delete = Some(i); cx.notify(); }))
                }))
        };
        let mut global_rows = rows(p);
        if globals.is_empty() { global_rows = global_rows.child(row(true, "No global connections", "Global connections work with any project; transfers use the selected project's folder.", div(), p)); }
        for (i, c) in globals.iter().enumerate() { global_rows = global_rows.child(conn_row(c, i == 0, Some(i), cx)); }
        let mode = self.settings.confirm_transfers.clone();
        let opt = |id: &'static str, value: &'static str, label: &'static str, cx: &mut Context<Self>| {
            let active = mode == value || (value == "smart" && !matches!(mode.as_str(), "always" | "never"));
            div().id(id).px_3().py_1().rounded(px(6.)).text_size(px(metrics::small())).cursor_pointer()
                .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                .child(label).on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.confirm_transfers = value.into(), w, cx)))
        };
        let review = h_flex().p_0p5().gap_0p5().rounded(px(8.)).bg(p.hover).child(opt("ct-smart", "smart", "When needed", cx)).child(opt("ct-always", "always", "Always", cx)).child(opt("ct-never", "never", "Never", cx));
        v_flex().gap_4()
            .child(group("Transfers", p).child(rows(p)
                .child(row(true, "Review before transferring", "\"When needed\" asks for large batches and for downloads that replace local files. Sensitive files such as .env and keys are always shown first.", review, p))))
            .child(group("Connections for every project", p).child(global_rows)
                .child(h_flex().gap_2().child(small_button("add-global".into(), "Add connection", p).on_click(cx.listener(|v, _, w, cx| { let _ = v.workspace.update(cx, |ws, cx| form::open(ws, None, None, w, cx)); })))
                    .child(ghost_button("import".into(), "Import…", p).on_click(cx.listener(|v, _, w, cx| { let _ = v.workspace.update(cx, |ws, cx| ws.import_connections(w, cx)); })))))
            .when_some(project, |d, (name, conns)| {
                let mut list = rows(p);
                if conns.is_empty() { list = list.child(row(true, "No .vscode/sftp.json connections", "Add one to save it in this project's .vscode/sftp.json.", div(), p)); }
                for (i, c) in conns.iter().enumerate() { list = list.child(conn_row(c, i == 0, None, cx)); }
                let root = self.workspace.upgrade().and_then(|ws| ws.read(cx).current_project().map(|p| p.root.clone()));
                d.child(group(&format!("{name} · .vscode/sftp.json"), p).child(list)
                    .child(h_flex().child(small_button("add-project".into(), "Add to project", p).on_click(cx.listener(move |v, _, w, cx| { let r = root.clone(); let _ = v.workspace.update(cx, |ws, cx| form::open(ws, None, r, w, cx)); })))))
            })
    }
}

/// Small live mock of the window in the current theme.
fn theme_preview(p: &Palette) -> impl IntoElement {
    let bar = |w: f32, c: Hsla| div().h(px(6.)).w(px(w)).rounded_full().bg(c);
    h_flex().h(px(120.)).p_2p5().gap_2().rounded(px(10.)).border_1().border_color(p.border).bg(p.window_solid)
        .child(v_flex().w(px(110.)).gap_2().pt_1()
            .child(h_flex().gap_1p5().child(div().size(px(10.)).rounded(px(3.)).bg(p.hover_strong)).child(bar(54., p.muted.opacity(0.5))))
            .child(div().p_1p5().rounded(px(5.)).bg(p.row_active).child(bar(70., p.text.opacity(0.6))))
            .child(div().px_1p5().child(bar(60., p.muted.opacity(0.4))))
            .child(div().px_1p5().child(bar(48., p.muted.opacity(0.4)))))
        .child(v_flex().flex_1().h_full().p_2().gap_2().rounded(px(8.)).bg(p.card).border_1().border_color(p.card_border)
            .child(h_flex().gap_2().child(bar(40., p.text.opacity(0.6))).child(bar(30., p.muted.opacity(0.4))))
            .child(div().h(px(1.)).bg(p.border))
            .child(bar(140., p.muted.opacity(0.35))).child(bar(110., p.muted.opacity(0.35))).child(bar(125., p.muted.opacity(0.35))))
        .child(v_flex().w(px(70.)).gap_2().pt_1().child(bar(50., p.muted.opacity(0.4))).child(bar(40., p.muted.opacity(0.4))).child(bar(55., p.muted.opacity(0.4))))
}

fn icon_seg(id: &'static str, value: &'static str, label: &'static str, current: &str, enabled: bool, p: &Palette, cx: &mut Context<SettingsPage>) -> impl IntoElement {
    let active = current == value;
    div().id(id).px_3().py_1().rounded(px(6.)).text_size(px(metrics::small()))
        .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted))
        .when(!enabled, |d| d.opacity(0.4)).when(enabled, |d| d.cursor_pointer().on_click(cx.listener(move |v, _, w, cx| v.update(|s| s.file_icons = value.into(), w, cx))))
        .child(label)
}

fn stepper(id: &'static str, value: f32, f: fn(&mut Settings, f32), p: &Palette, cx: &mut Context<SettingsPage>) -> impl IntoElement {
    h_flex().rounded(px(7.)).border_1().border_color(p.border)
        .child(div().id((id, 0usize)).px_2().py_1().cursor_pointer().child(Icon::new(IconName::Minus).size(px(12.)).text_color(p.icon))
            .on_click(cx.listener(move |v, _, w, cx| v.update(|s| f(s, -1.), w, cx))))
        .child(div().w(px(30.)).text_center().text_size(px(metrics::small())).text_color(p.text).child(format!("{value:.0}")))
        .child(div().id((id, 1usize)).px_2().py_1().cursor_pointer().child(Icon::new(IconName::Plus).size(px(12.)).text_color(p.icon))
            .on_click(cx.listener(move |v, _, w, cx| v.update(|s| f(s, 1.), w, cx))))
}

fn small_button(id: SharedString, label: &str, p: &Palette) -> Stateful<Div> {
    div().id(id).px_2p5().py_1().rounded(px(6.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
        .text_size(px(metrics::small())).text_color(p.text).child(label.to_string())
}

/// The secondary action beside a `small_button`: no border or fill, muted text that darkens on hover.
fn ghost_button(id: SharedString, label: &str, p: &Palette) -> Stateful<Div> {
    let strong = p.text;
    div().id(id).px_2p5().py_1().rounded(px(6.)).cursor_pointer().hover(move |d| d.bg(p.control_hover).text_color(strong))
        .text_size(px(metrics::small())).text_color(p.muted).child(label.to_string())
}

fn keyboard(p: &Palette) -> impl IntoElement {
    let keys = [
        ("Search projects and connections", "⌘K"), ("Go to folder", "⇧⌘G"), ("Open folder", "⌘O"), ("New terminal", "⌘T"), ("New window", "⌥⌘N"),
        ("Next tab", "⌃Tab  ·  ⇧⌘]"), ("Previous tab", "⌃⇧Tab  ·  ⇧⌘["), ("Go to tab 1–8, last tab", "⌘1 … ⌘9"), ("Close tab", "⌘W"), ("Reopen closed tab", "⇧⌘T"),
        ("Next project with agents", "⌥Tab  ·  ⌥⌘↓"), ("Previous project with agents", "⌥⇧Tab  ·  ⌥⌘↑"), ("Next session waiting for you", "⌥⌘↩"), ("All agents on one screen", "⌥⌘O"), ("Agent tab as chat or terminal", "⇧⌘J"),
        ("Toggle left sidebar", "⌘B"), ("Toggle right panel", "⌥⌘B"), ("Toggle terminal", "⌃`"),
        ("Goals", "⌥⌘G"), ("Add a note", "⇧⌘N"), ("Disk cleanup", "⌥⌘D"), ("Save file", "⌘S"), ("Settings", "⌘,"),
    ];
    let mut list = rows(p);
    for (i, (label, key)) in keys.iter().enumerate() {
        list = list.child(row(i == 0, label, "", div().px_2().py_0p5().rounded(px(5.)).bg(p.hover).text_size(px(metrics::small())).text_color(p.muted).child(super::view::shortcut_label(key)), p));
    }
    v_flex().gap_4().child(group("Shortcuts", p).child(list))
}

fn about(p: &Palette, cx: &mut Context<SettingsPage>) -> impl IntoElement {
    let link = |id: &'static str, label: &'static str, url: &'static str, primary: bool| div().id(id).px_3().h(px(28.)).flex().items_center().rounded_full().cursor_pointer().text_size(px(metrics::small()))
        .when(primary, |d| d.bg(p.text).text_color(p.card).hover(|d| d.opacity(0.9)))
        .when(!primary, |d| d.border_1().border_color(p.border).text_color(p.text).hover(|d| d.bg(p.hover)))
        .child(label).on_click(move |_, _, cx| cx.open_url(url));
    v_flex().gap_4()
        .child(h_flex().p_4().gap_4().rounded(px(12.)).border_1().border_color(p.border).bg(p.card)
            .child(super::view::logo(56.))
            .child(v_flex().gap_1()
                .child(h_flex().gap_2().items_baseline()
                    .child(div().text_size(px(metrics::body() + 5.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Parcel"))
                    .child(div().text_size(px(metrics::small())).text_color(p.muted).child(format!("Version {}", env!("CARGO_PKG_VERSION")))))
                .child(div().text_size(px(metrics::body())).text_color(p.muted).child("Projects, servers and deploys in one place."))
                .child(h_flex().pt_2().gap_2()
                    .child(link("about-github", "GitHub", "https://github.com/parcelrs/parcel", true))
                    .child(link("about-issues", "Report an issue", "https://github.com/parcelrs/parcel/issues", false))
                    .child(link("about-insya", "insya.com", "https://insya.com/en", false))
                    // The first-launch tour, any time (also in the title bar's ⋯ menu).
                    .child(div().id("about-welcome").px_3().h(px(28.)).flex().items_center().rounded_full().cursor_pointer().text_size(px(metrics::small()))
                        .border_1().border_color(p.border).text_color(p.text).hover(|d| d.bg(p.hover)).child("Setup")
                        .on_click(cx.listener(|v, _, _, cx| { let _ = v.workspace.update(cx, |ws, cx| { ws.settings_page = None; ws.setup_open = true; cx.notify(); }); }))))))
        // What it's for, in a few lines.
        .child(group("What Parcel does", p).child(rows(p)
            .child(row(true, "Projects and agents", "Your projects side by side, with Claude Code, Codex and other CLI agents in tabs that come back where you left them.", div(), p))
            .child(row(false, "Ship", "Commit and push, upload what changed to a server, or run a deploy, from one button under Changes.", div(), p))
            .child(row(false, "Servers", "Browse and edit files over SFTP, FTP, SSH and WebDAV; see your dev servers from the menu bar.", div(), p))
            .child(row(false, "GitHub", "Pull requests, checks and issues for the branch you're on, read with the gh CLI.", div(), p))
            .child(row(false, "Usage", "What your agents cost, and how much of each plan limit is left.", div(), p))))
        .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("MIT License © Insya"))
}
