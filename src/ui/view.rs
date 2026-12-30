//! Rendering for the main window.
use super::metrics;
use super::*;
use crate::transfer::{human_size, human_time};
use gpui::prelude::FluentBuilder as _;
use gpui_component::{
    Sizable as _,
    ActiveTheme as _, Icon, TitleBar,
    menu::{ContextMenuExt as _, PopupMenu, PopupMenuItem},
    h_flex, input::Editor, v_flex,
};
use gpui_kit_assets::IconName;
use theme::Palette;
use super::cli_icons::tool_icon;

pub(super) const TITLE_H: f32 = 44.;
/// Left margin of the rows under a project (worktrees, apps, servers, "more"). Their name lines up with the
/// project's name: project row 8 + 8 + avatar 22 + gap 8 = 46; child row CHILD_ML + 8 + icon 15 + gap 8 = 46.
pub(super) const CHILD_ML: f32 = 11.;
const BOTTOM_H: f32 = 44.;
/// How far the front deck strip shows above the center card, and how much higher each deeper one sits.
const DECK_EDGE: f32 = 26.;
const DECK_STEP: f32 = 14.;

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        dim_overlay(cx);
        // A new frame: the sessions are read again once, then shared by everything drawn in it.
        *self.acts_cache.borrow_mut() = None;
        self.pop_frame();
        // The Dock icon's badge: agents waiting for you, in any tab or the bottom panel. Set only when it changes.
        {
            static BADGE: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let waiting = self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Terminal { view, .. } => Some(view), _ => None }).chain(self.bottom_terms.iter())
                .filter(|v| v.read(cx).needs_attention).count();
            if BADGE.swap(waiting, std::sync::atomic::Ordering::Relaxed) != waiting { crate::dock::set_badge(waiting); }
        }
        // Closed, the usage popover forgets what it showed: opening it again plays its charts in.
        if !self.usage_open { self.usage_anim.set((u64::MAX, std::time::Instant::now())); }
        // Something is always in front: when the tab in front isn't one of the selected project's (or there is
        // none), its last one comes forward, else its page opens.
        if self.settings_page.is_none() && !self.welcome_open && !self.setup_open && self.reorder_drag.is_none() {
            let visible = self.visible_tabs(cx);
            if !self.active_tab.is_some_and(|id| visible.contains(&id)) {
                let last = self.selected.clone().and_then(|k| self.front_tab_of(&k, &visible, cx));
                // Picked here because the shown project or workspace changed, not by the user: it doesn't count as
                // using that tab (lists ordered by use stay as they were when the workspace switches).
                match last.or_else(|| visible.last().copied()) {
                    Some(id) => { self.active_tab = Some(id); self.front_seen = Some(id); }
                    None => if let Some((root, name)) = self.current().map(|p| (p.root.clone(), p.name.clone())) {
                        self.restoring = true;
                        self.open_home(root, name, cx);
                        self.restoring = false;
                        self.front_seen = self.active_tab;
                    },
                }
            }
        }
        // A drag let go outside any row still ends (and keeps the place it was shown in).
        if self.reorder_drag.is_some() && !cx.has_active_drag() { self.finish_drag(cx); }
        if self.sliding() { window.request_animation_frame(); }
        // The tab in front changed (however it came there): it is now the one used last.
        if self.active_tab != self.front_seen {
            if let Some(id) = self.active_tab {
                let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                self.tab_used.insert(id, now);
                // Kept across runs too: the project's (or worktree's) folder was used now.
                let root = self.tabs.iter().find(|t| t.id == id).and_then(|t| self.tab_root(t, cx));
                self.touch(root);
                // The project's (and worktree's) tab in front last, however the tab came to the front (opened,
                // closed next to, clicked): coming back to the project brings this one forward.
                if let Some(t) = self.tab(id) {
                    let (key, wt) = (self.tab_project(t, cx), self.tab_worktree(t, cx).map(|(_, w)| w));
                    if let Some(key) = key { self.last_tab.insert(key, id); }
                    if let Some(wt) = wt { self.last_tab.insert(format!("wt:{}", wt.display()), id); }
                }
            }
            self.front_seen = self.active_tab;
        }
        // While a button's popup is open or something is dragged, no tooltips.
        POPUP_OPEN.store(cx.has_active_drag() || self.ws_menu || self.sort_menu || self.filter_menu || self.icon_menu || self.project_menu.is_some() || self.worktree_menu.is_some() || self.global_menu.is_some() || self.updates_open
            || self.new_menu || self.view_menu || self.open_in_menu || self.transfers_open || self.activity_open || self.more_menu || self.usage_open
            || self.branch_menu.is_some() || self.app_update_open || self.ship_menu || self.review_menu.is_some(), std::sync::atomic::Ordering::Relaxed);

        self.ensure_filter(window, cx);
        self.viewport_h.set(window.viewport_size().height);
        self.viewport_w.set(window.viewport_size().width);
        let p = Palette::new(cx.theme());
        // Bottom terminals sit on the window itself (no card), so their background is transparent.
        for t in &self.bottom_terms { let dark = p.dark; t.update(cx, |t, _| { t.dark = dark; t.background = Some(gpui::transparent_black()); }); }
        // Tab terminals follow light and dark too (only written when it changed).
        let dark = p.dark;
        for t in self.tabs.iter().filter_map(|t| match &t.kind { TabKind::Terminal { view, .. } => Some(view.clone()), _ => None }) {
            if t.read(cx).dark != dark { t.update(cx, |t, cx| { t.dark = dark; cx.notify(); }); }
        }
        let left_hidden = self.state.layout.left_hidden;
        let right_hidden = self.state.layout.right_hidden || self.settings_page.is_some();
        let auto_hide = self.auto_hide();
        let (left_w, right_w) = (self.left_w(), self.right_w());
        v_flex().id("workspace").key_context("Workspace").size_full().relative().bg(p.window).text_color(p.text).font_family(cx.theme().font_family.clone()).text_size(px(self.ui_size()))
            .track_focus(&self.focus)
            .on_action(cx.listener(|ws, _: &ToggleLeft, _, cx| ws.set_hidden(true, cx)))
            .on_action(cx.listener(|ws, _: &ToggleRight, _, cx| ws.set_hidden(false, cx)))
            .on_action(cx.listener(|ws, _: &ToggleTerminal, w, cx| ws.toggle_terminal(w, cx)))
            .on_action(cx.listener(|ws, _: &Search, w, cx| search::open(ws, w, cx)))
            .on_action(cx.listener(|ws, _: &OpenSettings, w, cx| ws.toggle_settings(w, cx)))
            .on_action(cx.listener(|ws, _: &OpenFolder, _, cx| ws.open_folder(cx)))
            .on_action(cx.listener(|ws, _: &SaveFile, w, cx| ws.save_active(w, cx)))
            .on_action(cx.listener(|ws, _: &EditorLarger, _, cx| ws.set_editor_size(1., cx)))
            .on_action(cx.listener(|ws, _: &EditorSmaller, _, cx| ws.set_editor_size(-1., cx)))
            .on_action(cx.listener(|ws, _: &EditorResetSize, _, cx| ws.set_editor_size(0., cx)))
            .on_action(cx.listener(|ws, _: &GoToFolder, w, cx| if let Some(Tab { id, kind: TabKind::Remote(_) }) = ws.active() { let id = *id; ws.go_to_folder(id, w, cx); }))
            .on_action(cx.listener(|ws, _: &NewConnection, w, cx| { let root = ws.current().map(|p| p.root.clone()); form::open(ws, None, root, w, cx); }))
            .on_action(cx.listener(|ws, _: &NewTerminal, w, cx| ws.open_quick_tab(w, cx)))
            .on_action(cx.listener(|ws, _: &NextActiveProject, _, cx| ws.cycle_deck(1, cx)))
            .on_action(cx.listener(|ws, _: &NextWaiting, w, cx| ws.next_waiting(w, cx)))
            .on_action(cx.listener(|ws, _: &PreviousActiveProject, _, cx| ws.cycle_deck(-1, cx)))
            .on_action(cx.listener(|ws, _: &ToggleDeckGrid, _, cx| ws.toggle_deck_grid(cx)))
            .on_action(cx.listener(|ws, _: &ToggleChat, w, cx| ws.toggle_chat(w, cx)))
            .on_action(cx.listener(|ws, _: &NextTab, _, cx| ws.cycle_tab(1, cx)))
            .on_action(cx.listener(|ws, _: &PreviousTab, _, cx| ws.cycle_tab(-1, cx)))
            .on_action(cx.listener(|ws, _: &Tab1, _, cx| ws.go_to_tab(1, cx))).on_action(cx.listener(|ws, _: &Tab2, _, cx| ws.go_to_tab(2, cx))).on_action(cx.listener(|ws, _: &Tab3, _, cx| ws.go_to_tab(3, cx)))
            .on_action(cx.listener(|ws, _: &Tab4, _, cx| ws.go_to_tab(4, cx))).on_action(cx.listener(|ws, _: &Tab5, _, cx| ws.go_to_tab(5, cx))).on_action(cx.listener(|ws, _: &Tab6, _, cx| ws.go_to_tab(6, cx)))
            .on_action(cx.listener(|ws, _: &Tab7, _, cx| ws.go_to_tab(7, cx))).on_action(cx.listener(|ws, _: &Tab8, _, cx| ws.go_to_tab(8, cx))).on_action(cx.listener(|ws, _: &Tab9, _, cx| ws.go_to_tab(9, cx)))
            .on_action(cx.listener(|ws, _: &OpenGoals, _, cx| ws.open_goals(cx)))
            .on_action(cx.listener(|ws, _: &OpenDisk, _, cx| ws.open_disk(cx)))
            .on_action(cx.listener(|ws, _: &QuickNote, w, cx| ws.quick_note(w, cx)))
            .on_action(cx.listener(|ws, _: &ImportConnections, w, cx| ws.import_connections(w, cx)))
            .capture_key_down(cx.listener(|ws, ev: &KeyDownEvent, _, cx| {
                // ⌃Tab / ⌃⇧Tab: the next or previous tab; ⌥Tab / ⌥⇧Tab: the next or previous project with agents.
                // Taken here, before any element (the terminal included) sees the key.
                let m = &ev.keystroke.modifiers;
                if ev.keystroke.key == "tab" && (m.control || m.alt) && !m.platform {
                    cx.stop_propagation();
                    let dir = if m.shift { -1 } else { 1 };
                    if m.control { ws.cycle_tab(dir, cx); } else { ws.cycle_deck(dir, cx); }
                    return;
                }
                if !ws.open_in_menu { return; }
                let key = ev.keystroke.key.as_str();
                if key == "escape" { ws.open_in_menu = false; cx.stop_propagation(); cx.notify(); return; }
                let Some(n) = key.parse::<usize>().ok().filter(|n| (1..=9).contains(n)) else { return };
                let Some(Tab { kind: TabKind::File(FileTab { origin: FileOrigin::Local(path), .. }), .. }) = ws.active() else { return };
                let path = path.clone();
                if let Some((_, app)) = icons::open_in_apps().into_iter().filter(|(n, _)| n != "Finder").nth(n - 1) { Workspace::open_with(Some(&app), &path); }
                ws.open_in_menu = false; cx.stop_propagation(); cx.notify();
            }))
            .on_action(cx.listener(|ws, _: &CheckForUpdates, _, cx| { ws.check_updates(true, cx); ws.updates_open = true; cx.notify(); }))
            .on_action(cx.listener(|ws, _: &About, w, cx| { if ws.settings_page.is_none() { ws.toggle_settings(w, cx); } }))
            .on_action(cx.listener(|_, _: &Minimize, w, _| w.minimize_window()))
            .on_action(cx.listener(|_, _: &Zoom, w, _| w.zoom_window()))
            .on_action(cx.listener(|ws, _: &CloseTab, w, cx| if let Some(id) = ws.active_tab { ws.request_close_tab(id, w, cx) }))
            .on_action(cx.listener(|ws, _: &ReopenClosedTab, _, cx| ws.reopen_closed_tab(cx)))
            // Escape closes what is open over the window; with nothing open it goes on to the focused element, so
            // the terminal gets it (Esc interrupts Claude Code, a second one clears its input).
            .on_action(cx.listener(|ws, _: &CloseOverlay, w, cx| if !ws.close_overlay(w, cx) { cx.propagate(); }))
            // A resize follows the pointer wherever it goes. Element mouse listeners only fire where nothing covers
            // them (a peeking card does), so while dragging, moves and the release are taken at the window level.
            .when(self.mouse_swipe.is_some(), |d| {
                let this = cx.entity().downgrade();
                d.child(canvas(|_, _, _| {}, move |_, _, window, _| {
                    let t = this.clone();
                    window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture && ev.button == MouseButton::Left { let _ = t.update(cx, |ws, cx| if ws.mouse_swipe.is_some() { if ws.end_mouse_swipe() { cx.stop_propagation(); } ws.take_mouse_swipe_release(cx); cx.notify(); }); }
                    });
                    // The pointer may leave the sidebar while dragging it sideways: the list keeps following.
                    let t = this.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture && ev.pressed_button == Some(MouseButton::Left) { let _ = t.update(cx, |ws, cx| ws.mouse_swipe_move(ev.position, window, cx)); }
                    });
                }).absolute().top_0().left_0().size_0())
            })
            .when(self.drag.is_some(), |d| {
                let this = cx.entity().downgrade();
                d.cursor(if self.drag == Some(Drag::Bottom) { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight })
                    .child(canvas(|_, _, _| {}, move |_, _, window, _| {
                        let (t1, t2) = (this.clone(), this.clone());
                        window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Capture { let _ = t1.update(cx, |ws, cx| ws.on_drag_move(ev, window, cx)); }
                        });
                        window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                            if phase == DispatchPhase::Capture && ev.button == MouseButton::Left { let _ = t2.update(cx, |ws, cx| ws.end_drag(cx)); }
                        });
                    }).absolute().top_0().left_0().size_0())
            })
            .child(self.render_title_bar(&p, window, cx))
            // Setup and the welcome page are pages of their own: the whole window under the title bar.
            .when(self.setup_open && self.settings_page.is_none(), |d| d.child(div().flex_1().min_h_0().w_full().child(self.render_welcome(&p, window, cx))))
            .when(self.welcome_open && !self.setup_open && self.settings_page.is_none(), |d| d.child(div().flex_1().min_h_0().w_full().child(self.render_start(&p, window, cx))))
            .when(!((self.welcome_open || self.setup_open) && self.settings_page.is_none()), |d| d.child(h_flex().flex_1().min_h_0()
                // Settings take the whole body: their categories sit where the sidebar is, the page in the main card.
                .when(!left_hidden && self.settings_page.is_none(), |d| d.child(div().w(left_w).flex_shrink_0().h_full().child(self.panel(PanelKind::Left, window, cx))).child(self.render_handle(Drag::Left, &p, cx)))
                .when(left_hidden && self.settings_page.is_none(), |d| d.pl_2())
                .child(match &self.settings_page {
                    Some(page) => div().flex_1().h_full().pb_2().child(page.clone()).into_any_element(),
                    None => self.render_center(&p, window, cx).into_any_element(),
                })
                .when(!right_hidden, |d| d.child(self.render_handle(Drag::Right, &p, cx)).child(div().w(right_w).flex_shrink_0().h_full().pr_1().child(self.panel(PanelKind::Right, window, cx))))
                .when(right_hidden, |d| d.pr_2()))
            .child(self.render_bottom_bar(&p, cx)))
            .children(self.render_handle_hits(cx))
            // Auto-hide: a hidden sidebar peeks while the pointer is at its window edge or over it. Decided from the
            // pointer's position at the window level, so covering elements (the card itself, menus) can't flicker it.
            .when((left_hidden || self.state.layout.right_hidden) && auto_hide, |d| {
                let this = cx.entity().downgrade();
                d.child(canvas(|_, _, _| {}, move |_, _, window, _| {
                    let this = this.clone();
                    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
                        if phase == DispatchPhase::Capture { let vp = window.viewport_size(); let _ = this.update(cx, |ws, cx| ws.peek_track(ev.position, vp, cx)); }
                    });
                }).absolute().top_0().left_0().size_0())
            })
            // A hidden sidebar slides in over the content as a floating card while the pointer is at its edge.
            .children(self.peek_progress(0, window).filter(|_| left_hidden).map(|e| {
                let w = self.peek_w(true);
                div().id("left-peek-zone").absolute().top_0().bottom_0().left_0().w(w + px(14.))
                    .child(peek(&p, true, e).w(w).id("left-peek")
                        .child(peek_header(true, &p, cx))
                        .child(div().flex_1().min_h_0().child(self.panel(PanelKind::Left, window, cx))))
                    // Over the card's edge, half outside it: easy to catch.
                    .child(peek_resize(Drag::Left, self.handle_bounds[Drag::Left.index()].clone(), cx).left(w + px(6.) - px(5.)))
            }))
            .children(self.peek_progress(1, window).filter(|_| self.state.layout.right_hidden).map(|e| {
                let w = self.peek_w(false);
                div().id("right-peek-zone").absolute().top_0().bottom_0().right_0().w(w + px(14.))
                    .child(peek(&p, false, e).w(w).id("right-peek")
                        .child(peek_header(false, &p, cx))
                        .child(div().flex_1().min_h_0().child(self.panel(PanelKind::Right, window, cx))))
                    // The card's left edge is 8 px into the zone; the strip straddles it.
                    .child(peek_resize(Drag::Right, self.handle_bounds[Drag::Right.index()].clone(), cx).left(px(3.)))
            }))
            // Above the peeking cards, so their edge shows the grip too.
            .children(self.render_pill(&p))
            .when(self.whats_new_open, |d| d.child(div().id("news-scrim").absolute().inset_0().bg(hsla(0., 0., 0., if p.dark { 0.35 } else { 0.18 }))
                .on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| ws.close_whats_new(cx))))
                .child(drop_in(self.render_whats_new(&p, cx), self.pop_progress("whats-new", window))))
            .when_some(self.render_inline_confirm(&p, cx), |d, el| d.child(div().id("confirm-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.inline_confirm = None; cx.notify(); }))).child(el))
            .when(self.ship_menu, |d| d.child(div().id("ship-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.ship_menu = false; cx.notify(); }))).child(rise_in(self.render_ship_menu(&p, cx), self.pop_progress("ship-menu", window))))
            .when_some(self.branch_menu.clone(), |d, (base, input)| d.child(div().id("branch-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.branch_closed = ws.branch_menu.as_ref().map(|(b, _)| (*b, std::time::Instant::now())); ws.branch_menu = None; cx.notify(); })))
                .child(drop_in(self.render_branch_menu(base, &input, &p, cx), self.pop_progress("branch-menu", window))))
            .when(self.usage_open, |d| d.child(div().id("usage-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.usage_open = false; cx.notify(); }))).child({ let t = self.pop_progress("usage", window); let el = self.render_usage(&p, window, cx).into_any_element(); drop_in(el, t) }))
            .when(self.more_menu, |d| d.child(div().id("more-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.more_menu = false; cx.notify(); }))).child(drop_in(self.render_more_menu(&p, cx), self.pop_progress("more-menu", window))))
            .when(self.activity_open, |d| d.child(div().id("activity-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.activity_open = false; cx.notify(); }))).child(drop_in(self.render_activity(&p, cx), self.pop_progress("activity", window))))
            .when(self.transfers_open, |d| d.child(div().id("transfers-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.transfers_open = false; cx.notify(); }))).child(drop_in(self.render_transfers(&p, cx), self.pop_progress("transfers", window))))
            .when_some(self.render_file_hover(&p, cx), |d, el| d.child(el))
            .child(self.ticker.clone())
            .child(self.render_toasts(&p, cx))
            .when(self.app_update_open && self.pending_app_update().is_some(), |d| d.when(self.pop_pinned == Some("app"), |d| d.child(div().id("appupd-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.app_update_open = false; ws.pop_pinned = None; cx.notify(); })))).child(drop_in(self.render_app_update(&p, cx), self.pop_progress("app-update", window))))
            .when(self.updates_open, |d| d.when(self.pop_pinned == Some("cli"), |d| d.child(div().id("updates-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.updates_open = false; ws.pop_pinned = None; cx.notify(); })))).child(drop_in(self.render_updates(&p, cx), self.pop_progress("cli-updates", window))))
            .when(self.open_in_menu, |d| d.child(div().id("openin-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.open_in_menu = false; cx.notify(); }))).child(drop_in(self.render_open_in(&p, cx), self.pop_progress("open-in", window))))
            .when(self.view_menu, |d| d.child(div().id("view-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.view_menu = false; cx.notify(); })))
                .child({
                    let (hidden, folders) = (self.state.settings.browser_show_hidden, self.state.settings.browser_folders_first);
                    let right = if self.state.layout.right_hidden { px(60.) } else { self.right_w() + px(60.) };
                    let opt = |id: &'static str, label: &'static str, on: bool, is_hidden: bool, cx: &mut Context<Self>| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                        .child(div().w(px(14.)).when(on, |d| d.child(Icon::new(IconName::Check).size(px(13.)).text_color(p.text))))
                        .child(div().text_size(px(self.ui_size())).text_color(p.text).child(label))
                        .on_click(cx.listener(move |ws, _, _, cx| ws.toggle_browser_option(is_hidden, cx)));
                    popup(&p).id("display-options-menu").max_h((self.viewport_h.get() - px(TITLE_H + 98.)).max(px(0.))).overflow_y_scroll().top(px(TITLE_H + 82.)).right(self.popup_right(right, 220.)).w(self.popup_width(220.))
                        .child(div().px_2p5().pt_1p5().pb_1().text_size(px(self.ui_size() - 2.)).text_color(p.faint).child("Display"))
                        .child(opt("opt-hidden", "Show hidden files", hidden, true, cx))
                        .child(opt("opt-folders", "Folders first", folders, false, cx))
                }))
            .when(self.review_menu.is_some(), |d| d.child(div().id("review-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.review_menu = None; cx.notify(); }))).child(drop_in(self.render_review_menu(&p, cx), self.pop_progress("review-menu", window))))
            .when(self.new_menu, |d| d.child(div().id("newmenu-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.new_menu = false; cx.notify(); }))).child(drop_in(self.render_new_menu(&p, cx), self.pop_progress("render_new_menu", window))))
            .when_some(self.global_menu, |d, (i, y)| d.child(div().id("gmenu-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.global_menu = None; cx.notify(); }))).child(drop_in(self.render_global_menu(i, y, &p, cx), self.pop_progress("global-menu", window))))
            .when((self.project_picker.is_some() && self.picker_pinned) || self.project_menu.is_some(), |d| d.child(div().id("picker-scrim").absolute().inset_0()
                .on_mouse_down(MouseButton::Left, cx.listener(|ws, _, w, cx| { ws.project_picker = None; ws.project_menu = None; ws.refocus(w, cx); }))))
            .when_some(self.project_picker.clone(), |d, (picker, y)| {
                let top = (y - px(30.)).max(px(TITLE_H)).min((window.viewport_size().height - px(320.)).max(px(TITLE_H)));
                d.child(drop_in(div().absolute().top(top).left(self.popup_left(self.sidebar_right() + px(10.), 280.)).child(picker), self.pop_progress("picker", window)))
            })
            .when_some(self.project_menu.clone(), |d, (key, y)| d.child(drop_in(self.render_project_menu(&key, y, &p, cx), self.pop_progress("project-menu", window))))
            .when_some(self.worktree_menu.clone(), |d, (key, path, y)| d.child(div().id("wt-menu-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.worktree_menu = None; cx.notify(); })))
                .child(drop_in(self.render_worktree_menu(&key, &path, y, &p, cx), self.pop_progress("worktree-menu", window))))
            .when(self.sort_menu || self.filter_menu || self.icon_menu, |d| d.child(div().id("menu-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.sort_menu = false; ws.filter_menu = false; ws.icon_menu = false; cx.notify(); }))))
            .when(self.sort_menu, |d| d.child(drop_in(self.render_sort_menu(&p, cx), self.pop_progress("render_sort_menu", window))))
            .when(self.filter_menu, |d| d.child(drop_in(self.render_filter_menu(&p, cx), self.pop_progress("render_filter_menu", window))))
            .when(self.icon_menu, |d| d.child(drop_in(self.render_icon_menu(&p, cx), self.pop_progress("render_icon_menu", window))))
            .when(self.ws_menu, |d| d.child(div().id("ws-menu-scrim").absolute().inset_0().occlude().on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, cx| { ws.ws_menu = false; cx.notify(); }))).child(drop_in(self.render_workspace_menu(&p, cx), self.pop_progress("render_workspace_menu", window))))
            .when_some(self.search.clone(), |d, search| d.child(
                div().id("search-scrim").absolute().inset_0().flex().flex_col().items_center().justify_center().p_4().pb_8().bg(cx.theme().overlay)
                    .on_mouse_down(MouseButton::Left, cx.listener(|ws, _, w, cx| { ws.search = None; ws.refocus(w, cx); }))
                    .child(search)))
            .children(dialogs::render_panel(window, cx))
    }
}

impl Workspace {
    /// A transfer to this connection is running, or it is connecting to start one.
    pub(super) fn conn_busy(&self, conn_id: &str) -> bool {
        let tab_of = |tab: u64| self.remote(tab).is_some_and(|r| r.conn.id == conn_id);
        self.transfers.iter().any(|t| t.running && tab_of(t.tab))
            || self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Remote(r) if r.conn.id == conn_id && r.status == Status::Connecting))
    }

    /// A server row's upload state: what it is missing since the last upload, with a button to send it; or,
    /// before tracking starts, a button to say where the server stands.
    pub(super) fn upload_state(&self, conn: &Connection, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let Some(root) = self.current().map(|pr| pr.root.clone()) else { return div().into_any_element() };
        let key = crate::ui::upload_key(conn, &root);
        let id = SharedString::from(format!("upl-{}", conn.id));
        if !self.state.upload_marks.contains_key(&key) {
            let c = conn.clone();
            return small_button(id, "Track uploads", p).tip("Remember what this server has, to know what to upload next")
                .on_click(cx.listener(move |ws, _, w, cx| ws.track_uploads_panel(c.clone(), w, cx))).into_any_element();
        }
        let pending = self.pending_uploads.get(&key).cloned().unwrap_or_default();
        if pending.files.is_empty() {
            let tip = if pending.deleted > 0 { format!("Up to date. {} file{} deleted here may still be on the server.", pending.deleted, if pending.deleted == 1 { "" } else { "s" }) } else { "Everything since the last upload is on the server".to_string() };
            return div().id(id).flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).tip(tip).child("Up to date").into_any_element();
        }
        let n = pending.files.len();
        let c = conn.clone();
        let busy = self.conn_busy(&conn.id);
        let tip = format!("{n} file{} changed since the last upload{}", if n == 1 { "" } else { "s" },
            if pending.deleted > 0 { format!("; {} deleted here (remove those on the server yourself)", pending.deleted) } else { String::new() });
        h_flex().id(id).flex_shrink_0().h(px(24.)).px_2().gap_1p5().rounded(px(6.)).cursor_pointer().bg(p.warning.opacity(0.14)).hover(|d| d.bg(p.warning.opacity(0.22)))
            .tip(tip)
            .child(if busy { icons::spinner(12., p.warning).into_any_element() } else { Icon::new(IconName::Upload).size(px(12.)).text_color(p.warning).into_any_element() })
            .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.warning).child(if busy { "Uploading…".to_string() } else { format!("Upload {n}") }))
            .on_click(cx.listener(move |ws, _, w, cx| ws.upload_pending(c.clone(), w, cx)))
            .into_any_element()
    }

    /// Where a server stands, to start tracking uploads: as the project is now, or as of a recent commit.
    pub(super) fn track_uploads_panel(&mut self, conn: Connection, window: &mut Window, cx: &mut Context<Self>) {
        let commits: Vec<(String, String, String, String)> = self.commits.iter().take(20).map(|c| (c.hash.clone(), c.short.clone(), c.subject.clone(), c.when.clone())).collect();
        let this = cx.entity().downgrade();
        dialogs::open_panel(window, cx, move |panel, _, cx| {
            let p = Palette::new(cx.theme());
            let ui = metrics::body();
            let mut list = v_flex().gap_0p5();
            for (i, (hash, short, subject, when)) in commits.iter().enumerate() {
                let (t, c, h) = (this.clone(), conn.clone(), hash.clone());
                list = list.child(h_flex().id(("track-commit", i)).h(px(34.)).px_2().gap_2().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(div().flex_shrink_0().text_size(px(ui - 1.5)).text_color(p.faint).child(short.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(subject.clone()))
                    .child(div().flex_shrink_0().text_size(px(ui - 2.)).text_color(p.faint).child(when.clone()))
                    .on_click(move |_, w, cx| { dialogs::close_panel(w, cx); let (c, h) = (c.clone(), h.clone()); let _ = t.update(cx, |ws, cx| ws.track_uploads(c, Some(h), cx)); }));
            }
            let (t, c) = (this.clone(), conn.clone());
            panel.title(metrics::heading(format!("What does {} have?", conn.name))).size(px(460.))
                .child(div().text_size(px(ui)).text_color(p.muted).child("From then on Parcel keeps count: files you change or commit afterwards show as waiting for this server, and uploading them clears them."))
                .child(h_flex().id("track-now").p_3().gap_3().rounded(px(10.)).border_1().border_color(p.border).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(Icon::new(IconName::Check).size(px(15.)).text_color(p.success))
                    .child(v_flex().flex_1()
                        .child(div().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Everything is uploaded"))
                        .child(div().text_size(px(ui - 1.5)).text_color(p.faint).child("The server matches the project as it is now.")))
                    .on_click(move |_, w, cx| { dialogs::close_panel(w, cx); let c = c.clone(); let _ = t.update(cx, |ws, cx| ws.track_uploads(c, None, cx)); }))
                .child(div().pt_2().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Or: the last commit that went to the server"))
                .child(list)
        });
    }

    /// Right edge of the project list in window coordinates: the docked sidebar, or the peeking card when the
    /// sidebar is hidden. Menus and the project picker open from here so they never cover the list's buttons.
    fn sidebar_right(&self) -> Pixels {
        if !self.state.layout.left_hidden { return self.left_w(); }
        if self.left_peek || self.peek_card[0] { return px(6.) + self.peek_w(true); }
        px(170.)
    }

    fn popup_width(&self, preferred: f32) -> Pixels {
        px(preferred).min((self.viewport_w.get() - px(16.)).max(px(0.)))
    }

    fn popup_left(&self, preferred: Pixels, width: f32) -> Pixels {
        preferred.max(px(8.)).min((self.viewport_w.get() - self.popup_width(width) - px(8.)).max(px(8.)))
    }

    pub(super) fn popup_right(&self, preferred: Pixels, width: f32) -> Pixels {
        self.popup_left(preferred, width)
    }

    /// Resize handle: a small capsule on the panel edge that follows the pointer.
    /// Double-click resets the size; dragging a sidebar far enough closes it.
    /// Layout gap for a resize handle; it records its bounds. Interaction happens in `render_handle_hits`.
    fn render_handle(&self, kind: Drag, _p: &Palette, _cx: &mut Context<Self>) -> impl IntoElement {
        let vertical = kind == Drag::Bottom;
        let cell = self.handle_bounds[kind.index()].clone();
        div().relative().flex_shrink_0()
            .when(vertical, |d| d.h(px(8.)).w_full())
            .when(!vertical, |d| d.w(px(4.)).h_full())
            .child(canvas(move |bounds, _, _| cell.set(bounds), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
    }

    /// Generous grab areas over each handle (wider than the visible gap), drawn above the panels.
    fn render_handle_hits(&self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let mut out = vec![];
        for kind in [Drag::Left, Drag::Right, Drag::Bottom] {
            let visible = match kind { Drag::Left => !self.state.layout.left_hidden, Drag::Right => !(self.state.layout.right_hidden || self.settings_page.is_some()), Drag::Bottom => self.terminal_open };
            let b = self.handle_bounds[kind.index()].get();
            if !visible || b.size.width <= px(0.) { continue; }
            let slop = px(5.);
            let vertical = kind == Drag::Bottom;
            let el = div().id(match kind { Drag::Left => "hit-left", Drag::Right => "hit-right", Drag::Bottom => "hit-bottom" }).absolute()
                .when(vertical, |d| d.left(b.origin.x).w(b.size.width).top(b.origin.y - slop).h(b.size.height + slop * 2.).cursor_row_resize())
                .when(!vertical, |d| d.top(b.origin.y).h(b.size.height).left(b.origin.x - slop).w(b.size.width + slop * 2.).cursor_col_resize())
                .on_mouse_move(cx.listener(move |ws, ev: &MouseMoveEvent, _, cx| { ws.handle_hover = Some((kind, ev.position)); cx.notify(); }))
                .on_hover(cx.listener(move |ws, hovered: &bool, _, cx| if !*hovered && ws.drag != Some(kind) { ws.handle_hover = None; cx.notify(); }))
                .on_mouse_down(MouseButton::Left, cx.listener(move |ws, ev: &MouseDownEvent, _, cx| { ws.drag = Some(kind); ws.handle_hover = Some((kind, ev.position)); cx.stop_propagation(); cx.notify(); }))
                .on_mouse_up(MouseButton::Left, cx.listener(|ws, _, _, cx| ws.end_drag(cx)))
                .on_click(cx.listener(move |ws, ev: &ClickEvent, _, cx| if ev.click_count() == 2 {
                    match kind { Drag::Left => ws.state.layout.left_width = None, Drag::Right => ws.state.layout.right_width = None, Drag::Bottom => ws.state.layout.bottom_height = None }
                    ws.save_state(); cx.notify();
                }));
            out.push(el.into_any_element());
        }
        // While dragging, the resize cursor holds over everything the pointer crosses (rows and buttons would
        // otherwise show their hand).
        if let Some(kind) = self.drag {
            out.push(div().id("drag-cursor").absolute().top_0().left_0().size_full()
                .cursor(if kind == Drag::Bottom { CursorStyle::ResizeUpDown } else { CursorStyle::ResizeLeftRight }).into_any_element());
        }
        out
    }

    /// The capsule for the hovered or dragged handle, drawn above everything and centered on the content card's edge.
    /// It follows the pointer along the edge and stretches while pressed.
    fn render_pill(&self, p: &Palette) -> Option<AnyElement> {
        let (kind, pt) = self.handle_hover?;
        let b = self.handle_bounds[kind.index()].get();
        if b.size.width <= px(0.) { return None; }
        let active = self.drag == Some(kind);
        let thick = if active { px(11.) } else { px(10.) };
        let (rest, pressed) = (px(56.), px(66.));
        let len = if active { pressed } else { rest };
        // Edge of the content card: right side of the left gap, left side of the right gap, bottom of the card
        // above the bottom gap (the terminal below has no card of its own).
        let edge = match kind { Drag::Left => b.origin.x + b.size.width, Drag::Right => b.origin.x, Drag::Bottom => b.origin.y };
        // The grip stays on the panel's real edge, so it stops where the panel stops.
        // The capsule takes the accent while held, so the edge being dragged is the one that is lit.
        let base = div().absolute().rounded_full().bg(p.card).border_1().border_color(if active { p.accent.opacity(0.55) } else { p.card_border }).flex().items_center().justify_center()
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.25 } else { 0.07 }), offset: point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false }]);
        // Three dots, the plain "drag here" mark; a single bar would read as a scrollbar's thumb.
        let dot = move || div().size(px(3.)).rounded_full().bg(if active { p.accent } else { p.border_strong });
        let vertical = kind == Drag::Bottom;
        let el = if vertical {
            let x = (pt.x - len / 2.).max(b.origin.x + px(6.)).min(b.origin.x + b.size.width - len - px(6.));
            base.left(x).top(edge - thick / 2.).h(thick).child(h_flex().gap_1().child(dot()).child(dot()).child(dot()))
        } else {
            let y = (pt.y - len / 2.).max(b.origin.y + px(6.)).min(b.origin.y + b.size.height - len - px(6.));
            base.top(y).left(edge - thick / 2.).w(thick).child(v_flex().gap_1().child(dot()).child(dot()).child(dot()))
        };
        let (from, to) = if active { (rest, pressed) } else { (pressed, rest) };
        Some(el.with_animation(ElementId::Name(format!("pill-{}-{active}", kind.index()).into()), Animation::new(std::time::Duration::from_millis(160)).with_easing(ease_in_out), move |el, t| {
            let l = from + (to - from) * t;
            if vertical { el.w(l) } else { el.h(l) }
        }).into_any_element())
    }

    /// `text` with the current project's path taken out (or made relative) and the home folder as ~.
    fn short_paths(&self, text: &str) -> String {
        let mut out = text.to_string();
        if let Some(root) = self.current().map(|p| p.root.display().to_string()).filter(|r| !r.is_empty()) {
            if out == root { return String::new(); }
            out = out.replace(&format!(" · {root}"), "").replace(&format!("{root}{}", std::path::MAIN_SEPARATOR), "");
        }
        if let Some(home) = dirs::home_dir().map(|h| h.display().to_string()).filter(|h| !h.is_empty()) {
            if out.starts_with(&home) { out = out.replacen(&home, "~", 1); }
        }
        out
    }

    fn render_title_bar(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let status = match self.active() {
            Some(Tab { kind: TabKind::Remote(r), .. }) => match &r.status {
                Status::Connecting => format!("Connecting to {}…", r.conn.host),
                Status::Connected => format!("{} · {}", r.conn.name, r.cwd),
                // The full reason is on the page itself; the title only names what happened.
                Status::Failed(_) => format!("{} · Couldn't connect", r.conn.name),
                Status::Idle => format!("{} · Not connected", r.conn.name),
            },
            Some(Tab { kind: TabKind::File(f), .. }) => match &f.origin { FileOrigin::Local(path) => path.display().to_string(), FileOrigin::Remote { path, .. } => path.clone() },
            Some(Tab { kind: TabKind::Deploy(t), .. }) => format!("{} · {}", t.kind.label(), t.dir.display()),
            Some(Tab { kind: TabKind::Diff { path, .. }, .. }) => path.display().to_string(),
            Some(Tab { kind: TabKind::Preview(v), .. }) => v.source.clone(),
            Some(Tab { kind: TabKind::Home { root, .. }, .. }) => root.display().to_string(),
            Some(Tab { kind: TabKind::Changes(c), .. }) => c.root.display().to_string(),
            Some(Tab { kind: TabKind::Goals, .. }) => "Goals".to_string(),
            Some(Tab { kind: TabKind::Disk(_), .. }) => "Disk".to_string(),
            Some(Tab { kind: TabKind::Graph(_), .. }) => "Commit Graph".to_string(),
            Some(Tab { kind: TabKind::Terminal { view, .. }, .. }) => view.read(cx).cwd.display().to_string(),
            None => format!("Parcel · {}", self.workspace_title()),
        };
        // Paths read from the project: nothing at its root (the tab and the bottom bar name it), relative inside
        // it, ~ for home elsewhere. The full text is in the tooltip.
        let status_full = status.clone();
        let status = self.short_paths(&status);
        let running: Vec<&Transfer> = self.transfers.iter().filter(|t| t.running).collect();
        let failed = self.transfers.iter().any(|t| !t.running && !t.failed.is_empty());
        TitleBar::new()
            .bg(gpui::transparent_black())
            .border_0()
            .h(px(TITLE_H))
            .child(
                // Grouped right next to the window controls (TitleBar already leaves room for them),
                // with update and refresh at the right end of the sidebar column.
                h_flex().relative().h_full().flex_shrink_0().w(if self.state.layout.left_hidden { px(150.) } else { self.left_w() - px(if cfg!(target_os = "macos") { 72. } else { 0. }) }).pl(px(if cfg!(target_os = "macos") { 12. } else { 8. })).pr_2().gap(px(4.))
                    .child(bar_button_tip("toggle-left", IconName::PanelLeft, "Toggle sidebar (⌘B)", p, cx.listener(|ws, _, _, cx| ws.set_hidden(true, cx))))
                    .child(bar_button_tip("search", IconName::Search, "Search (⌘K)", p, cx.listener(|ws, _, w, cx| search::open(ws, w, cx))))
                    .child(div().w(px(6.)))
                    // App update: a filled circle; hover shows what's new.
                    .when(self.pending_app_update().is_some() && !matches!(self.update, UpdateStatus::Ready(..)), |d| d.child(
                        div().id("app-update-btn").tip("Parcel update").on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded_full().cursor_pointer()
                            .bg(p.update_button).hover(|d| d.bg(p.update_button_hover))
                            .child(if matches!(self.update, UpdateStatus::Downloading(..)) { icons::spinner(12., gpui::white()).into_any_element() } else { Icon::new(IconName::ArrowDown).size(px(13.)).text_color(gpui::white()).into_any_element() })
                            .on_hover(cx.listener(|ws, h: &bool, _, cx| ws.hover_pop("app", "btn", *h, cx)))
                            .on_click(cx.listener(|ws, _, _, cx| ws.click_pop("app", cx)))))
                    // CLI updates: the tool's own icon in a circle, turning into a spinner in its place while installing.
                    .when(!self.pending_cli_updates().is_empty() || self.cli_running.values().any(|s| s.is_none()), |d| {
                        let icon = tool_icon(self.pending_cli_updates().first().map(|u| u.key.as_str()).unwrap_or_default(), 13., p);
                        let busy = self.cli_running.values().any(|s| s.is_none());
                        d.child(h_flex().id("updates-btn").tip("Agent updates").on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).h(px(22.)).min_w(px(22.)).gap_0p5().flex_shrink_0().items_center().justify_center().rounded_full().cursor_pointer()
                            .bg(if self.updates_open || busy { p.hover_strong } else { p.hover }).hover(|d| d.bg(p.hover_strong))
                            .child(div().size(px(22.)).flex().items_center().justify_center().child(if busy { icons::spinner(12., p.muted).into_any_element() } else { icon.into_any_element() }))
                            .on_hover(cx.listener(|ws, h: &bool, _, cx| ws.hover_pop("cli", "btn", *h, cx)))
                            .on_click(cx.listener(|ws, _, _, cx| ws.click_pop("cli", cx))))
                    })
                    .child(div().flex_1())
                    .child(div().id("reload").tip("Reload projects")
                        .size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                        .child(if self.project_refreshes > 0 || self.refresh_spin_until.is_some_and(|t| std::time::Instant::now() < t) { icons::spinner(14., p.icon).into_any_element() } else { Icon::new(IconName::RefreshCw).size(px(14.)).text_color(p.icon).into_any_element() })
                        .on_click(cx.listener(|ws, _, _, cx| ws.reload_projects(cx))))
                    // Once downloaded, a "Restart to update" pill covers the buttons from the sidebar toggle up to
                    // the reload button, staying inside the sidebar column; it shortens with "…" when narrow.
                    .when(matches!(self.update, UpdateStatus::Ready(..)), |d| {
                        // Grows out of the round update button (ease-out), then the label fades in.
                        let t = self.pop_progress("restart-pill", window);
                        let e = 1. - (1. - t).powi(3);
                        let restarting = self.restarting;
                        d.child(h_flex().absolute().top_0().bottom_0().left(px(if cfg!(target_os = "macos") { 12. } else { 8. })).right(px(36.)).items_center()
                            .child(h_flex().id("app-restart-btn").on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).min_w_0().max_w(px(24. + 200. * e)).h(px(24.)).pl(px(5.5)).pr_2p5().gap_1p5().rounded_full().overflow_hidden()
                                .bg(p.update_button).text_color(gpui::white())
                                .when(!restarting, |d| d.cursor_pointer().hover(|d| d.bg(p.update_button_hover)))
                                .child(if restarting { icons::spinner(13., gpui::white()).into_any_element() } else { Icon::new(IconName::ArrowDown).size(px(13.)).flex_shrink_0().into_any_element() })
                                .child(div().min_w_0().truncate().opacity(((t - 0.35) / 0.65).clamp(0., 1.)).text_size(px(self.ui_size() - 1.)).font_weight(FontWeight::MEDIUM).child(if restarting { "Restarting…" } else { "Restart to update" }))
                                .on_hover(cx.listener(|ws, h: &bool, _, cx| ws.hover_pop("app", "btn", *h, cx)))
                                .cursor_pointer().on_click(cx.listener(|ws, _, _, cx| ws.begin_restart(cx)))))
                    }),
            )
            // With the deck showing, the title and the spend pill line up with the top strip's two ends (each strip
            // sits 12 px further in than the one in front), so the stack reads as one shape.
            .child({ let strips = self.deck_strips(cx); let inset = 12. * strips as f32;
                h_flex().flex_1().min_w_0().pl(px(if strips > 0 { inset } else { 16. })).when(strips > 0, |d| d.pr(px(inset))).gap_1()
                    // In Settings the title becomes a way back to where you were.
                    .when(self.settings_page.is_some(), |d| d.child(h_flex().id("settings-back").flex_shrink_0().h(px(22.)).pl_1().pr_2().gap_1().rounded(px(6.)).cursor_pointer()
                        .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                        .tip("Back (Esc)")
                        .text_size(px(self.ui_size())).text_color(p.text).hover(|d| d.bg(p.hover_strong))
                        .child(Icon::new(IconName::ChevronLeft).size(px(15.)).text_color(p.icon))
                        .child("Back to projects")
                        .on_click(cx.listener(|ws, _, w, cx| ws.toggle_settings(w, cx)))))
                    .when(self.settings_page.is_none(), |d| {
                        // What is happening elsewhere: "2 agents running".
                        let acts = self.activities(cx);
                        let (running, waiting) = (acts.iter().filter(|a| a.state == 0).count(), acts.iter().filter(|a| a.state == 1).count());
                        let idle_agents = acts.iter().filter(|a| a.state == 2 && a.agent.is_some()).count();
                        let summary = match (running, waiting) {
                            // Nothing running: the open agent sessions, quietly, so they are one click away.
                            (0, 0) if idle_agents > 0 => Some(format!("{idle_agents} {}", if idle_agents == 1 { "agent" } else { "agents" })),
                            (0, 0) => None,
                            (r, 0) => Some(format!("{r} {} running", if acts.iter().filter(|a| a.state == 0).all(|a| a.agent.is_some()) { if r == 1 { "agent" } else { "agents" } } else if r == 1 { "task" } else { "tasks" })),
                            (0, w) => Some(format!("{w} waiting for you")),
                            (r, w) => Some(format!("{r} running · {w} waiting")),
                        };
                        let anchor = self.activity_anchor.clone();
                        // The grid of every agent sits by the agents pill, so the way in and back out is where the agents are.
                        let grid_toggle = (self.settings_page.is_none() && self.deck_has_cards(cx)).then(|| {
                            div().id("deck-grid-toggle").tip(if self.deck_grid { "Back to the card (Esc)" } else { "All agents on one screen (⌥⌘O)" }).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer()
                                .when(self.deck_grid, |d| d.bg(p.control_press)).hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                                .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                                .child(Icon::new(IconName::LayoutGrid).size(px(13.)).text_color(if self.deck_grid { p.text } else { p.icon }))
                                .on_click(cx.listener(|ws, _, _, cx| ws.toggle_deck_grid(cx)))
                        });
                        d.children(grid_toggle).when_some(summary, |d, text| d.child(h_flex().id("activity-pill").relative().flex_shrink_0().h(px(22.)).px(px(7.)).gap_1p5().rounded(px(6.)).cursor_pointer()
                                .child(canvas(move |b, _, _| anchor.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                                .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                                .when(self.activity_open, |d| d.bg(p.hover_strong)).hover(|d| d.bg(p.hover_strong))
                                .when(running > 0, |d| d.child(icons::spinner(12., p.muted)))
                                .when(running == 0 && waiting > 0, |d| d.child(div().size(px(7.)).rounded_full().bg(p.warning)))
                                .child(div().text_size(px(self.ui_size())).text_color(p.text).child(text))
                                .on_click(cx.listener(move |ws, _, _, cx| { ws.activity_open = !ws.activity_open; ws.activity_hover = None; ws.activity_tab = if waiting > 0 { 1 } else { 3 }; cx.notify(); }))))
                            .child(div().id("title-status").flex_1().min_w_0().text_size(px(self.ui_size())).text_color(p.muted).truncate()
                                .when(status != status_full, |d| d.tip(status_full.clone())).child(swap_in(&format!("title-{status}"), div().truncate().child(status.clone()))))
                    })
                    .when(self.settings_page.is_some(), |d| d.child(div().flex_1()))
                    .when(self.settings_page.is_none(), |d| d.children(self.render_usage_pill(p, cx)))
                    .when(!self.transfers.is_empty(), |d| d.child(
                        h_flex().id("transfers-pill").tip("Transfers").on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).h(px(22.)).px(px(7.)).gap_1p5().rounded(px(6.)).bg(p.card).cursor_pointer().hover(|d| d.bg(p.window_solid))
                            // The same pill as the right panel's chosen tab.
                            .child(if !running.is_empty() { icons::spinner(13., p.icon).into_any_element() } else { Icon::new(if failed { IconName::CircleAlert } else { IconName::Check }).size(px(13.)).text_color(if failed { p.danger } else { p.icon }).into_any_element() })
                            .child(div().text_size(px(metrics::small())).text_color(p.muted).child(match running.first() { Some(t) => format!("{}/{}", t.done, t.total), None => "Transfers".into() }))
                            .child({ let cell = self.transfers_btn.clone(); canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
                            .on_click(cx.listener(|ws, _, _, cx| { ws.transfers_open = !ws.transfers_open; cx.notify(); })),
                    ))})
            .child(h_flex().flex_shrink_0().justify_end().pr(px(10.))
                .when(!(self.state.layout.right_hidden || self.settings_page.is_some()), |d| d.w(self.right_w() + px(4.)))
                .child(bar_button_tip("more-menu", IconName::Ellipsis, "More", p, cx.listener(|ws, _, _, cx| { ws.more_menu = !ws.more_menu; cx.notify(); })))
                .child(bar_button_tip("toggle-right", IconName::PanelRight, "Toggle right panel (⌥⌘B)", p, cx.listener(|ws, _, _, cx| ws.set_hidden(false, cx)))))
    }

    /// The title bar's ⋯ menu: appearance (Light / Dark / System) and Settings.
    fn render_more_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let mode = self.state.settings.theme_mode.clone();
        let row = |id: &'static str, icon: IconName, label: &'static str, checked: bool| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon))
            .child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child(label))
            .when(checked, |d| d.child(Icon::new(IconName::Check).size(px(13.)).text_color(p.accent)));
        v_flex().absolute().top(px(TITLE_H - 2.)).right(px(10.)).w(px(200.)).p(px(3.)).rounded(px(metrics::POPUP_RADIUS)).bg(p.peek).border_1().border_color(p.card_border).occlude()
            .shadow(popup_shadow(p))
            .child(row("theme-light", IconName::Sun, "Light", mode == "light").on_click(cx.listener(|ws, _, w, cx| ws.set_theme_mode("light", w, cx))))
            .child(row("theme-dark", IconName::Moon, "Dark", mode == "dark").on_click(cx.listener(|ws, _, w, cx| ws.set_theme_mode("dark", w, cx))))
            .child(row("theme-system", IconName::Monitor, "System", mode != "light" && mode != "dark").on_click(cx.listener(|ws, _, w, cx| ws.set_theme_mode("system", w, cx))))
            .child(div().h(px(1.)).mx_2().my_1().bg(p.border))
            .child(row("more-welcome", IconName::House, "Welcome", false).on_click(cx.listener(|ws, _, _, cx| { ws.more_menu = false; ws.settings_page = None; ws.welcome_open = true; ws.welcome_over = ws.active_tab; cx.notify(); })))
            .child(row("more-disk", IconName::HardDrive, "Disk Cleanup", false).on_click(cx.listener(|ws, _, _, cx| { ws.more_menu = false; ws.open_disk(cx); })))
            .child(row("more-grid", IconName::LayoutGrid, "All Agents", self.deck_grid).on_click(cx.listener(|ws, _, _, cx| { ws.more_menu = false; ws.toggle_deck_grid(cx); })))
            .child(row("more-settings", IconName::Settings, "Settings…", false).on_click(cx.listener(|ws, _, w, cx| { ws.more_menu = false; if ws.settings_page.is_none() { ws.toggle_settings(w, cx); } cx.notify(); })))
    }

    fn render_sidebar(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let font = cx.theme().font_family.clone();
        let ui = self.ui_size();
        // A session was opened: its row comes into view (from where it was drawn last frame), with a little
        // room above or below. A row not drawn yet (its project just unfolded) is tried again next frame.
        if let Some((key, left)) = self.reveal_sidebar.take() {
            let row = self.sidebar_rows.borrow().get(&key).copied();
            match row {
                Some(row) => {
                    let (sb, off, pad) = (self.sidebar_scroll.bounds(), self.sidebar_scroll.offset(), px(12.));
                    if sb.size.height > px(0.) {
                        if row.top() < sb.top() + pad { self.sidebar_scroll.set_offset(point(off.x, off.y + (sb.top() + pad - row.top()))); }
                        else if row.bottom() > sb.bottom() - pad { self.sidebar_scroll.set_offset(point(off.x, off.y - (row.bottom() - (sb.bottom() - pad)))); }
                    }
                }
                None if left > 0 => { self.reveal_sidebar.set(Some((key, left - 1))); window.request_animation_frame(); }
                None => {}
            }
        }
        let mut list = v_flex().w_full();
        let collapsed = self.projects_collapsed;
        list = list.child(self.render_goals_row(p, cx));
        list = list.child(h_flex().id("projects-header").group("projects-header").flex_shrink_0().h(px(28.)).ml_1().mr_1().pl(px(6.)).pr_1().mt_1().gap_1p5().rounded(px(7.)).cursor_pointer()
            .child(div().text_size(px(ui)).text_color(p.muted).child("Projects"))
            .child(div().when(!collapsed, |d| d.opacity(0.).group_hover("projects-header", |s| s.opacity(1.)))
                .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)).text_color(p.faint)))
            .when(collapsed, |d| d.child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(self.projects.len().to_string())))
            .child(div().flex_1())
            // Sort and filter, beside the +: faint at rest, in the accent while a choice other than the default
            // is on (so a shortened or reordered list never looks like the whole one).
            .when(!collapsed, |d| {
                let anchor = self.sort_anchor.clone();
                let sorted = self.sort_mode() != crate::store::SortMode::Manual;
                let filtered = self.state.project_filter != crate::store::ProjectFilter::All;
                let head_btn = |id: &'static str, tip: &'static str, icon: IconName, on: bool, open: bool| div().id(id).tip(tip).size(px(22.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer()
                    .when(open, |d| d.bg(p.control_hover)).hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .child(Icon::new(icon).size(px(13.)).text_color(if on { p.accent } else { p.faint }));
                // Shown while the pointer is over the sidebar (or a menu of theirs is open, or a filter hides projects).
                let keep = self.sort_menu || self.filter_menu || filtered;
                d.child(h_flex().gap(px(1.))
                    .when(!keep, |d| d.opacity(0.).group_hover("sidebar", |s| s.opacity(1.)))
                    .child(canvas(move |b, _, _| anchor.set(Some(b)), |_, _, _, _| {}).absolute().size_0())
                    .child(head_btn("projects-sort", "Sort projects", IconName::ArrowUpDown, sorted, self.sort_menu)
                        .on_click(cx.listener(|ws, _, _, cx| { cx.stop_propagation(); ws.sort_menu = !ws.sort_menu; ws.filter_menu = false; ws.ws_menu = false; ws.icon_menu = false; cx.notify(); })))
                    .child(head_btn("projects-filter", "Show only…", IconName::Funnel, filtered, self.filter_menu)
                        .on_click(cx.listener(|ws, _, _, cx| { cx.stop_propagation(); ws.filter_menu = !ws.filter_menu; ws.sort_menu = false; ws.ws_menu = false; ws.icon_menu = false; cx.notify(); }))))
            })
            // Add a project folder, like the Connections heading's +.
            .child(div().id("open-folder").tip("Open folder (⌘O)").size(px(26.)).flex().items_center().justify_center().rounded(px(7.)).hover(|d| d.bg(p.hover_strong))
                // The folder picker takes a moment to appear: a spinner in the plus's place until it does.
                .child(if self.folder_prompt { icons::spinner(12., p.icon).into_any_element() } else { thin_plus(12., p.icon).into_any_element() })
                .cursor_pointer().on_click(cx.listener(|ws, _, _, cx| { cx.stop_propagation(); ws.open_folder(cx); })))
            .on_click(cx.listener(|ws, _, _, cx| { ws.projects_collapsed = !ws.projects_collapsed; cx.notify(); })));
        if !collapsed {
        if self.projects.is_empty() {
            list = list.child(empty_row("projects-empty", IconName::FolderPlus, "Add a project folder", "Open folder (⌘O)", ui, p)
                .on_click(cx.listener(|ws, _, _, cx| ws.open_folder(cx))));
        }
        let keep = self.project_filter_keys(cx);
        if let Some(k) = &keep {
            if !self.projects.is_empty() && !self.projects.iter().any(|p| k.contains(&p.key)) {
                list = list.child(empty_row("projects-filtered", IconName::Funnel, "No project matches · Show all", "Show every project", ui, p)
                    .on_click(cx.listener(|ws, _, _, cx| ws.set_project_filter(crate::store::ProjectFilter::All, cx))));
            }
        }
        for project in self.sidebar_order() {
            if keep.as_ref().is_some_and(|k| !k.contains(&project.key)) { continue; }
            let key = project.key.clone();
            let selected = self.selected.as_ref() == Some(&project.key);
            let expanded = self.expanded.contains(&project.key);
            let add_root = project.root.clone();
            let deploys = self.deploy_targets(&project.root);
            // Project row: the whole row highlights on hover; ⋯ and + on the right;
            // clicking opens the project's picker beside the sidebar, the chevron expands it in place.
            let (chev_key, more_key, pick_key) = (key.clone(), key.clone(), key.clone());
            // Exactly what opening it lists (see below): an error, servers that belong to no app, and apps in
            // subfolders with a command or a server. The project folder itself is the row, so it doesn't count.
            let has_children = project.error.is_some() || project.worktrees.len() > 1 || {
                let mut dirs: Vec<PathBuf> = vec![];
                for t in deploys { if !dirs.contains(&t.dir) { dirs.push(t.dir.clone()); } }
                project.connections.iter().any(|c| app_dir(&project.root, &dirs, c).is_none())
                    || dirs.iter().filter(|d| **d != project.root).any(|d| deploys.iter().any(|t| &t.dir == d && !t.commands.is_empty())
                        || project.connections.iter().any(|c| app_dir(&project.root, &[d.clone()], c).as_ref() == Some(d)))
            };
            let menu_open = self.project_menu.as_ref().is_some_and(|(k, _)| k == &project.key);
            let creating = self.worktree_busy.contains(&project.key);
            let picker_open = self.project_picker.as_ref().is_some_and(|(p, _)| p.read(cx).key == project.key);
            list = list.child(
                super::reorder::draggable(h_flex().id(SharedString::from(format!("project-{}", project.key))), super::reorder::DragKind::Project(self.order_key(), project.key.clone()), project.name.clone(), p, cx.entity().downgrade()).group("project-row")
                    // Rows that changed place during a drag glide there (38 px a row with its margin); the one in
                    // hand is lifted.
                    .top(px(self.slide(&project.key) * 38.))
                    .when(self.is_dragged(&project.key), |d| d.bg(p.row_active))
                    .on_hover({ let k = project.key.clone(); cx.listener(move |ws, hovered: &bool, _, cx| {
                        if *hovered { if ws.icon_hover.as_ref() != Some(&k) { ws.icon_hover = Some(k.clone()); cx.notify(); } }
                        else if ws.icon_hover.as_ref() == Some(&k) { ws.icon_hover = None; ws.icon_unhover = Some(k.clone()); cx.notify(); }
                    }) })
                    .relative().flex_shrink_0().ml_1().mr_1().mt(px(1.)).pl(px(6.)).pr(px(6.)).h(px(30.)).gap_1p5().rounded(px(8.)).cursor_pointer()
                    .child({ let (rows, k) = (self.sidebar_rows.clone(), format!("project:{}", project.key)); canvas(move |b, _, _| { rows.borrow_mut().insert(k.clone(), b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
                    // A selected row keeps its tone under the pointer, so its hover actions fade into exactly it.
                    .when(selected || menu_open || picker_open, |d| d.bg(p.row_active)).when(!(selected || menu_open || picker_open), |d| d.hover(|d| d.bg(p.row_hover)))
                    // The icon grows a little on hover, over its own slot so the name doesn't move.
                    .child(div().relative().flex_shrink_0().size(px(22.)).child({
                        // Eases up to 30 px while the row is hovered and back down after, over its own slot.
                        let icon = div().absolute().child(project_avatar(&project.avatar, project.app_icon.as_ref(), project.logo.as_ref(), p));
                        let at = |d: Div, k: f32| { let s = 22. + 8. * k; d.top(px((22. - s) / 2.)).left(px((22. - s) / 2.)).size(px(s)) };
                        let ease = |t: f32| 1. - (1. - t).powi(3);
                        if self.icon_hover.as_ref() == Some(&project.key) {
                            icon.with_animation(SharedString::from(format!("icon-in-{}", project.key)), Animation::new(std::time::Duration::from_millis(160)).with_easing(ease), move |d, t| at(d, t)).into_any_element()
                        } else if self.icon_unhover.as_ref() == Some(&project.key) {
                            icon.with_animation(SharedString::from(format!("icon-out-{}", project.key)), Animation::new(std::time::Duration::from_millis(140)).with_easing(ease), move |d, t| at(d, 1. - t)).into_any_element()
                        } else { at(icon, 0.).into_any_element() }
                    }))
                    // The name takes the room it needs; when it doesn't fit, hovering scrolls it to show the rest.
                    .child({
                        let full = f32::from(text_width(window, &font, &project.name, ui, FontWeight::MEDIUM));
                        let room = self.name_room.borrow().get(&project.key).copied().unwrap_or(full);
                        let hovered = self.icon_hover.as_ref() == Some(&project.key);
                        // On hover the action group covers the row's end: scroll far enough to clear it.
                        // The width the action group covers at the row's end: its buttons, the gap before them and its inset.
                        let actions = (2. + has_children as u8 as f32 + project.can_worktree as u8 as f32) * 20. + 14.;
                        // The text area itself ends before the buttons on hover (they paint no background), so the
                        // room measured already leaves them out.
                        let overflow = (full - room).max(0.);
                        let rooms = self.name_room.clone();
                        let k = project.key.clone();
                        let text = div().whitespace_nowrap().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(project.name.clone());
                        let inner = if hovered && overflow > 1. {
                            // Waits a moment, glides just far enough to show the end, holds, and glides back.
                            let travel = (overflow / 45.).max(0.4);
                            let (wait, hold) = (0.7, 1.2);
                            let total = wait + travel + hold + travel;
                            text.with_animation(SharedString::from(format!("marquee-{}", project.key)), Animation::new(std::time::Duration::from_secs_f32(total)), move |d, t| {
                                let at = t * total;
                                let k = if at < wait { 0. } else if at < wait + travel { (at - wait) / travel } else if at < wait + travel + hold { 1. } else { 1. - (at - wait - travel - hold) / travel };
                                let k = k.clamp(0., 1.);
                                let k = k * k * (3. - 2. * k);
                                d.ml(px(-overflow * k))
                            }).into_any_element()
                        } else { text.w_full().overflow_hidden().text_ellipsis().into_any_element() };
                        // Fills the row's free width, so its size (the room measured) doesn't follow the moving text.
                        // The text stops short of the buttons the moment they show (the group's hover, not the pointer
                        // tracking that drives the icon), so the name is never drawn under them.
                        div().relative().flex_1().min_w_0().overflow_hidden().mr(px(if menu_open || picker_open || creating { actions } else { 0. }))
                            .group_hover("project-row", move |s| s.mr(px(actions)))
                            .child(canvas(move |b, _, _| { rooms.borrow_mut().insert(k.clone(), f32::from(b.size.width)); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                            .child(inner)
                    })
                    // Hover actions, one group over the end of the row (the name keeps the whole width at rest):
                    // › (when there is something under the project), new worktree (git repositories), ⋯ and +. Visible
                    // on hover, while a menu is open and while a worktree is being made.
                    // An opaque ground in the row's own tone, fading in from the left, so a long name slides under the
                    // buttons instead of showing through them (the row's tint is translucent).
                    .child(h_flex().absolute().top(px(5.)).bottom(px(5.)).right(px(3.)).pl(px(18.)).items_center().rounded_r(px(7.))
                        .bg({ let ground = if selected || menu_open || picker_open { p.row_solid } else { p.row_solid_hover };
                            linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.22)) })

                        .when(!(menu_open || picker_open || creating), |d| d.opacity(0.).group_hover("project-row", |s| s.opacity(1.)))
                        .when(has_children, |d| d.child(div().id(SharedString::from(format!("chev-{}", project.key))).tip(match (expanded, project.worktrees.len() > 1) { (true, true) => "Hide worktrees", (false, true) => "Show worktrees", (true, false) => "Hide apps", (false, false) => "Show apps" }).on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, _| ws.row_click_guard.set(true))).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.)).hover(|d| d.bg(p.row_solid_hover))
                            .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(13.)).text_color(p.icon))
                            .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.toggle_expanded(chev_key.clone(), cx); }))))
                        // A new worktree, made at once (named for you); spins until ready.
                        .when(project.can_worktree, |d| { let k = project.key.clone();
                            d.child(div().id(SharedString::from(format!("new-wt-{}", project.key))).tip(if creating { "Creating a worktree…" } else { "New worktree" }).on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, _| ws.row_click_guard.set(true))).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.))
                                .child(if creating { icons::spinner(12., p.icon).into_any_element() } else { Icon::new(IconName::GitBranchPlus).size(px(13.)).text_color(p.icon).into_any_element() })
                                .when(!creating, |d| d.hover(|d| d.bg(p.row_solid_hover)).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.new_worktree(k.clone(), w, cx); })))) })
                        .child(div().id(SharedString::from(format!("more-{}", project.key))).tip("More").on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, _| ws.row_click_guard.set(true))).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.))
                            .hover(|d| d.bg(p.row_solid_hover))
                            .child(Icon::new(IconName::Ellipsis).size(px(13.)).text_color(p.icon))
                            .cursor_pointer().on_click(cx.listener(move |ws, ev: &ClickEvent, _, cx| { cx.stop_propagation(); ws.row_click_guard.set(true); ws.project_picker = None; ws.picker_pinned = false; ws.project_menu = if ws.project_menu.as_ref().is_some_and(|(k, _)| k == &more_key) { None } else { Some((more_key.clone(), ev.position().y)) }; cx.notify(); })))
                        .child(div().id(SharedString::from(format!("add-{}", project.key))).tip("Add server").on_mouse_down(MouseButton::Left, cx.listener(|ws, _, _, _| ws.row_click_guard.set(true))).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.))
                            .hover(|d| d.bg(p.row_solid_hover))
                            .child(thin_plus(11., p.icon))
                            .cursor_pointer().on_click(cx.listener(move |ws, _, window, cx| { cx.stop_propagation(); form::open(ws, None, Some(add_root.clone()), window, cx); }))))
                    .on_mouse_move({ let hover_key = pick_key.clone(); cx.listener(move |ws, ev: &MouseMoveEvent, w, cx| {
                        if ws.dragging_now() { return; }
                        let current = ws.project_picker.as_ref().map(|(p, _)| p.read(cx).key.clone());
                        if ws.expanded.contains(&hover_key) {
                            if current.as_ref() == Some(&hover_key) { ws.project_picker = None; cx.notify(); }
                        } else if ws.project_menu.is_none() && !ws.picker_pinned && current.as_ref() != Some(&hover_key) {
                            let row_y = ev.position.y;
                            search::open_project(ws, hover_key.clone(), row_y, false, w, cx);
                        }
                    }) })
                    .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| {
                        if ws.row_click_guard.replace(false) || ws.dragging_now() { return; }
                        ws.project_menu = None;
                        ws.project_picker = None;
                        ws.picker_pinned = false;
                        ws.select_project(pick_key.clone(), cx);
                    })),
            );
            // Opened with nothing under it (no apps, servers or error): nothing drawn, so the row doesn't jump.
            let mut apps: Option<AnyElement> = None;
            // Opening a project lists its rows one after another: each rises a few pixels and fades in. A row
            // with a name (a worktree) keeps its own animation however the list changes; the others go by place.
            let key_anim = project.key.clone();
            let mut order = 0usize;
            let mut rise = move |name: Option<String>, el: AnyElement| -> AnyElement {
                let i = order; order += 1;
                let delay = (i as f32 * 0.035).min(0.3);
                let id = match name { Some(n) => format!("expand-{key_anim}-{n}"), None => format!("expand-{key_anim}-{i}") };
                div().w_full().child(el).with_animation(ElementId::Name(id.into()),
                    Animation::new(std::time::Duration::from_secs_f32(0.22 + delay)).with_easing(move |t| {
                        let k = ((t * (0.22 + delay) - delay) / 0.22).clamp(0., 1.);
                        1. - (1. - k).powi(3)
                    }),
                    |d, t| d.opacity(t).relative().top(px(-6. * (1. - t)))).into_any_element()
            };
            if expanded && has_children {
                let mut children = v_flex().w_full().gap(px(2.)).pt(px(2.));
                let mut rows = 0usize;
                if let Some(err) = &project.error {
                    children = children.child(rise(None, div().flex_shrink_0().ml(px(CHILD_ML + 25.)).mr_4().py_1().text_size(px((ui - 2.).max(10.))).text_color(p.danger).child(err.clone()).into_any_element()));
                    rows += 1;
                }
                // One row per app (folder with build or deploy tools). Its servers live on its page and show
                // here only as status chips; servers that belong to no app keep their own one-line rows.
                let mut dirs: Vec<PathBuf> = vec![];
                for t in deploys { if !dirs.contains(&t.dir) { dirs.push(t.dir.clone()); } }
                for conn in project.connections.iter().filter(|c| app_dir(&project.root, &dirs, c).is_none()) { children = children.child(rise(None, self.server_row(conn, p, cx).into_any_element())); rows += 1; }
                // Five apps unless expanded; the open one and those running a command always show.
                let all_apps = self.sidebar_more.contains(&format!("apps:{}", project.key));
                let busy = |d: &PathBuf| self.running_cmds.keys().any(|(rd, _)| rd == d) || self.active().is_some_and(|tab| matches!(&tab.kind, TabKind::Deploy(t) if &t.dir == d));
                // Only apps there is something to do with: a command to run or a server to open.
                // The project folder itself is the project row (its page holds its commands), so only subfolders.
                let dirs: Vec<PathBuf> = dirs.into_iter().filter(|d| d != &project.root).filter(|d| deploys.iter().any(|t| &t.dir == d && !t.commands.is_empty())
                    || project.connections.iter().any(|c| app_dir(&project.root, &[d.clone()], c).as_ref() == Some(d))).collect();
                let mut shown = 0;
                for dir in &dirs {
                    if !all_apps && shown >= 5 && !busy(dir) { continue; }
                    shown += 1;
                    let group: Vec<&crate::deploy::Target> = deploys.iter().filter(|t| &t.dir == dir).collect();
                    let conns: Vec<&Connection> = project.connections.iter().filter(|c| app_dir(&project.root, &dirs, c).as_ref() == Some(dir)).collect();
                    // The folder's own name; its path from the project root goes in the tooltip.
                    let (title, rel) = if *dir == project.root { ("Project root".to_string(), String::new()) } else {
                        let rel = dir.strip_prefix(&project.root).unwrap_or(dir).display().to_string();
                        (dir.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| rel.clone()), rel)
                    };
                    children = children.child(rise(None, self.deploy_row(&group, title, rel, &conns, p, cx).into_any_element()));
                    rows += 1;
                }
                let hidden_apps = dirs.len().saturating_sub(shown);
                if hidden_apps > 0 || all_apps && dirs.len() > 5 {
                    let k = format!("apps:{}", project.key);
                    children = children.child(rise(None, more_row(SharedString::from(format!("apps-more-{}", project.key)), if all_apps { "Show fewer".into() } else { format!("{hidden_apps} more app{}", if hidden_apps == 1 { "" } else { "s" }) }, ui, p)
                        .on_click(cx.listener(move |ws, _, _, cx| { if !ws.sidebar_more.remove(&k) { ws.sidebar_more.insert(k.clone()); } cx.notify(); })).into_any_element()));
                    rows += 1;
                }
                // Nothing under the project: nothing to show (the row's + adds a server).
                if rows > 0 { apps = Some(children.into_any_element()); }
            }
            // A worktree being made: what it is at, under the project ("Preparing worktree").
            if let Some(step) = self.worktree_step.get(&project.key) {
                list = list.child(h_flex().flex_shrink_0().ml(px(CHILD_ML)).mr_1().pl_2().pr_2().h(px(28.)).gap_2()
                    .child(div().size(px(15.)).flex().items_center().justify_center().child(icons::spinner(12., p.icon)))
                    .child(div().flex_1().min_w_0().truncate().child(shimmer(SharedString::from(format!("wt-prep-{}", project.key)), format!("Preparing worktree · {step}"), p.muted)).text_size(px(ui - 0.5))));
            }
            // Its worktrees: one row each under the project, the main folder first, folding with the project (the
            // arrow on its row). The apps of the one in use open under its row. Five unless asked for more; the
            // one in use always shows.
            if project.worktrees.len() > 1 && expanded {
                let all = self.sidebar_more.contains(&format!("wts:{}", project.key));
                let mut shown = 0;
                for w in &project.worktrees {
                    let current = w.path == project.root;
                    if !all && shown >= 5 && !current { continue; }
                    shown += 1;
                    list = list.child(rise(Some(w.path.display().to_string()), self.worktree_row(&project, w, p, cx)));
                    // Its apps sit one level deeper, a hairline dropping from the worktree's icon (CHILD_ML + 8 + 7.5)
                    // beside them; the rows keep their own backgrounds, the line stays left of them.
                    if current { if let Some(a) = apps.take() {
                        list = list.child(div().relative().w_full().pl(px(18.)).child(a)
                            .child(div().absolute().top(px(-2.)).bottom(px(4.)).left(px(CHILD_ML + 15.5)).w(px(1.)).bg(Guides::color(p))));
                    } }
                }
                let hidden = project.worktrees.len().saturating_sub(shown);
                if hidden > 0 || all && project.worktrees.len() > 5 {
                    let k = format!("wts:{}", project.key);
                    list = list.child(more_row(SharedString::from(format!("wts-more-{}", project.key)), if all { "Show fewer".into() } else { format!("{hidden} more worktree{}", if hidden == 1 { "" } else { "s" }) }, ui, p)
                        .on_click(cx.listener(move |ws, _, _, cx| { if !ws.sidebar_more.remove(&k) { ws.sidebar_more.insert(k.clone()); } cx.notify(); })));
                }
            }
            if let Some(a) = apps { list = list.child(a); }
        }
        }

        // Connections that are not tied to a project: their own section under Projects, listed the same way.
        let globals_open = self.globals_open;
        list = list.child(h_flex().id("globals-header").group("globals-header").flex_shrink_0().h(px(28.)).ml_1().mr_1().pl(px(6.)).pr_1().mt_3().gap_1p5().rounded(px(7.)).cursor_pointer()
            .child(div().text_size(px(ui)).text_color(p.muted).child("Connections"))
            .child(div().when(globals_open, |d| d.opacity(0.).group_hover("globals-header", |s| s.opacity(1.)))
                .child(Icon::new(if globals_open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).text_color(p.faint)))
            .when(!globals_open && !self.globals.is_empty(), |d| d.child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(self.globals.len().to_string())))
            .child(div().flex_1())
            .child(div().id("import-global").tip("Import connections").size(px(26.)).flex().items_center().justify_center().rounded(px(7.)).hover(|d| d.bg(p.hover_strong))
                .opacity(0.).group_hover("globals-header", |s| s.opacity(1.))
                .child(Icon::new(IconName::Download).size(px(14.)).text_color(p.icon))
                .cursor_pointer().on_click(cx.listener(|ws, _, w, cx| { cx.stop_propagation(); ws.import_connections(w, cx); })))
            .child(div().id("add-global").tip("New connection (⌘N)").size(px(26.)).flex().items_center().justify_center().rounded(px(7.)).hover(|d| d.bg(p.hover_strong))
                .child(thin_plus(12., p.icon))
                .cursor_pointer().on_click(cx.listener(|ws, _, window, cx| { cx.stop_propagation(); form::open(ws, None, None, window, cx); })))
            .on_click(cx.listener(|ws, _, _, cx| { ws.globals_open = !ws.globals_open; ws.state.connections_folded = !ws.globals_open; ws.save_state(); cx.notify(); })));
        if globals_open {
            if let Some(err) = &self.globals_error { list = list.child(div().mx_4().text_size(px((ui - 2.).max(10.))).text_color(p.danger).child(err.clone())); }
            if self.globals.is_empty() {
                list = list.child(empty_row("globals-empty", IconName::Plus, "Add a connection", "New connection (⌘N)", ui, p)
                    .on_click(cx.listener(|ws, _, w, cx| form::open(ws, None, None, w, cx))));
                list = list.child(empty_row("globals-import", IconName::Download, "Import connections…", "FileZilla, ForkLift, Cyberduck, Transmit, SSH config", ui, p)
                    .on_click(cx.listener(|ws, _, w, cx| ws.import_connections(w, cx))));
            }
            // Ungrouped connections first, then one collapsible folder per group (sorted by name).
            for (i, conn) in self.globals.iter().enumerate().filter(|(_, c)| c.group.is_empty()) { let w = text_width(window, &font, &conn.name, ui, FontWeight::MEDIUM); list = list.child(self.global_row(i, conn, w, false, p, cx)); }
            let mut groups: Vec<&str> = self.globals.iter().map(|c| c.group.as_str()).filter(|g| !g.is_empty()).collect();
            groups.sort_by_key(|g| g.to_lowercase()); groups.dedup();
            for (gi, g) in groups.into_iter().enumerate() {
                let collapsed = self.state.collapsed_groups.contains(g);
                let count = self.globals.iter().filter(|c| c.group == g).count();
                let key = g.to_string();
                list = list.child(h_flex().id(("conn-group", gi)).group("conn-group").flex_shrink_0().h(px(30.)).ml_1().mr_1().mt(px(2.)).pl_2().pr(px(10.)).gap_2().rounded(px(9.)).cursor_pointer().hover(|d| d.bg(p.row_hover))
                    .child(div().size(px(22.)).flex().flex_shrink_0().items_center().justify_center().child(Icon::new(if collapsed { IconName::Folder } else { IconName::FolderOpen }).size(px(14.)).text_color(p.icon)))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(g.to_string()))
                    .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(count.to_string()))
                    .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(12.)).text_color(p.faint))
                    .on_click(cx.listener(move |ws, _, _, cx| { if !ws.state.collapsed_groups.remove(&key) { ws.state.collapsed_groups.insert(key.clone()); } ws.save_state(); cx.notify(); })));
                if !collapsed {
                    for (i, conn) in self.globals.iter().enumerate().filter(|(_, c)| c.group == g) { let w = text_width(window, &font, &conn.name, ui, FontWeight::MEDIUM); list = list.child(self.global_row(i, conn, w, true, p, cx)); }
                }
            }
        }

        v_flex().size_full().relative()
            .child(swipe_capture(cx.entity().downgrade(), Workspace::swipe_sidebar))
            .child(h_flex().group("ws-header").flex_shrink_0().h(px(36.)).ml(px(10.)).mr_2().pr_1().gap(px(2.))
                // The icon: change it. The name: switch workspace.
                .child(div().id("ws-icon").tip("Change icon").size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(match self.workspace_icon() {
                        Some(e) => div().text_size(px(metrics::body() + 1.)).line_height(px(16.)).child(e).into_any_element(),
                        None => Icon::new(IconName::LayoutGrid).size(px(15.)).text_color(p.icon).into_any_element(),
                    })
                    .on_click(cx.listener(|ws, _, _, cx| { ws.icon_menu = !ws.icon_menu; ws.ws_menu = false; ws.sort_menu = false; cx.notify(); })))
                .child(div().id("ws-title").tip("Switch workspace").min_w_0().px(px(3.)).py_0p5().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .text_size(px(13.5)).font_weight(FontWeight::MEDIUM).text_color(p.text).truncate().child(self.workspace_title())
                    .on_click(cx.listener(|ws, _, _, cx| { ws.ws_menu = !ws.ws_menu; ws.sort_menu = false; ws.icon_menu = false; cx.notify(); })))
                .child(div().flex_1()))
            .child(div().id("sidebar-scroll").group("sidebar").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().track_scroll(&self.sidebar_scroll).pb_3()
                // Folders dragged in from Finder become projects. As with uploads, drag moves say what is over the
                // list and the release is taken here (a drag from another app never "hovers" an element).
                .when(cx.has_active_drag() && self.sidebar_drop.is_some(), |d| d.bg(p.selected))
                .on_drag_move(cx.listener(|ws, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let over = ev.bounds.contains(&ev.event.position);
                    let dirs: Vec<PathBuf> = ev.drag(cx).paths().iter().filter(|p| p.is_dir()).cloned().collect();
                    let was = ws.sidebar_drop.is_some();
                    if over && !dirs.is_empty() { ws.sidebar_drop = Some(dirs); } else if was { ws.sidebar_drop = None; }
                    if ws.sidebar_drop.is_some() != was { cx.notify(); }
                }))
                .child(canvas(|_, _, _| {}, {
                    let this = cx.entity().downgrade();
                    move |_, _, window, _| {
                        let this = this.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture { return; }
                            let _ = this.update(cx, |ws, cx| {
                                let Some(dirs) = ws.sidebar_drop.take() else { return };
                                cx.notify();
                                if !cx.has_active_drag() { return; }
                                cx.stop_active_drag(window);
                                cx.stop_propagation();
                                ws.open_projects(dirs, cx);
                            });
                        });
                    }
                }).absolute().size_0())
                .child({ let (dx, alpha) = self.ws_swipe_offset(window); div().id("ws-swipe").relative().left(px(dx)).opacity(alpha)
                    .on_mouse_down(MouseButton::Left, cx.listener(|ws, ev: &MouseDownEvent, _, _| { ws.end_mouse_swipe(); ws.mouse_swipe = Some((ev.position, 0., false)); }))
                    .on_mouse_move(cx.listener(|ws, ev: &MouseMoveEvent, w, cx| if ev.pressed_button == Some(MouseButton::Left) { ws.mouse_swipe_move(ev.position, w, cx) } else if ws.mouse_swipe.is_some() { ws.end_mouse_swipe(); cx.notify(); }))
                    // A drag that moved the list is not a click on the row under it.
                    .capture_any_mouse_up(cx.listener(|ws, _, _, cx| if ws.mouse_swipe.is_some() { if ws.end_mouse_swipe() { cx.stop_propagation(); } ws.take_mouse_swipe_release(cx); cx.notify(); }))
                    .child(list) })
                .on_hover(cx.listener(|ws, h: &bool, _, cx| if !*h && !ws.picker_pinned && ws.project_picker.is_some() {
                    // Give the pointer a moment to reach the picker before closing.
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(std::time::Duration::from_millis(180)).await;
                        let _ = this.update(cx, |ws, cx| if !ws.picker_hovered && !ws.picker_pinned { ws.project_picker = None; cx.notify(); });
                    }).detach();
                })))
    }

    fn render_app_update(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let Some(rel) = self.pending_app_update() else { return div().into_any_element() };
        let (title, action) = match &self.update {
            UpdateStatus::Ready(..) => ("Update ready".to_string(), None),
            UpdateStatus::Downloading(_, f) => (format!("Downloading · {:.0}%", f * 100.), None),
            UpdateStatus::Failed(_) => ("Update failed".to_string(), Some("Retry")),
            _ => (format!("Parcel {}", rel.version), Some("Update")),
        };
        let channel = if self.state.settings.update_channel == "nightly" { "Nightly" } else { "Stable" };
        let changes = rel.all_changes();
        let kinds = [("new", "New"), ("fixed", "Fixed"), ("faster", "Faster"), ("improved", "Improved")];
        let counts: Vec<(&str, &str, usize)> = kinds.iter().map(|(k, l)| (*k, *l, changes.iter().filter(|c| c.kind == *k).count())).filter(|(_, _, n)| *n > 0).collect();
        let current = if counts.iter().any(|(k, _, _)| *k == self.notes_kind) { self.notes_kind.clone() } else { counts.first().map(|c| c.0.to_string()).unwrap_or_default() };
        let mut tabs = h_flex().p(px(2.)).gap_0p5().rounded_full().bg(p.hover);
        for (k, label, n) in &counts {
            let (k, active) = (k.to_string(), current == *k);
            tabs = tabs.child(h_flex().id(SharedString::from(format!("nk-{k}"))).flex_1().h(px(22.)).justify_center().gap_1().rounded_full().cursor_pointer().text_size(px(ui - 1.5))
                .when(active, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                .child(label.to_string()).child(div().text_color(p.faint).child(n.to_string()))
                .on_click(cx.listener(move |ws, _, _, cx| { ws.notes_kind = k.clone(); cx.notify(); })));
        }
        let mut list = v_flex().gap_2p5();
        for c in changes.iter().filter(|c| c.kind == current) {
            let icon = match c.icon.as_str() { "" => IconName::Sparkles, other => change_icon(other) };
            list = list.child(h_flex().items_start().gap_3()
                .child(div().size(px(22.)).flex_shrink_0().rounded(px(6.)).bg(p.hover_strong).flex().items_center().justify_center().child(Icon::new(icon).size(px(12.)).text_color(p.icon)))
                .child(v_flex().flex_1().min_w_0().gap_0p5()
                    .child(div().text_size(px(ui - 0.5)).line_height(px(ui + 5.)).text_color(p.text).child(c.title.clone()))
                    .when(!c.detail.is_empty(), |d| d.child(div().text_size(px(ui - 1.5)).line_height(px(ui + 3.)).text_color(p.muted).child(c.detail.clone())))));
        }
        if changes.is_empty() { list = list.child(div().text_size(px(ui)).text_color(p.muted).child("Bug fixes and improvements.")); }
        let date = if rel.date.is_empty() { String::new() } else { format!(" · {}", rel.date) };
        popup(p).id("app-update-pop").on_hover(cx.listener(|ws, h: &bool, _, cx| ws.hover_pop("app", "pop", *h, cx))).top(px(TITLE_H - 2.)).left(self.popup_left(px(if cfg!(target_os = "macos") { 12. } else { 8. }), 350.)).w(self.popup_width(330.)).max_h(self.viewport_h.get() - px(TITLE_H + 20.)).p_2p5().gap_2()
            .child(h_flex().items_start()
                .child(v_flex().flex_1().gap_0p5()
                    .child(div().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(title))
                    .child(div().text_size(px(ui - 1.)).text_color(p.muted).child(format!("{channel}{date} · v{}", rel.version))))
                .when_some(action, |d, label| d.child(div().id("appupd-go").px_2p5().h(px(24.)).flex().items_center().rounded_full().cursor_pointer().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM)
                    .bg(p.update_button).text_color(gpui::white()).hover(|d| d.bg(p.update_button_hover)).child(label)
                    .on_click(cx.listener(|ws, _, w, cx| match ws.update.clone() {
                        UpdateStatus::Ready(..) => { let _ = w; ws.begin_restart(cx) }
                        UpdateStatus::Failed(_) => ws.check_updates(true, cx),
                        UpdateStatus::Available(r) => ws.download_update(r, cx),
                        _ => {}
                    })))))
            .when(counts.len() > 1, |d| d.child(tabs))
            .child(div().id("notes-scroll").flex_1().min_h_0().overflow_y_scroll().child(list))
            .into_any_element()
    }

    fn render_open_in(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let Some(Tab { kind: TabKind::File(FileTab { origin: FileOrigin::Local(path), title, .. }), .. }) = self.active() else { return div().into_any_element() };
        let path = path.clone();
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let folder = path.parent().map(|d| d.display().to_string().replacen(&home, "~", 1)).unwrap_or_default();
        let changed = self.changes.iter().any(|c| self.current().is_some_and(|pr| pr.root.join(&c.path) == path));
        let right = if self.state.layout.right_hidden || self.settings_page.is_some() { px(16.) } else { self.right_w() + px(18.) };
        let item = |id: SharedString, label: String| h_flex().id(ElementId::Name(id)).h(px(metrics::menu_row() + 2.)).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child(label));
        let mut menu = popup(p).id("open-in-menu").top(px(TITLE_H + 76.)).right(self.popup_right(right, 240.)).w(self.popup_width(240.)).max_h((self.viewport_h.get() - px(TITLE_H + 100.)).max(px(80.))).overflow_y_scroll()
            .child(h_flex().px_1p5().pt_1().pb_1().gap_2()
                .child(icons::file_icon_el(title, false, false, 15., p.icon))
                .child(v_flex().flex_1().min_w_0().child(div().text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(title.clone())).child(div().text_size(px(ui - 1.)).text_color(p.muted).truncate().child(folder)))
                .child(div().id("oi-copy").size(px(24.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .tip("Copy path")
                    .child(Icon::new(IconName::Copy).size(px(14.)).text_color(p.icon))
                    .on_click({ let path = path.clone(); move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(path.display().to_string())); crate::ui::toast("Path copied", cx); } })))
            .child(div().mx_1().my_1().h(px(1.)).bg(p.border));
        let (p1, p2, p3) = (path.clone(), path.clone(), path.clone());
        if changed { menu = menu.child(item("oi-diff".into(), "Open diff".into()).child(Icon::new(IconName::FileDiff).size(px(14.)).text_color(p.icon)).cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.open_diff(p1.clone(), cx)))); }
        menu = menu
            .child(item("oi-reveal".into(), if cfg!(target_os = "macos") { "Reveal in Finder".into() } else { "Show in folder".into() }).cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.open_in_menu = false; Workspace::reveal(&p2); cx.notify(); })))
            .child(item("oi-default".into(), "Open in default app".into()).child(Icon::new(IconName::ExternalLink).size(px(14.)).text_color(p.icon)).cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.open_in_menu = false; Workspace::open_with(None, &p3); cx.notify(); })))
            .child(div().mx_1().my_1().h(px(1.)).bg(p.border));
        for (i, (name, app)) in icons::open_in_apps().into_iter().filter(|(n, _)| n != "Finder").enumerate() {
            let target = path.clone();
            let icon = icons::app_icon_png(&app);
            menu = menu.child(h_flex().id(("oi-app", i)).h(px(metrics::menu_row() + 2.)).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(match icon { Some(png) => img(png).size(px(16.)).into_any_element(), None => Icon::new(IconName::AppWindow).size(px(16.)).text_color(p.icon).into_any_element() })
                .child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child(name))
                .child(div().text_size(px(ui - 1.)).text_color(p.faint).child((i + 1).to_string()))
                .on_click(cx.listener(move |ws, _, _, cx| { ws.open_in_menu = false; Workspace::open_with(Some(&app), &target); cx.notify(); })));
        }
        menu.into_any_element()
    }

    /// A file row just sent to a server moves out a little (12 px right, fading to 0.6 over 200 ms), holds,
    /// and settles back as the upload goes on. Keyed by when it left, so each upload plays it once.
    pub(super) fn departing_row(&self, path: &Path, row: AnyElement) -> AnyElement {
        let Some(at) = self.departing.iter().find(|(f, at)| f == path && at.elapsed().as_millis() < 600).map(|x| x.1) else { return row };
        let ease = |t: f32| 1. - (1. - t).powi(3);
        let id = SharedString::from(format!("depart-{}-{:?}", path.display(), at));
        div().relative().child(row).with_animation(id, Animation::new(std::time::Duration::from_millis(600)), move |d, t| {
            let s = t * 0.6;
            let k = if s < 0.2 { ease(s / 0.2) } else if s < 0.4 { 1. } else { 1. - ease(((s - 0.4) / 0.2).min(1.)) };
            d.left(px(12. * k)).opacity(1. - 0.4 * k)
        }).into_any_element()
    }

    fn render_transfers(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::transfer::Direction;
        let ui = self.ui_size();
        let running: Vec<&Transfer> = self.transfers.iter().filter(|t| t.running).collect();
        let (done, total): (usize, usize) = running.iter().fold((0, 0), |(d, t), x| (d + x.done, t + x.total));
        let failed: usize = self.transfers.iter().map(|t| t.failed.len()).sum();
        let (headline, sub) = if !running.is_empty() {
            (format!("{done} / {total}"), format!("files · {} to {}", if running[0].direction == Direction::Upload { "Uploading" } else { "Downloading" }, running[0].connection))
        } else if failed > 0 { (format!("{failed} failed"), "Some files did not transfer".to_string()) } else { ("All done".to_string(), format!("{} transfer{} this session", self.transfers.len(), if self.transfers.len() == 1 { "" } else { "s" })) };
        let filter = self.transfers_filter;
        let seg = |i: u8, label: &'static str, cx: &mut Context<Self>| div().id(("tf", i as usize)).flex_1().h(px(22.)).flex().items_center().justify_center().rounded_full().cursor_pointer().text_size(px(ui - 1.5))
            .when(filter == i, |d| d.bg(p.card).shadow_xs().text_color(p.text)).when(filter != i, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
            .child(label).on_click(cx.listener(move |ws, _, _, cx| { ws.transfers_filter = i; cx.notify(); }));
        let mut list = v_flex().gap_1();
        let shown: Vec<&Transfer> = self.transfers.iter().filter(|t| match filter { 1 => t.running, 2 => !t.failed.is_empty(), _ => true }).collect();
        if shown.is_empty() { list = list.child(div().py_4().text_center().text_size(px(ui)).text_color(p.faint).child("Nothing here")); }
        for t in shown.into_iter().take(30) {
            let tid = t.id;
            let bytes = t.control.transferred();
            let mut frac = if t.bytes_total > 0 { bytes as f32 / t.bytes_total as f32 } else if t.total > 0 { t.done as f32 / t.total as f32 } else if t.running { 0. } else { 1. };
            if t.running { frac = frac.min(0.99); }
            let paused = t.control.paused(); let cancelled = t.control.cancelled();
            let color = if !t.failed.is_empty() { p.danger } else if paused || cancelled { p.muted } else if t.running { p.accent } else { p.success };
            list = list.child(v_flex().p_2().gap_1().rounded(px(9.)).bg(p.hover)
                .child(h_flex().gap_2()
                    .child(Icon::new(if t.direction == Direction::Upload { IconName::Upload } else { IconName::Download }).size(px(13.)).text_color(p.icon))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(t.connection.clone()))
                    .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(if cancelled { if t.running { "Cancelling…".into() } else { "Cancelled".into() } } else if paused { "Paused".into() } else if t.running { format!("{:.0}%", frac * 100.) } else if t.failed.is_empty() { format!("{} done", t.done) } else { format!("{} failed", t.failed.len()) })))
                // Each file comes in from the left as it starts (keyed by the file, so every new one plays it).
                .when(!t.active_file.is_empty(), |d| d.child(div().min_w_0().truncate().text_size(px((ui - 1.5).max(10.))).text_color(p.muted).child(t.active_file.clone())
                    .with_animation(SharedString::from(format!("tf-file-{tid}-{}", t.active_file)), Animation::new(std::time::Duration::from_millis(200)).with_easing(|t: f32| 1. - (1. - t).powi(3)),
                        |d, t| d.relative().left(px(-12. * (1. - t))).opacity(0.4 + 0.6 * t))))
                .child(div().h(px(4.)).w_full().rounded_full().bg(p.hover_strong).child(div().h_full().rounded_full().bg(color).w(relative(frac.clamp(0., 1.)))))
                .child(h_flex().gap_1().text_size(px((ui - 2.).max(10.))).text_color(p.faint)
                    .child(div().flex_1().min_w_0().truncate().child(format!("{} / {} · {}/{} files", human_size(bytes), human_size(t.bytes_total), t.done, t.total)))
                    .when(t.running && !paused && !cancelled, |d| d.child(format!("{}/s", human_size(t.speed as u64)))))
                .when(t.running && !cancelled, |d| d.child(h_flex().justify_end().gap_1()
                    .child(mini_button(SharedString::from(format!("pause-{tid}")), if paused { "Resume" } else { "Pause" }, p)
                        .on_click(cx.listener(move |ws, _, _, cx| { if let Some(t) = ws.transfers.iter_mut().find(|t| t.id == tid) { t.control.pause(!t.control.paused()); t.speed = 0.; t.last_tick = std::time::Instant::now(); t.last_bytes = t.control.transferred(); } cx.notify(); })))
                    .child(mini_button(SharedString::from(format!("cancel-{tid}")), "Cancel", p)
                        .on_click(cx.listener(move |ws, _, _, cx| { if let Some(t) = ws.transfers.iter().find(|t| t.id == tid) { t.control.cancel(); } cx.notify(); })))))
                .when(!t.running && (!t.remaining.is_empty() || !t.failed.is_empty()), |d| d.child(h_flex().justify_end()
                    .child(mini_button(SharedString::from(format!("retry-{tid}")), "Retry remaining", p).on_click(cx.listener(move |ws, _, _, cx| ws.retry_transfer(tid, cx))))))
                .children(t.failed.iter().take(3).map(|(f, e)| div().text_size(px((ui - 2.).max(10.))).text_color(p.danger).truncate().child(format!("{f}: {e}")))));
        }
        // Centered under the transfers pill, kept inside the window.
        let width = self.popup_width(300.);
        let btn = self.transfers_btn.get();
        let left = (btn.center().x - width / 2.).max(px(8.)).min((self.viewport_w.get() - width - px(8.)).max(px(8.)));
        popup(p).id("transfers-pop").max_h((self.viewport_h.get() - px(TITLE_H + 16.)).max(px(80.))).overflow_y_scroll().top(px(TITLE_H - 2.)).left(left).w(width).p_2p5().gap_2()
            .child(v_flex().gap_0p5()
                .child(div().text_size(px(ui - 1.5)).text_color(p.muted).child("Transfers"))
                .child(div().text_size(px(ui + 1.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(headline))
                .child(div().text_size(px(ui - 1.5)).text_color(p.muted).child(sub)))
            .child(h_flex().p(px(2.)).gap_0p5().rounded_full().bg(p.hover).child(seg(0, "All", cx)).child(seg(1, "Active", cx)).child(seg(2, "Failed", cx)))
            .child(div().id("transfers-list").max_h(px(320.)).overflow_y_scroll().child(list))
            .when(self.transfers.iter().any(|t| !t.running), |d| d.child(h_flex().id("tf-clear").h(px(metrics::menu_row())).px_2().rounded(px(6.)).bg(p.hover).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                .child(div().flex_1().text_size(px(ui - 1.)).text_color(p.text).child("Clear finished"))
                .child(Icon::new(IconName::ChevronRight).size(px(13.)).text_color(p.faint))
                .on_click(cx.listener(|ws, _, _, cx| { ws.transfers.retain(|t| t.running); if ws.transfers.is_empty() { ws.transfers_open = false; } cx.notify(); }))))
    }

    fn render_toasts(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let items = cx.try_global::<Toasts>().map(|t| t.items.clone()).unwrap_or_default();
        let mut col = v_flex().absolute().bottom(px(BOTTOM_H + 10.)).left_0().right_0().items_center().gap_1p5();
        for (_, msg, error) in items {
            col = col.child(h_flex().max_w(px(460.)).h(px(30.)).px_3().gap_2().rounded_full().bg(p.peek).border_1().border_color(if error { p.danger.opacity(0.35) } else { p.card_border })
                .shadow(popup_shadow(p))
                .child(Icon::new(if error { IconName::CircleAlert } else { IconName::Check }).size(px(13.)).text_color(if error { p.danger } else { p.success }))
                .child(div().min_w_0().truncate().text_size(px(metrics::body() - 0.5)).text_color(p.text).child(msg)));
        }
        col
    }

    fn render_updates(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let mut list = v_flex().gap_1();
        let pending = self.pending_cli_updates();
        let failed = pending.iter().filter(|u| matches!(self.cli_running.get(&u.key), Some(Some(Some(_))))).count();
        let running = self.cli_running.values().filter(|s| s.is_none()).count();
        for u in &pending {
            let state = self.cli_running.get(&u.key).cloned();
            let key = u.key.clone();
            let err = match &state { Some(Some(Some(e))) => Some(e.clone()), _ => None };
            list = list.child(v_flex().gap_0p5()
                .child(h_flex().h(px(30.)).gap_2p5()
                    // Installing: the tool's icon turns into a spinner where it is.
                    .child(div().size(px(16.)).flex_shrink_0().flex().items_center().justify_center()
                        .child(if matches!(state, Some(None)) { icons::spinner(14., p.muted).into_any_element() } else { tool_icon(&u.key, 16., p).into_any_element() }))
                    .child(div().flex_1().text_size(px(ui - 0.5)).text_color(p.text).child(u.name.clone()))
                    .child(match &state {
                        Some(None) => div().text_size(px(ui - 0.5)).child(shimmer(format!("updating-{key}"), "Updating…", p.muted)).into_any_element(),
                        Some(Some(Some(_))) => div().id(SharedString::from(format!("retry-{key}"))).px_1p5().rounded(px(5.)).cursor_pointer().text_size(px(ui)).text_color(p.text).hover(|d| d.bg(p.hover))
                            .child("Retry").on_click(cx.listener(move |ws, _, w, cx| { ws.cli_running.remove(&key); ws.apply_updates(w, cx); })).into_any_element(),
                        _ => h_flex().gap_1().text_size(px(ui)).child(div().text_color(p.faint).child(format!("{} →", u.current))).child(div().text_color(p.text).child(u.latest.clone())).into_any_element(),
                    }))
                .when_some(err, |d, e| { let full = e.clone(); d.child(h_flex().pl(px(26.)).gap_1p5()
                    .child(Icon::new(IconName::CircleX).size(px(12.)).text_color(p.danger))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 1.)).text_color(p.danger).child(e))
                    .child(h_flex().id(SharedString::from(format!("details-{}", u.key))).gap_0p5().cursor_pointer().text_size(px(ui - 1.)).text_color(p.muted).hover(|d| d.text_color(p.text))
                        .child("Details").child(Icon::new(IconName::ChevronRight).size(px(11.)))
                        .on_click(move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(full.clone())); crate::ui::toast("Error copied to clipboard", cx); }))) }));
        }
        let subtitle = if running > 0 { format!("Updating {running}…") } else if failed > 0 { format!("{failed} didn't finish") } else if pending.is_empty() { "Everything is up to date".to_string() } else { format!("{} available", pending.len()) };
        let action = if running > 0 || pending.is_empty() { None } else if failed > 0 { Some("Retry") } else { Some("Update") };
        popup(p).id("updates-pop").max_h((self.viewport_h.get() - px(TITLE_H + 16.)).max(px(80.))).overflow_y_scroll().on_hover(cx.listener(|ws, h: &bool, _, cx| ws.hover_pop("cli", "pop", *h, cx))).top(px(TITLE_H - 2.)).left(self.popup_left(px(if cfg!(target_os = "macos") { 12. } else { 8. }), 320.)).w(self.popup_width(300.)).p_2p5().gap_2()
            .child(h_flex().items_start().gap_1()
                .child(v_flex().flex_1().gap_0p5()
                    .child(div().text_size(px(ui + 0.5)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("Updates"))
                    .child(div().text_size(px(ui - 1.)).text_color(p.muted).child(subtitle)))
                .when_some(action, |d, label| d
                    .child(div().id("upd-skip").px_2().h(px(24.)).flex().items_center().rounded_full().cursor_pointer().text_size(px(ui - 0.5)).text_color(p.muted).hover(|d| d.text_color(p.text))
                        .child("Skip").on_click(cx.listener(|ws, _, _, cx| ws.skip_updates(cx))))
                    .child(div().id("upd-go").px_3().h(px(24.)).flex().items_center().rounded_full().cursor_pointer().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM)
                        .bg(p.update_button).text_color(gpui::white()).hover(|d| d.bg(p.update_button_hover)).child(label)
                        .on_click(cx.listener(|ws, _, w, cx| { ws.cli_running.retain(|_, s| s.is_none()); ws.apply_updates(w, cx); })))))
            .child(list)
            .child(div().text_size(px(ui - 0.5)).line_height(px(ui + 5.)).text_color(p.muted).child("Running sessions aren't interrupted. New sessions use the new version."))
    }

    fn render_new_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let right = if self.state.layout.right_hidden || self.settings_page.is_some() { px(16.) } else { self.right_w() + px(18.) };
        let row = |id: SharedString, icon: AnyElement, label: String| h_flex().id(ElementId::Name(id)).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(icon).child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(label));
        let mut tools = self.cli_tools.clone();
        tools.sort_by_key(|t| tool_rank(&t.command));
        let shown = if self.new_menu_more { tools.len() } else { tools.len().min(6) };
        // Under the tab bar's +, or beside the terminal pane's split + it was opened from (above it when the
        // room below is short; the pane sits low).
        let base = match self.new_menu_at {
            Some(at) => {
                let vh = self.viewport_h.get();
                let est = px(shown as f32 * 28. + 160.);
                // Opened from the left half (the tab bar's + ▾, clicked on the chevron): the menu hangs from the control's left edge;
                // from the right half (the terminal pane's +): from its right edge.
                let base = if at.x < self.viewport_w.get() * 0.5 { popup(p).left(self.popup_left(at.x - px(42.), 210.)) }
                    else { popup(p).right(self.popup_right(self.viewport_w.get() - at.x - px(12.), 210.)) };
                if at.y + px(14.) + est <= vh - px(10.) { base.top(at.y + px(14.)).max_h(vh - at.y - px(24.)) }
                else { base.bottom(vh - at.y + px(14.)).max_h((at.y - px(TITLE_H + 22.)).max(px(120.))) }
            }
            None => popup(p).top(px(TITLE_H + 32.)).right(self.popup_right(right, 210.)).max_h(self.viewport_h.get() - px(TITLE_H + 32. + BOTTOM_H + 16.)),
        };
        let mut menu = base.w(self.popup_width(210.)).id("new-menu").overflow_y_scroll()
            .child(row("nm-term".into(), Icon::new(IconName::SquareTerminal).size(px(14.)).text_color(p.icon).into_any_element(), "Terminal".into()).cursor_pointer().on_click(cx.listener(|ws, _, w, cx| ws.open_terminal_tab(None, w, cx))));
        if !tools.is_empty() {
            let bypass = self.state.settings.bypass_permissions;
            menu = menu.child(
                h_flex()
                    .px_2()
                    .pt_1p5()
                    .pb_0p5()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px((ui - 2.5).max(10.))).text_color(p.faint).child("Agents"))
                    .child(
                        h_flex()
                            .id("nm-bypass")
                            .tip("Inject CLI permission-bypass flags (--dangerously-skip-permissions, --yolo…)")
                            .tooltip_show_delay(std::time::Duration::from_millis(200))
                            .px_1p5()
                            .py(px(1.))
                            .gap_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .bg(if bypass { p.warning.opacity(0.14) } else { p.hover })
                            .hover(|d| d.bg(if bypass { p.warning.opacity(0.22) } else { p.hover_strong }))
                            .child(
                                div()
                                    .size(px(5.))
                                    .rounded_full()
                                    .bg(if bypass { p.warning } else { p.faint }),
                            )
                            .child(
                                div()
                                    .text_size(px((ui - 3.).max(9.5)))
                                    .text_color(if bypass { p.warning } else { p.faint })
                                    .child(if bypass { "bypass on" } else { "bypass off" }),
                            )
                            .on_click(cx.listener(|ws, _, _, cx| {
                                cx.stop_propagation();
                                ws.toggle_bypass_permissions(cx);
                            })),
                    ),
            );
            for t in tools.iter().take(shown) {
                let tool = t.clone();
                menu = menu.child(row(format!("nm-{}", t.key).into(), tool_icon(&t.command, 14., p), t.name.replace(" Legacy", "")).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| ws.open_terminal_tab(Some(tool.clone()), w, cx))));
            }
            if tools.len() > 6 {
                let more = self.new_menu_more;
                menu = menu.child(h_flex().id("nm-more").h(px(metrics::menu_row())).px_1p5().gap_1().rounded(px(6.)).cursor_pointer().text_size(px((ui - 1.5).max(10.))).text_color(p.muted).hover(|d| d.bg(p.hover).text_color(p.text))
                    .child(if more { "Fewer agents".to_string() } else { format!("More agents ({})", tools.len() - 6) })
                    .child(Icon::new(if more { IconName::ChevronUp } else { IconName::ChevronDown }).size(px(11.)))
                    .on_click(cx.listener(|ws, _, _, cx| { ws.new_menu_more = !ws.new_menu_more; cx.notify(); })));
            }
        }
        menu.child(div().my_1().h(px(1.)).bg(p.border))
            .child(row("nm-import".into(), Icon::new(IconName::Download).size(px(14.)).text_color(p.icon).into_any_element(), "Import connections…".into()).cursor_pointer().on_click(cx.listener(|ws, _, w, cx| ws.import_connections(w, cx))))
            .child(row("nm-conn".into(), Icon::new(IconName::Server).size(px(14.)).text_color(p.icon).into_any_element(), "New connection…".into()).cursor_pointer().on_click(cx.listener(|ws, _, w, cx| { ws.new_menu = false; let root = ws.current().map(|p| p.root.clone()); form::open(ws, None, root, w, cx); })))
    }

    fn render_project_menu(&self, key: &str, y: Pixels, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let Some(project) = self.projects.iter().find(|p| p.key == key).cloned() else { return div().into_any_element() };
        let left = self.sidebar_right() - px(48.);
        // Compact rows, like a context menu.
        let item = |id: &'static str, icon: IconName, label: &str| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon)).child(div().text_size(px(ui - 0.5)).text_color(p.text).child(label.to_string()));
        let (r1, r2, r3, r4, r5, r6) = (project.root.clone(), project.root.clone(), project.root.clone(), project.root.clone(), project.root.clone(), project.root.clone());
        let name = project.name.clone();
        let removable = project.key.starts_with("dir:");
        let wt_key = project.can_worktree.then(|| project.key.clone());
        let height = 186. + if removable { 28. } else { 0. } + if wt_key.is_some() { 56. } else { 0. };
        popup(p).top(self.place_menu(y, px(height))).left(self.popup_left(left, 210.)).w(self.popup_width(210.))
            .child(item("pm-add", IconName::Plus, "Add server").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.project_menu = None; form::open(ws, None, Some(r1.clone()), w, cx); })))
            .when_some(wt_key, |d, k| { let k2 = k.clone();
                d.child(item("pm-worktree", IconName::GitBranchPlus, "New worktree").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.project_menu = None; ws.new_worktree(k.clone(), w, cx); })))
                 .child(item("pm-worktree-from", IconName::GitPullRequest, "New worktree from…").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| ws.new_worktree_from_prompt(k2.clone(), w, cx)))) })
            .child({ let k = project.key.clone(); item("pm-rename", IconName::Pencil, "Rename…").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.project_menu = None; ws.rename_project(k.clone(), w, cx); })) })
            .child(item("pm-term", IconName::SquareTerminal, "Open terminal here").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.project_menu = None; ws.open_terminal_in(r2.clone(), w, cx); })))
            .child(item("pm-note", IconName::NotebookPen, "Add a note").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.project_menu = None; ws.open_notes(r6.clone(), name.clone(), w, cx); })))
            .child(item("pm-reveal", IconName::FolderSearch, if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in folder" }).cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.project_menu = None; Workspace::reveal(&r3); cx.notify(); })))
            .child(item("pm-deploy", IconName::RefreshCw, "Rescan deploy targets").cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.project_menu = None; ws.rescan_deploys(r4.clone(), cx); cx.notify(); })))
            .when(removable, |d| d.child(div().my_1().h(px(1.)).bg(p.border))
                .child(item("pm-remove", IconName::X, "Remove from list").cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.project_menu = None; ws.remove_folder(r5.clone(), cx); }))))
            .into_any_element()
    }

    /// Under the Projects heading's buttons, its right edge on theirs.
    fn projects_menu_pos(&self, w: f32) -> (Pixels, Pixels) {
        match self.sort_anchor.get() {
            Some(b) => (self.popup_left(b.right() + px(50.) - px(w), w), b.bottom() + px(26.)),
            None => (self.popup_left(self.sidebar_right() - px(w), w), px(TITLE_H + 34.)),
        }
    }

    fn render_sort_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::store::SortMode;
        let ui = self.ui_size();
        let (left, top) = self.projects_menu_pos(180.);
        let mut menu = popup(p).id("projects-sort-menu").max_h((self.viewport_h.get() - top - px(20.)).max(px(0.))).overflow_y_scroll().top(top).left(left).w(self.popup_width(180.))
            .child(div().px_2().pt_1().pb_0p5().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child("Sort by"));
        // "My order" is there once projects were dragged into an order of one's own (or while it is the sort).
        let own = self.sort_mode() == SortMode::Own || self.state.project_order.get(&self.order_key()).is_some_and(|o| !o.is_empty());
        let modes = [(SortMode::Manual, "Order added"), (SortMode::Own, "My order"), (SortMode::RecentActivity, "Last used"), (SortMode::Name, "Name"), (SortMode::MostConnections, "Most servers")];
        for (i, (mode, label)) in modes.into_iter().filter(|(m, _)| *m != SortMode::Own || own).enumerate() {
            let on = self.sort_mode() == mode;
            menu = menu.child(h_flex().id(("sort", i)).h(px(metrics::menu_row())).px_1p5().gap_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(div().w(px(12.)).when(on, |d| d.child(Icon::new(IconName::Check).size(px(12.)).text_color(p.text))))
                .child(div().text_size(px(ui - 0.5)).text_color(p.text).child(label))
                .on_click(cx.listener(move |ws, _, _, cx| ws.set_sort(mode, cx))));
        }
        menu
    }

    fn render_filter_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        use crate::store::ProjectFilter;
        let ui = self.ui_size();
        let (left, top) = self.projects_menu_pos(180.);
        let mut menu = popup(p).id("projects-filter-menu").max_h((self.viewport_h.get() - top - px(20.)).max(px(0.))).overflow_y_scroll().top(top).left(left).w(self.popup_width(180.))
            .child(div().px_2().pt_1().pb_0p5().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child("Show"));
        for (i, (f, label)) in [(ProjectFilter::All, "All projects"), (ProjectFilter::Open, "With open tabs"), (ProjectFilter::Agents, "With agents"), (ProjectFilter::Servers, "With servers")].into_iter().enumerate() {
            let on = self.state.project_filter == f;
            menu = menu.child(h_flex().id(("pfilter", i)).h(px(metrics::menu_row())).px_1p5().gap_1p5().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(div().w(px(12.)).when(on, |d| d.child(Icon::new(IconName::Check).size(px(12.)).text_color(p.text))))
                .child(div().text_size(px(ui - 0.5)).text_color(p.text).child(label))
                .on_click(cx.listener(move |ws, _, _, cx| ws.set_project_filter(f, cx))));
        }
        menu
    }

    /// Searchable branch list above the bottom bar; the current (or base) branch is checked.
    fn render_branch_menu(&self, base: bool, input: &Entity<gpui_component::input::InputState>, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let q = input.read(cx).value().to_lowercase();
        let current = if base { self.base_branch() } else { self.git_status.as_ref().and_then(|s| s.branch.clone()) };
        // Above the pill that opened it, its left edge on the pill's.
        let at = self.branch_anchor[base as usize].get();
        let width = self.popup_width(280.);
        let left = (at.left() - px(4.)).min(self.viewport_w.get() - width - px(8.)).max(px(8.));
        let bottom = (self.viewport_h.get() - at.top() + px(6.)).max(px(BOTTOM_H + 4.));
        let mut list = v_flex().gap_0p5();
        let matches: Vec<&String> = self.branch_list.iter().filter(|b| q.is_empty() || b.to_lowercase().contains(&q)).take(60).collect();
        if matches.is_empty() { list = list.child(div().px_3().py_2().text_size(px(ui)).text_color(p.faint).child(if self.branch_list.is_empty() { shimmer("branches", "Loading branches…", p.muted) } else { div().child("No matching branch").into_any_element() })); }
        for (i, b) in matches.into_iter().enumerate() {
            let name = b.clone();
            let checked = current.as_deref() == Some(b.as_str()) || current.as_deref().is_some_and(|c| b.split_once('/').is_some_and(|(_, x)| x == c) && base);
            let remote = b.contains('/') && !self.branch_list.iter().take_while(|x| !x.contains('/')).any(|x| x == b);
            list = list.child(h_flex().id(("branch", i)).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().when(checked, |d| d.bg(p.hover_strong)).hover(|d| d.bg(p.hover))
                .child(div().w(px(14.)).when(checked, |d| d.child(Icon::new(IconName::Check).size(px(13.)).text_color(p.text))))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(b.clone()))
                .when(remote, |d| d.child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child("remote")))
                // Checked out in another worktree: choosing it goes there.
                .when(!base && !checked && self.branch_elsewhere(b).is_some(), |d| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child("other worktree")))
                // Where a local branch stands: its open pull request, then ahead / behind its upstream, only here,
                // or deleted on the remote (usually merged).
                .when_some(self.github_now().and_then(|s| s.pr_for(b)).map(|pr| pr.number), |d, n| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.accent).child(format!("#{n}"))))
                .when_some(self.branch_track.get(b.as_str()).and_then(|t| {
                    if t.gone { Some("deleted on remote".to_string()) }
                    else if t.local_only { Some("local only".to_string()) }
                    else { let mut s = String::new(); if t.ahead > 0 { s.push_str(&format!("↑{}", t.ahead)); } if t.behind > 0 { if !s.is_empty() { s.push(' '); } s.push_str(&format!("↓{}", t.behind)); } (!s.is_empty()).then_some(s) }
                }), |d, t| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(t)))
                .on_click(cx.listener(move |ws, _, w, cx| ws.pick_branch(name.clone(), w, cx))));
        }
        popup(p).id("branch-menu").bottom(bottom).left(left).w(width).max_h(px(360.)).p_1().gap_0p5()
            // What this picker sets, then a search box that sits in the list like a row.
            .child(div().px_2().pt_1().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(if base { "Merges into" } else { "Branch" }))
            .child(h_flex().h(px(30.)).mx_0p5().px_1p5().gap_1p5().rounded(px(7.)).bg(p.hover)
                .child(Icon::new(IconName::Search).size(px(13.)).text_color(p.icon))
                .child(div().flex_1().child(gpui_component::input::Input::new(input).appearance(false).small())))
            // Sized by its rows up to a cap (a flex-basis of zero collapsed it to one row inside the
            // content-sized popup, so only the scrolled-to branch showed).
            .child(div().id("branch-list").max_h(px(270.)).overflow_y_scroll().child(list))
            // Worktrees are listed under the project in the sidebar; a new one can start from here too.
            .when_some(self.current().filter(|pr| !base && pr.can_worktree).map(|pr| pr.key.clone()), |d, key| d.child(div().h(px(1.)).mx_1().bg(p.border))
                .child(h_flex().id("new-worktree").h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(Icon::new(IconName::GitBranchPlus).size(px(13.)).text_color(p.icon))
                    .child(div().flex_1().text_size(px(ui)).text_color(p.text).child("New worktree"))
                    .on_click(cx.listener(move |ws, _, w, cx| ws.new_worktree(key.clone(), w, cx)))))
    }

    /// One worktree under its project: branch icon (a house for the main
    /// folder, a dot while an agent works there), its feature label or branch, +/− counts on the right; on hover,
    /// a terminal, copy path and delete over the row's end. The one in use is in full text; clicking another
    /// works in it. The tooltip has the branch and the folder.
    fn worktree_row(&self, project: &Project, w: &crate::git::Worktree, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let current = w.path == project.root;
        let busy = self.worktree_busy.contains(&w.path.display().to_string());
        let folder = w.path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        // Its feature label (named here from its first prompt), else its branch.
        let title = self.state.worktree_labels.get(&w.path.display().to_string()).cloned()
            .or_else(|| w.branch.clone()).unwrap_or_else(|| folder.clone());
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let shown_path = { let full = w.path.display().to_string(); if !home.is_empty() && full.starts_with(&home) { full.replacen(&home, "~", 1) } else { full } };
        let tip = match &w.branch { Some(b) if *b != title => format!("{b} · {shown_path}"), _ => shown_path };
        // An agent is working in it (a running terminal whose folder is under it).
        let working = self.activities(cx).iter().any(|a| a.state == 0 && a.cwd.starts_with(&w.path));
        // Its pull request, from what GitHub said about any folder of the repository: open (its number on the
        // right) or merged (the merge icon in violet, marking a finished worktree).
        let gh = std::iter::once(&project.root).chain(project.worktrees.iter().map(|x| &x.path)).find_map(|r| self.github.get(r)).filter(|g| g.error.is_none());
        let merged = !w.main && w.branch.as_deref().is_some_and(|b| gh.is_some_and(|g| g.merged_for(b).is_some()));
        let pr = w.branch.as_deref().and_then(|b| gh.and_then(|g| g.pr_for(b))).map(|pr| pr.number);
        let violet = hsla(262. / 360., 0.42, if p.dark { 0.62 } else { 0.52 }, 1.);
        let tip = if merged { format!("Merged · {tip}") } else { tip };
        let naming = self.worktree_step.get(&w.path.display().to_string()).cloned();
        // Where it stands: conflicts, failing checks, unpushed commits,
        // checks passing. (Conflicts and the open folder's own commits are known for the one in use.)
        let pr_checks = w.branch.as_deref().and_then(|b| gh.and_then(|g| g.pr_for(b))).and_then(|pr| pr.checks.as_ref()).map(|c| c.state);
        let conflicts = current && self.git_status.as_ref().is_some_and(|s| s.conflicts > 0);
        let unpushed = if current { self.git_status.as_ref().map_or(0, |s| s.ahead) } else { 0 };
        let status: Option<(IconName, Hsla, &str)> = if merged { None }
            else if conflicts { Some((IconName::TriangleAlert, p.danger, "Conflicts to resolve")) }
            else if pr_checks == Some(crate::github::CheckState::Failing) { Some((IconName::CircleX, p.danger, "Checks failing")) }
            else if unpushed > 0 { Some((IconName::CircleArrowUp, p.text, "Unpushed commits")) }
            else if pr_checks == Some(crate::github::CheckState::Passing) { Some((IconName::CircleCheck, p.success, "Checks passing")) }
            else { None };
        let tip = match &status { Some((_, _, what)) => format!("{what} · {tip}"), None => tip };
        let id = w.path.display().to_string();
        let buttons = 2 + (!w.main) as usize;
        let room = buttons as f32 * 22. + 8.;
        let (key, key2, path, path2, path3, path4) = (project.key.clone(), project.key.clone(), w.path.clone(), w.path.clone(), w.path.clone(), w.path.clone());
        let (key3, path5) = (project.key.clone(), w.path.clone());
        let main = w.main;
        h_flex().id(SharedString::from(format!("wt-{id}"))).group("wt-row").relative()
            .child({ let (rows, k) = (self.sidebar_rows.clone(), format!("wt:{}", w.path.display())); canvas(move |b, _, _| { rows.borrow_mut().insert(k.clone(), b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
            .flex_shrink_0().ml(px(CHILD_ML)).mr_1().mt(px(2.)).pl_2().pr_2().h(px(28.)).gap_2().rounded(px(7.)).cursor_pointer()
            .tip_side(tip)
            .when(busy, |d| d.opacity(0.55))
            .hover(|d| d.bg(p.row_hover))
            .child(div().relative().size(px(15.)).flex_shrink_0().flex().items_center().justify_center()
                .child(if busy { icons::spinner(12., p.icon).into_any_element() }
                    else { Icon::new(if w.main { IconName::House } else if merged { IconName::GitMerge } else { IconName::GitBranch }).size(px(13.)).text_color(if merged { violet } else if current { p.text } else { p.icon }).into_any_element() })
                .when(working && !busy, |d| d.child(div().absolute().right(px(-3.)).bottom(px(-2.)).size(px(7.)).rounded_full().bg(p.accent).border_1().border_color(p.window_solid))))
            .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(if current { p.text } else { p.muted }).when(current, |d| d.font_weight(FontWeight::MEDIUM))
                .group_hover("wt-row", move |s| s.mr(px(room)))
                .child(match naming { Some(step) => shimmer(SharedString::from(format!("wt-naming-{id}")), step, p.muted), None => div().child(title).into_any_element() }))
            .when_some(pr, |d, n| d.child(div().flex_shrink_0().text_size(px((ui - 2.5).max(9.5))).text_color(p.faint).group_hover("wt-row", |s| s.opacity(0.)).child(format!("#{n}"))))
            .when_some(status, |d, (icon, color, _)| d.child(div().flex_shrink_0().group_hover("wt-row", |s| s.opacity(0.)).child(Icon::new(icon).size(px(12.)).text_color(color))))
            .when(!busy, |d| { let ground = p.row_solid_hover; d.child(h_flex().absolute().top_0().bottom_0().right_0().pl(px(18.)).pr(px(5.)).gap(px(2.)).items_center().rounded_r(px(7.))
                .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.4)))
                .opacity(0.).group_hover("wt-row", |s| s.opacity(1.))
                .child(hover_action(SharedString::from(format!("wt-term-{id}")), IconName::SquareTerminal, "Open terminal here", p, cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.open_terminal_in(path.clone(), w, cx); })))
                .child(hover_action(SharedString::from(format!("wt-copy-{id}")), IconName::Copy, "Copy path", p, cx.listener(move |_, _, _, cx| { cx.stop_propagation(); cx.write_to_clipboard(ClipboardItem::new_string(path2.display().to_string())); crate::ui::toast("Path copied", cx); })))
                .when(!main, |d| d.child(hover_action(SharedString::from(format!("wt-del-{id}")), IconName::Trash, "Delete worktree", p, cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.delete_worktree(key2.clone(), path3.clone(), w, cx); }))))) })
            // Right-click: its menu (rename, copy, delete).
            .on_mouse_down(MouseButton::Right, cx.listener(move |ws, ev: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                ws.project_menu = None; ws.project_picker = None;
                ws.worktree_menu = Some((key3.clone(), path5.clone(), ev.position.y));
                cx.notify();
            }))
            .on_click(cx.listener(move |ws, _, _, cx| {
                if busy { return; }
                ws.project_menu = None; ws.project_picker = None; ws.picker_pinned = false;
                if current { ws.select_project(key.clone(), cx); } else { ws.choose_worktree(key.clone(), path4.clone(), cx); }
            }))
            .into_any_element()
    }

    /// A worktree row's menu (right-click): rename its label or branch, copy its branch or folder, open a terminal
    /// or the folder, and delete it (not the main one).
    fn render_worktree_menu(&self, key: &str, path: &Path, y: Pixels, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let Some(wt) = self.projects.iter().find(|pr| pr.key == key).and_then(|pr| pr.worktrees.iter().find(|w| w.path == path)).cloned() else { return div().into_any_element() };
        let left = self.sidebar_right() - px(48.);
        let item = |id: &'static str, icon: IconName, label: &str| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon)).child(div().text_size(px(ui - 0.5)).text_color(p.text).child(label.to_string()));
        let k = key.to_string();
        let (k1, k2, k3) = (k.clone(), k.clone(), k.clone());
        let (p1, p2, p3, p4, p5, p6) = (wt.path.clone(), wt.path.clone(), wt.path.clone(), wt.path.clone(), wt.path.clone(), wt.path.clone());
        let branch = wt.branch.clone();
        let height = 6. * 28. + 12. + if wt.main { 0. } else { 38. };
        popup(p).top(self.place_menu(y, px(height))).left(self.popup_left(left, 210.)).w(self.popup_width(210.))
            .child(item("wm-label", IconName::Pencil, "Rename feature label…").on_click(cx.listener(move |ws, _, w, cx| { ws.worktree_menu = None; ws.rename_worktree_label(k1.clone(), p1.clone(), w, cx); })))
            .when(branch.is_some(), |d| d.child(item("wm-branch", IconName::GitBranch, "Rename branch…").on_click(cx.listener(move |ws, _, w, cx| { ws.worktree_menu = None; ws.rename_worktree_branch(k2.clone(), p2.clone(), w, cx); }))))
            .when_some(branch, |d, b| d.child(item("wm-copy-branch", IconName::Copy, "Copy branch name").on_click(cx.listener(move |ws, _, _, cx| { ws.worktree_menu = None; cx.write_to_clipboard(ClipboardItem::new_string(b.clone())); crate::ui::toast("Branch name copied", cx); }))))
            .child(item("wm-copy-path", IconName::Clipboard, "Copy path").on_click(cx.listener(move |ws, _, _, cx| { ws.worktree_menu = None; cx.write_to_clipboard(ClipboardItem::new_string(p3.display().to_string())); crate::ui::toast("Path copied", cx); })))
            .child(item("wm-term", IconName::SquareTerminal, "Open terminal here").on_click(cx.listener(move |ws, _, w, cx| { ws.worktree_menu = None; ws.open_terminal_in(p4.clone(), w, cx); })))
            .child(item("wm-reveal", IconName::FolderSearch, if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in folder" }).on_click(cx.listener(move |ws, _, _, cx| { ws.worktree_menu = None; Workspace::reveal(&p5); cx.notify(); })))
            .when(!wt.main, |d| d.child(div().my_1().h(px(1.)).bg(p.border))
                .child(item("wm-delete", IconName::Trash, "Delete worktree…").on_click(cx.listener(move |ws, _, w, cx| { ws.worktree_menu = None; ws.delete_worktree(k3.clone(), p6.clone(), w, cx); }))))
            .into_any_element()
    }

    /// Activity across every project: agents and commands running, tabs waiting for input, open terminals.
    fn render_activity(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let acts = self.activities(cx);
        // Running and Waiting are what is running or waiting; Open is every open session, whatever it is doing
        // (a session waiting for you is open too), and is offered once it has more than Recent shows.
        let cap = self.state.settings.recent_count.max(1);
        let counts = [acts.iter().filter(|a| a.state == 0).count(), acts.iter().filter(|a| a.state == 1).count(), acts.len()];
        let offered = [counts[0] > 0, counts[1] > 0, counts[2] > cap];
        // Lists that aren't offered aren't shown; one that vanished while chosen falls back to Recent.
        let sel = match self.activity_tab { k @ 0..=2 if offered[k as usize] => k, _ => 3 };
        let w = 400.;
        // Under the pill, starting at its left edge (kept inside the window).
        let (left, top) = match self.activity_anchor.get() {
            Some(b) => (self.popup_left(b.left(), w), b.bottom() + px(6.)),
            None => (((self.viewport_w.get() - px(w)) / 2.).max(px(8.)), px(TITLE_H - 4.)),
        };
        let mut list = v_flex().gap_0p5();
        // Recent: every session, the one used last on top, in one list (no workspace groups to break the order).
        let recent = sel == 3;
        let keep = if recent { self.state.settings.recent_count.max(1) } else { usize::MAX };
        let shown: Vec<Activity> = acts.into_iter().filter(|a| recent || sel == 2 || a.state == sel).take(keep).collect();
        if shown.is_empty() {
            list = list.child(div().px_3().py_4().text_size(px(ui)).text_color(p.faint).child(match sel { 3 => "No sessions open.", 0 => "Nothing is running.", 1 => "Nothing is waiting for you.", _ => "No open terminals." }));
        }
        // Grouped by workspace: the workspace used last first, and the sessions in each by their own last use.
        let ws_of = |a: &Activity| a.project.as_ref().and_then(|k| self.known.iter().find(|p| &p.key == k)).map(|p| p.ws_name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| "Other".into());
        let mut groups: Vec<(String, Vec<Activity>)> = vec![];
        if recent { groups.push((String::new(), shown)); } else { for a in shown {
            let ws = ws_of(&a);
            match groups.iter_mut().find(|g| g.0 == ws) { Some(g) => g.1.push(a), None => groups.push((ws, vec![a])) }
        } }
        let headed = groups.len() > 1;
        let mut i = 0usize;
        for (ws, items) in groups {
          if headed { list = list.child(div().px_2().pt_1p5().pb_0p5().text_size(px((ui - 2.).max(10.))).font_weight(FontWeight::MEDIUM).text_color(p.faint).child(ws)); }
          for a in items {
            i += 1; let i = i - 1;
            // Logos of every workspace's projects, not only the shown one's (read once, in the background).
            let (own, logo) = match &a.project { Some(k) => { let (i, l) = self.deck_icon(k, cx); (i.cloned(), l.cloned()) } None => (None, None) };
            let project = a.project.as_ref().and_then(|k| self.known.iter().find(|p| &p.key == k));
            let avatar = match project { Some(pr) => div().size(px(26.)).child(project_avatar(&pr.avatar, own.as_ref(), logo.as_ref(), p)).into_any_element(),
                None => div().size(px(26.)).rounded(px(7.)).bg(p.hover_strong).flex().items_center().justify_center().child(Icon::new(IconName::Folder).size(px(15.)).text_color(p.icon)).into_any_element() };
            let name = project.map(|pr| pr.name.clone()).unwrap_or_else(|| a.cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default());
            let (a2, a3) = (a.clone(), a.clone());
            let rows = self.activity_rows.clone();
            let close_tab = a.tab;
            list = list.child(h_flex().id(("activity", i)).group("activity-row").relative().h(px(44.)).px_2().gap_2p5().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(canvas(move |b, _, _| { rows.borrow_mut().insert(i, b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                .on_hover(cx.listener(move |ws, h: &bool, _, cx| {
                    if *h { ws.hover_activity(i, &a3, cx); }
                    else if ws.activity_hover.as_ref().is_some_and(|x| x.0 == i) { ws.activity_hover = None; cx.notify(); }
                }))
                .child(div().relative().flex_shrink_0().child(avatar)
                    .when_some(a.agent.clone(), |d, agent| d.child(div().absolute().right(px(-4.)).bottom(px(-4.)).size(px(15.)).rounded_full().bg(p.peek).flex().items_center().justify_center().child(tool_icon(&agent, 11., p)))))
                .child(v_flex().flex_1().min_w_0()
                    .child(h_flex().gap_1p5().min_w_0()
                        // The project, then its branch or worktree when that says something more.
                        .child(div().flex_shrink_0().max_w(px(220.)).text_size(px(ui)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(name.clone()))
                        .when(!a.branch.is_empty() && !a.branch.eq_ignore_ascii_case(&name), |d| d.child(div().min_w_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).truncate().child(a.branch.clone()))))
                    .child(div().text_size(px(ui - 0.5)).text_color(p.muted).truncate().child(a.title.clone())))
                .child(div().flex_shrink_0().w(px(18.)).flex().justify_center()
                    .when(a.state == 0, |d| d.child(icons::spinner(14., p.muted)))
                    .when(a.state == 1, |d| d.child(div().size(px(8.)).rounded_full().bg(p.warning))))
                // Close the session (its tab) from here, over the row's end on hover.
                // Its ground is the row's own, laid the same way (the popup's colour, then the hover tint over it), and
                // it keeps the row's rounded corners.
                .when_some(close_tab, |d, id| d.child(h_flex().absolute().right_0().top_0().bottom_0().pl(px(18.)).pr_1p5().items_center().rounded_r(px(7.))
                    .bg(linear_gradient(90., linear_color_stop(p.peek.opacity(0.), 0.), linear_color_stop(p.peek, 0.45)))
                    .child(div().absolute().inset_0().rounded_r(px(7.)).bg(linear_gradient(90., linear_color_stop(p.hover.opacity(0.), 0.), linear_color_stop(p.hover, 0.45))))
                    .opacity(0.).group_hover("activity-row", |s| s.opacity(1.))
                    .child(hover_action(SharedString::from(format!("act-close-{id}")), IconName::X, "Close session", p, cx.listener(move |ws, _, w, cx| {
                        cx.stop_propagation();
                        ws.activity_hover = None;
                        ws.request_close_tab(id, w, cx);
                    })))))
                .on_click(cx.listener(move |ws, _, w, cx| ws.open_activity(&a2, w, cx))));
          }
        }
        let tab = |id: &'static str, label: &'static str, n: usize, k: u8, cx: &mut Context<Self>| {
            let active = sel == k;
            // Text buttons: the chosen one in full colour, the others muted until hovered. One weight for all, so
            // choosing one never shifts the others.
            h_flex().id(id).relative().h(px(26.)).px_1p5().gap_1().cursor_pointer().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM)
                // The chosen list: full colour and a line under it, sitting on the rule below the buttons.
                .when(active, |d| d.text_color(p.text).child(div().absolute().left(px(4.)).right(px(4.)).bottom(px(-5.)).h(px(2.)).rounded_full().bg(p.text))).when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                .child(label).child(div().text_color(p.faint).child(n.to_string()))
                .on_click(cx.listener(move |ws, _, _, cx| {
                    // Left to right as the buttons stand: Recent, Running, Waiting, Open.
                    let pos = |k: u8| if k == 3 { 0. } else { k as f32 + 1. };
                    if k != sel { ws.activity_slide = Some((std::time::Instant::now(), (pos(k) - pos(sel)).signum())); }
                    ws.activity_tab = k; ws.activity_hover = None; cx.notify();
                }))
        };
        let pop = popup(p).id("activity-pop").top(top).left(left).w(px(w)).max_h((self.viewport_h.get() - px(TITLE_H + 40.)).max(px(120.))).p_1().gap_1()
            .child(h_flex().gap_1().px_1()
                .child(tab("act-recent", "Recent", counts[2].min(cap), 3, cx))
                .when(offered[0], |d| d.child(tab("act-running", "Running", counts[0], 0, cx)))
                .when(offered[1], |d| d.child(tab("act-waiting", "Waiting", counts[1], 1, cx)))
                .when(offered[2], |d| d.child(tab("act-open", "Open", counts[2], 2, cx))))
            .child(div().h(px(1.)).mx_1().bg(p.border))
            .child({
                // The new list slides in from the side of the button chosen, easing out, while it fades in.
                let t = self.activity_slide.map(|(at, _)| (at.elapsed().as_secs_f32() / 0.2).min(1.)).unwrap_or(1.);
                let dir = self.activity_slide.map(|(_, d)| d).unwrap_or(0.);
                let e = 1. - (1. - t).powi(3);
                div().id("activity-list").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden()
                    .child(div().relative().left(px(dir * 28. * (1. - e))).opacity(0.3 + 0.7 * e).child(list))
                    .child(canvas(|_, _, _| {}, move |_, _, window, _| if t < 1. { window.request_animation_frame(); }).size_0())
            });
        // What the hovered row's agent last said, in a card beside the list (left of it when the right is short).
        let preview = self.activity_hover.as_ref().and_then(|(i, text)| {
            let row = *self.activity_rows.borrow().get(i)?;
            let (card_w, card_h, vw, vh) = (320., 220., f32::from(self.viewport_w.get()), f32::from(self.viewport_h.get()));
            let (lx, rx) = (f32::from(left), f32::from(left) + w);
            let x = if rx + 8. + card_w <= vw - 8. { rx + 8. } else if lx - 8. - card_w >= 8. { lx - 8. - card_w } else { return None };
            let y = f32::from(row.top()).min(vh - card_h - 8.).max(TITLE_H);
            let body = match text {
                None => h_flex().gap_2().child(icons::spinner(12., p.muted)).child(div().text_size(px(ui - 1.)).text_color(p.muted).child("Reading…")).into_any_element(),
                Some(t) if t.trim().is_empty() => div().text_size(px(ui - 1.)).text_color(p.faint).child("Nothing to show yet.").into_any_element(),
                Some(t) => div().text_size(px(ui - 1.)).line_height(px((ui - 1.) * 1.45)).text_color(p.text).child(t.clone()).into_any_element(),
            };
            Some(popup(p).id("activity-preview").top(px(y)).left(px(x)).w(px(card_w)).max_h(px(card_h)).overflow_hidden().px_3().py_2p5().gap_1p5()
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child("Last message"))
                .child(body))
        });
        div().absolute().inset_0().child(pop).children(preview)
    }

    fn render_icon_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        const EMOJI: [&str; 32] = WORKSPACE_EMOJI;
        let mut grid = h_flex().flex_wrap().gap_0p5().p_1p5();
        for (i, e) in EMOJI.iter().enumerate() {
            let e = e.to_string();
            grid = grid.child(div().id(("emoji", i)).size(px(32.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .text_size(px(18.)).child(e.clone()).on_click(cx.listener(move |ws, _, _, cx| ws.set_workspace_icon(Some(e.clone()), cx))));
        }
        popup(p).id("workspace-icon-menu").max_h((self.viewport_h.get() - px(TITLE_H + 50.)).max(px(0.))).overflow_y_scroll().top(px(TITLE_H + 34.)).left(self.popup_left(px(10.), 296.)).w(self.popup_width(296.))
            .child(div().px_3().pt_2().text_size(px(self.ui_size())).text_color(p.muted).child("Workspace icon"))
            .child(grid)
            .child(h_flex().id("emoji-reset").mx_1p5().mb_1p5().h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(Icon::new(IconName::RotateCcw).size(px(13.)).text_color(p.icon))
                .child(div().text_size(px(self.ui_size())).text_color(p.text).child("Use default"))
                .on_click(cx.listener(|ws, _, _, cx| ws.set_workspace_icon(None, cx))))
    }

    fn render_workspace_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let mut menu = popup(p).id("workspace-options-menu").max_h((self.viewport_h.get() - px(TITLE_H + 50.)).max(px(0.))).overflow_y_scroll().top(px(TITLE_H + 34.)).left(self.popup_left(px(10.), 260.)).w(self.popup_width(260.));
        let mut header = "";
        for (i, (choice, title, count, icon)) in self.workspace_entries().into_iter().enumerate() {
            let local = choice.as_deref().is_some_and(|c| c.starts_with("local:"));
            let group = if local { "Local workspaces" } else { "Workspaces" };
            if group != header { header = group; menu = menu.child(div().px_1p5().pt_1().pb_0p5().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(group)); }
            let active = choice == self.ws_choice;
            let c2 = choice.clone();
            menu = menu.child(h_flex().id(("ws", i)).group("ws-item").h(px(metrics::menu_row() + 2.)).px_1p5().gap_2().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(div().size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.)).when(active, |d| d.bg(p.hover_strong))
                    .child(match icon { Some(e) => div().text_size(px(13.)).line_height(px(15.)).child(e).into_any_element(), None => Icon::new(IconName::LayoutGrid).size(px(13.)).text_color(p.icon).into_any_element() }))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).when(active, |d| d.font_weight(FontWeight::MEDIUM)).child(title))
                .when(active, |d| d.child(Icon::new(IconName::Check).size(px(13.)).text_color(p.text)))
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(count.to_string()))
                .when(local, |d| { let id = choice.clone().unwrap_or_default().trim_start_matches("local:").to_string(); let rid = id.clone(); d.child(
                    div().id(("ws-rename", i)).tip("Rename").size(px(20.)).flex().items_center().justify_center().rounded(px(4.)).opacity(0.).group_hover("ws-item", |s| s.opacity(1.)).hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                        .child(Icon::new(IconName::Pencil).size(px(11.)).text_color(p.faint))
                        .cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.rename_workspace_prompt(rid.clone(), w, cx); }))).child(
                    div().id(("ws-del", i)).size(px(20.)).flex().items_center().justify_center().rounded(px(4.)).opacity(0.).group_hover("ws-item", |s| s.opacity(1.)).hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                        .child(Icon::new(IconName::X).size(px(11.)).text_color(p.faint))
                        .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.remove_workspace(&id, cx); }))) })
                .on_click(cx.listener(move |ws, _, _, cx| ws.choose_workspace(c2.clone(), cx))));
        }
        menu.child(div().my_1().h(px(1.)).bg(p.border))
            .child(h_flex().id("ws-new").h(px(metrics::menu_row() + 2.)).px_1p5().gap_2().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(Icon::new(IconName::Plus).size(px(13.)).text_color(p.icon))
                .child(div().text_size(px(ui)).text_color(p.text).child("New workspace"))
                .on_click(cx.listener(|ws, _, w, cx| { ws.ws_menu = false; dialogs::new_workspace(ws, w, cx); })))
    }

    /// Project-independent connection, listed like a project row.
    fn global_row(&self, index: usize, conn: &Connection, name_w: Pixels, nested: bool, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let tab = self.tabs.iter().find_map(|t| match &t.kind { TabKind::Remote(r) if r.conn.id == conn.id => Some((t.id, r.status.clone())), _ => None });
        let open = tab.as_ref().is_some_and(|(id, _)| self.active_tab == Some(*id));
        let dot = tab.map(|(_, s)| match s { Status::Connected => p.success, Status::Connecting => p.warning, Status::Failed(_) => p.danger, Status::Idle => p.faint });
        let menu_open = self.global_menu.as_ref().is_some_and(|(i, _)| *i == index);
        let (c, c2) = (conn.clone(), conn.clone());
        let hue = theme::hue_for(&conn.host);
        super::reorder::draggable(h_flex().id(SharedString::from(format!("global-{}", conn.id))), super::reorder::DragKind::Connection(index), conn.name.clone(), p, cx.entity().downgrade()).group("global-row").relative().flex_shrink_0().ml_1().mr_1().mt(px(2.)).pl_2().when(nested, |d| d.pl(px(22.))).pr(px(10.)).h(px(36.)).gap_2p5().rounded(px(9.)).cursor_pointer()
            .when(open || menu_open, |d| d.bg(p.row_active)).when(!(open || menu_open), |d| d.hover(|d| d.bg(p.row_hover)))
            .child(div().relative().flex_shrink_0().size(px(22.)).rounded(px(5.)).flex().items_center().justify_center()
                .bg(hsla(hue / 360., 0.40, if p.dark { 0.28 } else { 0.91 }, 1.))
                .child(Icon::new(IconName::Globe).size(px(13.)).text_color(hsla(hue / 360., 0.50, if p.dark { 0.80 } else { 0.35 }, 1.)))
                .when_some(dot, |d, color| d.child(div().absolute().right(px(-3.)).bottom(px(-3.)).size(px(9.)).rounded_full().bg(color).border_2().border_color(p.window_solid))))
            .child(div().w(name_w).flex_shrink(1.).min_w(px(40.)).text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).whitespace_nowrap().overflow_hidden().text_ellipsis().child(conn.name.clone()))
            .child(div().flex_1().min_w_0().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).truncate().group_hover("global-row", |s| s.mr(px(52.))).child(format!("{} · {}", conn.protocol.label(), conn.host)))
            // Actions float over the row's end, sized like the project row's buttons.
            .child(h_flex().absolute().top(px(7.)).bottom(px(7.)).right(px(5.)).px_0p5().gap(px(2.)).items_center().rounded(px(6.))
                .when(!menu_open, |d| d.opacity(0.).group_hover("global-row", |s| s.opacity(1.)))

                .child(div().id(SharedString::from(format!("gplay-{}", conn.id))).tip("Connect").size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.row_solid_hover))
                    .child(Icon::new(IconName::Play).size(px(12.)).text_color(p.success))
                    .on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.open_tab(c2.clone(), cx); })))
                .child(div().id(SharedString::from(format!("gmore-{}", conn.id))).tip("More").size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.row_solid_hover))
                    .child(Icon::new(IconName::Ellipsis).size(px(13.)).text_color(p.icon))
                    .on_click(cx.listener(move |ws, ev: &ClickEvent, _, cx| { cx.stop_propagation(); ws.project_menu = None; ws.global_menu = if ws.global_menu.as_ref().is_some_and(|(i, _)| *i == index) { None } else { Some((index, ev.position().y)) }; cx.notify(); }))))
            .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| ws.open_tab(c.clone(), cx)))
    }

    fn render_global_menu(&self, index: usize, y: Pixels, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let Some(conn) = self.globals.get(index).cloned() else { return div().into_any_element() };
        let left = self.sidebar_right() - px(48.);
        // Compact rows, like a context menu.
        let item = |id: &'static str, icon: IconName, label: &str| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon)).child(div().text_size(px(ui - 0.5)).text_color(p.text).child(label.to_string()));
        let (c1, c2, c3, c4) = (conn.clone(), conn.clone(), conn.clone(), conn.clone());
        popup(p).top(self.place_menu(y, px(160.))).left(self.popup_left(left, 200.)).w(self.popup_width(200.))
            .child(item("gm-open", IconName::Play, "Open").cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.global_menu = None; ws.open_tab(c1.clone(), cx); })))
            .when(conn.protocol.is_ssh(), |d| { let c = conn.clone(); d.child(item("gm-ssh", IconName::SquareTerminal, "Open SSH terminal").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.global_menu = None; ws.open_ssh(&c, None, w, cx); }))) })
            .child(item("gm-edit", IconName::Settings2, "Edit…").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.global_menu = None; form::open(ws, Some(c2.clone()), None, w, cx); })))
            .child(item("gm-dup", IconName::Copy, "Duplicate").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { ws.global_menu = None; ws.duplicate_global(&c3, w, cx); })))
            .child(item("gm-group", IconName::Folder, if conn.group.is_empty() { "Move to group…" } else { "Rename group…" }).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| {
                ws.global_menu = None;
                let current = ws.globals.get(index).map(|c| c.group.clone()).unwrap_or_default();
                let existing: Vec<String> = { let mut g: Vec<String> = ws.globals.iter().map(|c| c.group.clone()).filter(|g| !g.is_empty()).collect(); g.sort(); g.dedup(); g };
                let hint = if existing.is_empty() { "Type a group name. Connections with the same group are listed together.".to_string() } else { format!("Existing groups: {}", existing.join(", ")) };
                dialogs::prompt(ws, "Move to group", hint, current, "Move", move |ws, name, cx| match crate::config::set_group(index, &name) { Ok(()) => ws.reload_connections(cx), Err(e) => crate::ui::toast(e.to_string(), cx) }, w, cx);
            })))
            .when(!conn.group.is_empty(), |d| d.child(item("gm-ungroup", IconName::FolderMinus, "Remove from group").cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.global_menu = None; match crate::config::set_group(index, "") { Ok(()) => ws.reload_connections(cx), Err(e) => crate::ui::toast(e.to_string(), cx) } }))))
            .child(item("gm-host", IconName::Clipboard, "Copy host").cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { ws.global_menu = None; cx.write_to_clipboard(ClipboardItem::new_string(format!("{}@{}:{}", c4.username, c4.host, c4.port))); cx.notify(); })))
            .child(div().my_1().h(px(1.)).bg(p.border))
            .child(item("gm-del", IconName::Trash, "Delete…").cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| {
                ws.global_menu = None;
                let name = ws.globals.get(index).map(|c| c.name.clone()).unwrap_or_default();
                dialogs::confirm_here(ws, format!("Delete \"{name}\"?"), "The connection is removed from Parcel. Files on the server are not touched.".into(), "Delete", move |ws, _w, cx| {
                    match crate::config::remove_global(index) { Ok(()) => ws.reload_connections(cx), Err(e) => crate::ui::toast(e.to_string(), cx) }
                }, w, cx);
            })))
            .into_any_element()
    }

    /// What an app row names after its folder ("Wordyol · Unity"): the framework when one is known, else the
    /// first toolchain (Go, Unity, Python…), else the first platform; nothing for a folder of plain scripts.
    fn app_kind_suffix(group: &[&crate::deploy::Target]) -> Option<String> {
        use crate::deploy::Kind;
        if let Some(s) = group.iter().find_map(|t| t.stack) { return Some(s.label().to_string()); }
        if let Some(t) = group.iter().find(|t| !t.kind.is_platform() && t.kind != Kind::Scripts) {
            return Some(match t.kind { Kind::Cargo => "Rust", Kind::Node => "Node.js", k => k.label() }.to_string());
        }
        group.iter().find(|t| t.kind.is_platform()).map(|t| t.kind.label().to_string())
    }

    /// One app (a folder's tools) as a single line: logo, name, live status chips (connected servers,
    /// running commands) and hover actions: run, deploy, connect, config. Clicking opens its page.
    /// `rel`: its folder from the project root, shown in the tooltip.
    fn deploy_row(&self, group: &[&crate::deploy::Target], title: String, rel: String, conns: &[&Connection], p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let t = group.iter().find(|t| t.kind.is_platform()).or(group.first()).copied().expect("non-empty group");
        let open = self.active().is_some_and(|tab| matches!(&tab.kind, TabKind::Deploy(d) if d.dir == t.dir));
        let (target, target2) = (t.clone(), t.clone());
        let all = || group.iter().flat_map(|g| g.commands.iter());
        let primary = primary_command(group);
        let deploy = deploy_command(group);
        // No deploy command but a server uploads this folder: Deploy uploads (after building, for build output).
        let upload = if deploy.is_none() {
            self.projects.iter().filter(|pr| t.dir.starts_with(&pr.root)).max_by_key(|pr| pr.root.as_os_str().len())
                .and_then(|pr| upload_deploy(&pr.root, &t.dir, group, conns))
        } else { None };
        // Chips: servers that are connected now, commands running now.
        let mut chips: Vec<(String, Hsla)> = conns.iter().filter_map(|c| self.conn_dot(c, p).filter(|d| *d != p.danger).map(|d| (c.name.clone(), d))).collect();
        for (dir, command) in self.running_cmds.keys() {
            if dir != &t.dir { continue; }
            let label = all().find(|c| &c.command == command).map(|c| c.label.clone()).unwrap_or_else(|| "running".into());
            chips.push((label, p.accent));
        }
        let kinds = group.iter().map(|g| g.kind.label()).collect::<Vec<_>>().join(" · ");
        let tip: SharedString = if rel.is_empty() { kinds.into() } else { format!("{rel} · {kinds}").into() };
        let suffix = Self::app_kind_suffix(group);
        let btn = |id: String, icon: IconName, color: Hsla, tip: SharedString| div().id(SharedString::from(id)).tip(tip).size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.row_solid_hover))
            .child(Icon::new(icon).size(px(12.)).text_color(color));
        let first_conn = conns.first().map(|c| (*c).clone());
        // The buttons paint no background: on hover the title ends before them and the chips step aside.
        let buttons = primary.is_some() as usize + (deploy.is_some() || upload.is_some()) as usize + first_conn.is_some() as usize + 1;
        let room = buttons as f32 * 22. + 8.;
        // An opaque ground in the row's hover tone, fading in from the left: a long name slides under the buttons.
        let ground = p.row_solid_hover;
        let actions = h_flex().absolute().top(px(4.)).bottom(px(4.)).right(px(5.)).pl(px(18.)).pr_0p5().gap(px(2.)).items_center().rounded_r(px(6.))
            .bg(linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.28)))
            .opacity(0.).group_hover("app-row", |s| s.opacity(1.))
            .when_some(primary, |d, (rt, cmd)| { let (dir, name) = (rt.dir.clone(), rt.name.clone());
                d.child(btn(format!("run-{}", t.id), IconName::Play, p.success, format!("Run · {}", cmd.label).into()).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.run_command(dir.clone(), cmd.clone(), name.clone(), w, cx); }))) })
            .when_some(deploy, |d, (rt, cmd)| { let (dir, name) = (rt.dir.clone(), rt.name.clone());
                d.child(btn(format!("ship-{}", t.id), IconName::Rocket, p.icon, format!("Deploy · {}", cmd.label).into()).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.run_command(dir.clone(), cmd.clone(), name.clone(), w, cx); }))) })
            .when_some(upload, |d, u| { let tip = u.tip.clone();
                d.child(btn(format!("ship-{}", t.id), IconName::Rocket, p.icon, tip.into()).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.deploy_upload(u.conn.clone(), u.root.clone(), u.build.clone(), w, cx); }))) })
            .when_some(first_conn, |d, c| d.child(btn(format!("srv-{}", t.id), IconName::Server, p.icon, "Connect to server".into()).cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.open_tab(c.clone(), cx); }))))
            .child(btn(format!("cfg-{}", t.id), IconName::FileCog, p.icon, "Open config".into()).cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.open_local_file(target2.file.clone(), w, cx); })));
        h_flex().id(SharedString::from(format!("deploy-{}", t.id))).group("app-row").relative().flex_shrink_0().ml(px(CHILD_ML)).mr_1().mt(px(2.)).pl_2().pr_2().h(px(28.)).gap_2().rounded(px(7.)).cursor_pointer()
            .tip_side(tip)
            .when(open, |d| d.bg(p.row_active)).when(!open, |d| d.hover(|d| d.bg(p.row_hover)))
            .child(deploy_logo(t, 15., p))
            // The name keeps its room; the kind after it is the first to be cut short.
            .child(h_flex().flex_1().min_w_0().gap_1p5().items_baseline().group_hover("app-row", move |s| s.mr(px(room)))
                .child(div().min_w_0().flex_shrink(1.).truncate().text_size(px(ui - 0.5)).text_color(p.text).child(title))
                .when_some(suffix, |d, k| d.child(div().flex_1().min_w_0().truncate().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(format!("· {k}")))))
            .children(chips.into_iter().take(3).map(|(label, color)| h_flex().flex_shrink_0().group_hover("app-row", |s| s.opacity(0.)).h(px(16.)).px_1p5().gap_1().rounded_full().bg(p.hover).text_size(px((ui - 2.5).max(9.5))).text_color(p.muted)
                .child(div().size(px(6.)).rounded_full().bg(color)).child(label)))
            .child(actions)
            .on_click(cx.listener(move |ws, _, _, cx| ws.open_deploy(target.clone(), cx)))
    }

    /// A short warning for a connection whose local folder (`context`) isn't there, see `missing_context`.
    pub(super) fn conn_warning(&self, conn: &Connection) -> Option<String> {
        let root = match &conn.source {
            crate::config::Source::Project { root, .. } => self.projects.iter().filter(|pr| root.starts_with(&pr.root)).max_by_key(|pr| pr.root.as_os_str().len()).map(|pr| pr.root.clone()).unwrap_or_else(|| root.clone()),
            _ => self.current()?.root.clone(),
        };
        missing_context(&root, conn)
    }

    /// Connection status as a dot color, when it has a tab open.
    fn conn_dot(&self, conn: &Connection, p: &Palette) -> Option<Hsla> {
        self.tabs.iter().find_map(|t| match &t.kind { TabKind::Remote(r) if r.conn.id == conn.id => Some(match r.status { Status::Connected => p.success, Status::Connecting => p.warning, Status::Failed(_) => p.danger, Status::Idle => p.faint }), _ => None })
    }

    /// A server that belongs to no app, as one line: status dot, name, protocol; connect and edit on hover.
    fn server_row(&self, conn: &Connection, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let open = self.tabs.iter().any(|t| matches!(&t.kind, TabKind::Remote(r) if r.conn.id == conn.id) && self.active_tab == Some(t.id));
        let dot = self.conn_dot(conn, p);
        let (c, c2, edit) = (conn.clone(), conn.clone(), conn.clone());
        let tip: SharedString = format!("{}@{}:{}{}", conn.username, conn.host, conn.port, if conn.remote_path.is_empty() { String::new() } else { format!(" · {}", conn.remote_path) }).into();
        let warning = self.conn_warning(conn);
        h_flex().id(SharedString::from(format!("conn-{}", conn.id))).group("server-row").relative().flex_shrink_0().ml(px(CHILD_ML)).mr_1().mt(px(2.)).pl_2().pr_2().when(warning.is_none(), |d| d.h(px(28.))).when(warning.is_some(), |d| d.py_1()).gap_2().rounded(px(7.)).cursor_pointer()
            .tip_side(tip)
            .when(open, |d| d.bg(p.row_active)).when(!open, |d| d.hover(|d| d.bg(p.row_hover)))
            .child(div().relative().size(px(15.)).flex_shrink_0().flex().items_center().justify_center()
                .child(Icon::new(if conn.is_global() { IconName::Globe } else { IconName::Server }).size(px(14.)).text_color(p.icon))
                .when_some(dot, |d, color| d.child(div().absolute().right(px(-3.)).bottom(px(-2.)).size(px(7.)).rounded_full().bg(color).border_1().border_color(p.window_solid))))
            .child(v_flex().flex_1().min_w_0()
                .child(div().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).group_hover("server-row", |s| s.mr(px(40.))).child(conn.name.clone()))
                .when_some(warning, |d, w| d.child(div().min_w_0().truncate().text_size(px((ui - 2.5).max(9.5))).text_color(p.warning).child(w))))
            .child(div().flex_shrink_0().text_size(px((ui - 2.5).max(9.5))).text_color(p.faint).group_hover("server-row", |s| s.opacity(0.)).child(conn.protocol.label()))
            .child(h_flex().absolute().top(px(4.)).bottom(px(4.)).right(px(5.)).pl(px(18.)).pr_0p5().gap(px(2.)).items_center().rounded_r(px(6.))
                .bg({ let ground = p.row_solid_hover; linear_gradient(90., linear_color_stop(ground.opacity(0.), 0.), linear_color_stop(ground, 0.28)) })
                .opacity(0.).group_hover("server-row", |s| s.opacity(1.))
                .child(row_action(SharedString::from(format!("go-{}", conn.id)), IconName::Play, p.success, p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.open_tab(c2.clone(), cx); })))
                .when(conn.editable(), |d| d.child(row_action(SharedString::from(format!("edit-{}", conn.id)), IconName::Settings2, p.icon, p, cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); form::open(ws, Some(edit.clone()), None, w, cx); })))))
            .on_click(cx.listener(move |ws, _, _, cx| ws.open_tab(c.clone(), cx)))
    }

    /// The servers section of an app's page: every connection that deploys this folder.
    fn app_servers(&self, t: &crate::deploy::Target, p: &Palette, cx: &mut Context<Self>) -> Option<Div> {
        let ui = self.ui_size();
        let project = self.projects.iter().filter(|pr| t.dir.starts_with(&pr.root)).max_by_key(|pr| pr.root.as_os_str().len())?;
        let mut dirs: Vec<PathBuf> = vec![];
        for o in self.deploy_targets(&project.root) { if !dirs.contains(&o.dir) { dirs.push(o.dir.clone()); } }
        let conns: Vec<&Connection> = project.connections.iter().filter(|c| app_dir(&project.root, &dirs, c).as_ref() == Some(&t.dir)).collect();
        let mut list = v_flex().rounded(px(10.)).border_1().border_color(p.border);
        for (i, c) in conns.iter().enumerate() {
            let dot = self.conn_dot(c, p);
            let (c1, c2, c3) = ((*c).clone(), (*c).clone(), (*c).clone());
            list = list.child(h_flex().px_4().h(px(44.)).gap_3().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .child(div().size(px(8.)).rounded_full().bg(dot.unwrap_or(p.border)))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(ui)).text_color(p.text).truncate().child(c.name.clone()))
                    .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).truncate().child(c.summary())))
                .when(c.protocol.is_ssh(), |d| d.child(ghost_button(SharedString::from(format!("app-ssh-{}", c.id)), "SSH", p).on_click(cx.listener(move |ws, _, w, cx| ws.open_ssh(&c3, None, w, cx)))))
                .when(c.editable(), |d| d.child(ghost_button(SharedString::from(format!("app-edit-{}", c.id)), "Edit", p).on_click(cx.listener(move |ws, _, w, cx| form::open(ws, Some(c2.clone()), None, w, cx)))))
                .child(self.upload_state(c, p, cx))
                .child(small_button(SharedString::from(format!("app-open-{}", c.id)), if dot == Some(p.success) { "Open" } else if self.conn_busy(&c.id) { "Connecting…" } else { "Connect" }, p).on_click(cx.listener(move |ws, _, _, cx| ws.open_tab(c1.clone(), cx)))));
        }
        let root = t.dir.clone();
        let empty = conns.is_empty();
        Some(v_flex().gap_2()
            .child(h_flex().gap_2().items_baseline()
                .child(div().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Servers"))
                .child(div().text_size(px(ui - 2.)).text_color(p.faint).child(if empty { "None uploads this folder yet" } else { "Where this folder is uploaded" }))
                .child(div().flex_1())
                .child(small_button("app-add-server", "Add server", p).on_click(cx.listener(move |ws, _, w, cx| form::open(ws, None, Some(root.clone()), w, cx)))))
            .when(!empty, |d| d.child(list)))
    }

    /// A target's commands sorted into what people look for: run it, check/build it, ship it, maintain it.
    /// The first command of the most important group is the highlighted one; tooltips show the exact command.
    fn command_groups(&self, t: &crate::deploy::Target, p: &Palette, cx: &mut Context<Self>) -> Div { self.command_groups_in(t, &[0, 1, 2, 3], p, cx) }

    /// The target's commands in the given groups (see `command_group`), each group under its title.
    fn command_groups_in(&self, t: &crate::deploy::Target, groups: &[usize], p: &Palette, cx: &mut Context<Self>) -> Div {
        let ui = self.ui_size();
        let group_of = command_group;
        const TITLES: [(&str, &str); 4] = [("Run", "Start it locally or follow its logs"), ("Build & check", "Compile, test and lint"), ("Deploy", "Publish to the platform"), ("Maintenance", "Dependencies, caches and account")];
        let mut out = v_flex().gap_3();
        let highlight = [2usize, 0, 1, 3].into_iter().find(|g| groups.contains(g) && t.commands.iter().any(|c| group_of(c) == *g));
        for g in 0..4 {
            if !groups.contains(&g) { continue; }
            let mut cmds: Vec<(usize, &crate::deploy::Command)> = t.commands.iter().enumerate().filter(|(_, c)| group_of(c) == g).collect();
            if cmds.is_empty() { continue; }
            // Plain commands first (dev, build), their per-app variants (dev:api) after; five, then "+N more".
            cmds.sort_by_key(|(i, c)| (c.label.contains(':'), *i));
            let more_key = format!("cmds:{}:{g}", t.id);
            let all = self.sidebar_more.contains(&more_key);
            let total = cmds.len();
            let hidden = if all { 0 } else { total.saturating_sub(5) };
            let mut row = h_flex().flex_wrap().gap_1();
            for (k, (i, c)) in cmds.into_iter().enumerate() {
                if !all && k >= 5 { break; }
                let primary = Some(g) == highlight && k == 0;
                let running = self.running_command(&t.dir, &c.command, cx).is_some();
                let (dir, command, name) = (t.dir.clone(), c.clone(), t.name.clone());
                let icon = if c.production { IconName::Rocket } else if c.label == "Clear cache" || c.label.contains("clean") { IconName::Trash } else if g == 1 { IconName::Hammer } else if g == 3 { IconName::Wrench } else if c.label.contains("Log") || c.label.contains("Tail") { IconName::ScrollText } else if g == 2 { IconName::Rocket } else { IconName::Play };
                let tip: SharedString = c.command.clone().into();
                row = row.child(h_flex().id(SharedString::from(format!("cmd-{}-{i}", t.id))).h(px(26.)).px_2().gap_1p5().rounded(px(6.)).cursor_pointer()
                    .tip(if c.production { format!("{tip} · production, asks first") } else { tip.to_string() })
                    .when(primary, |d| d.bg(p.update_button).text_color(gpui::white()).hover(|d| d.bg(p.update_button_hover)))
                    .when(!primary, |d| d.bg(p.hover).text_color(p.text).hover(|d| d.bg(p.hover_strong)))
                    .child(if running { icons::spinner(11., if primary { gpui::white() } else { p.icon }).into_any_element() } else { Icon::new(icon).size(px(11.)).text_color(if primary { gpui::white() } else { p.icon }).into_any_element() })
                    .child(div().text_size(px(ui - 1.5)).child(c.label.clone()))
                    // Production: a small amber dot instead of a tag.
                    .when(c.production, |d| d.child(div().size(px(5.)).rounded_full().bg(if primary { gpui::white() } else { p.warning })))
                    .on_click(cx.listener(move |ws, _, w, cx| ws.run_command(dir.clone(), command.clone(), name.clone(), w, cx))));
            }
            if hidden > 0 || all && total > 5 {
                let k = more_key.clone();
                row = row.child(div().id(SharedString::from(format!("cmds-more-{}-{g}", t.id))).h(px(26.)).px_2().flex().items_center().rounded(px(6.)).cursor_pointer()
                    .text_size(px(ui - 1.5)).text_color(p.muted).hover(|d| d.bg(p.hover).text_color(p.text))
                    .child(if all { "Fewer".to_string() } else { format!("+{hidden} more") })
                    .on_click(cx.listener(move |ws, _, _, cx| { if !ws.sidebar_more.remove(&k) { ws.sidebar_more.insert(k.clone()); } cx.notify(); })));
            }
            out = out.child(v_flex().gap_1()
                .child(div().text_size(px(ui - 1.5)).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(TITLES[g].0))
                .child(row));
        }
        out
    }

    /// Project page: the project and its main command up top, then only the sections it has (Run for local
    /// commands and apps, Deploy for platforms, Servers for uploads), each with what ran recently. A folder
    /// Parcel recognizes nothing in gets a short explanation and the terminal instead.
    fn render_home(&self, root: &Path, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        // Never an empty page: the project is found through its worktrees too, and a folder not in this
        // workspace (or one still loading) says so.
        let Some(project) = self.home_project(root) else {
            let loading = self.projects.is_empty();
            let name = root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| root.display().to_string());
            return div().flex_1().flex().items_center().justify_center().child(v_flex().items_center().gap_2()
                .child(if loading { icons::spinner(18., p.muted).into_any_element() } else { Icon::new(IconName::LayoutGrid).size(px(28.)).text_color(p.faint).into_any_element() })
                .child(div().text_size(px(ui)).text_color(p.text).child(name))
                .child(div().text_size(px(ui - 1.5)).text_color(p.muted).child(if loading { "Loading the workspace…" } else { "This folder isn't a project of this workspace" })))
                .into_any_element();
        };
        let root = project.root.as_path();
        let deploys = self.deploy_targets(root);
        // The project folder's own tools are this page's commands; the apps below are the subfolders.
        let mut dirs: Vec<PathBuf> = vec![];
        for t in deploys { if !dirs.contains(&t.dir) && t.dir != root { dirs.push(t.dir.clone()); } }
        let root_targets: Vec<&crate::deploy::Target> = deploys.iter().filter(|t| t.dir == root).collect();
        let root_commands = root_targets.iter().find(|t| t.kind.is_platform()).or(root_targets.first()).map(|first| {
            let mut merged = (*first).clone();
            for t in &root_targets { for c in &t.commands { if !merged.commands.iter().any(|m| m.command == c.command) { merged.commands.push(c.clone()); } } }
            merged
        }).filter(|t| !t.commands.is_empty());
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let path = root.display().to_string().replacen(&home, "~", 1);

        // Which sections this kind of project has.
        let local = root_commands.as_ref().is_some_and(|t| t.commands.iter().any(|c| command_group(c) != 2));
        let deploy_targets: Vec<&crate::deploy::Target> = deploys.iter().filter(|t| t.commands.iter().any(|c| command_group(c) == 2)).collect();
        let open_todos = self.project_notes.get(&project.key).map(|n| n.open_todos()).unwrap_or(0);
        let notes_label = if open_todos == 0 { "Notes".to_string() } else { format!("Notes · {open_todos}") };
        let mut pages: Vec<(usize, &str)> = vec![];
        if local || !dirs.is_empty() || (deploy_targets.is_empty() && project.connections.is_empty()) { pages.push((0, "Run")); }
        if !deploy_targets.is_empty() { pages.push((1, "Deploy")); }
        if !project.connections.is_empty() { pages.push((2, "Servers")); }
        pages.push((super::notes_view::NOTES_PAGE, notes_label.as_str()));
        let page = pages.iter().position(|(k, _)| *k == self.home_page).unwrap_or(0);
        let key = pages.get(page).map(|(k, _)| *k);

        // Header: the project, and the one command it is most often started with.
        let tile = match (&project.avatar, project.app_icon.as_ref(), project.logo.as_ref()) {
            (_, Some(img_path), _) | (Avatar::Image(img_path), None, _) => img(img_path.clone()).size(px(36.)).object_fit(ObjectFit::Contain).into_any_element(),
            (Avatar::Badge { .. }, None, Some(logo)) => div().size(px(36.)).rounded(px(9.)).bg(p.hover).flex().items_center().justify_center().child(img(logo.clone()).size(px(22.))).into_any_element(),
            (Avatar::Badge { text, hue }, None, None) => div().size(px(36.)).rounded(px(9.)).flex().items_center().justify_center()
                .bg(hsla(hue / 360., 0.45, if p.dark { 0.28 } else { 0.91 }, 1.)).text_color(hsla(hue / 360., 0.50, if p.dark { 0.80 } else { 0.32 }, 1.))
                .text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(text.clone()).into_any_element(),
        };
        let main = root_commands.as_ref().and_then(|t| {
            let pick = t.commands.iter().find(|c| command_group(c) == 0 && c.primary && !c.production)
                .or_else(|| t.commands.iter().find(|c| command_group(c) == 0))
                .or_else(|| t.commands.iter().find(|c| command_group(c) == 1));
            pick.map(|c| (t.dir.clone(), t.name.clone(), c.clone()))
        });
        let main_button = main.map(|(dir, name, cmd)| {
            let busy = self.running_command(&dir, &cmd.command, cx).is_some();
            h_flex().id("home-main").h(px(28.)).px_2p5().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
                .tip(cmd.command.clone())
                .child(if busy { icons::spinner(11., p.icon).into_any_element() } else { Icon::new(IconName::Play).size(px(11.)).text_color(p.success).into_any_element() })
                .child(div().text_size(px(ui - 1.)).text_color(p.text).child(if busy { "Running".to_string() } else { cmd.label.clone() }))
                .on_click(cx.listener(move |ws, _, w, cx| ws.run_command(dir.clone(), cmd.clone(), name.clone(), w, cx)))
        });
        let (r1, r2, r3) = (root.to_path_buf(), root.to_path_buf(), root.to_path_buf());
        let header = h_flex().gap_3()
            .child(tile)
            .child(v_flex().flex_1().min_w_0()
                .child(div().text_size(px(ui + 4.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).truncate().child(project.name.clone()))
                .child(h_flex().gap_1p5().min_w_0().text_size(px(ui - 1.)).text_color(p.muted)
                    .child(div().min_w_0().truncate().child(path))
                    .when_some(project.branch.clone(), |d, b| d.child(div().flex_shrink_0().child("·")).child(div().flex_shrink_0().child(b)))))
            .children(main_button)
            .child(bar_button_tip("home-reveal", IconName::Folder, if cfg!(target_os = "macos") { "Show in Finder" } else { "Show folder" }, p, move |_, _, _| Workspace::reveal(&r1)))
            .child(bar_button_tip("home-term", IconName::SquareTerminal, "Terminal in this folder", p, cx.listener(move |ws, _, w, cx| ws.open_terminal_in(r2.clone(), w, cx))))
            .when(project.connections.is_empty(), |d| d.child(bar_button_tip("home-add-server-top", IconName::Server, "Add a server to upload to", p, cx.listener(move |ws, _, w, cx| form::open(ws, None, Some(r3.clone()), w, cx)))));

        // Section picker, only when there is more than one.
        let picker = (pages.len() > 1).then(|| {
            let labels: Vec<&str> = pages.iter().map(|(_, l)| *l).collect();
            let keys: Vec<usize> = pages.iter().map(|(k, _)| *k).collect();
            let this = cx.entity().downgrade();
            h_flex().child(metrics::segmented("home-page", &labels, page, ui - 1., p, window, cx, move |i, _, cx| {
                let k = keys[i];
                let _ = this.update(cx, |ws, cx| { ws.home_page = k; cx.notify(); });
            }))
        });

        let body: AnyElement = match key {
            // Nothing recognized: say what Parcel looks for, and offer the terminal.
            Some(0) if !local && dirs.is_empty() => {
                let (t1, t2) = (root.to_path_buf(), root.to_path_buf());
                v_flex().py_8().gap_3().items_center()
                    .child(div().text_size(px(ui + 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Nothing to run here yet"))
                    .child(div().max_w(px(440.)).text_center().text_size(px(ui - 1.)).line_height(px(ui + 5.)).text_color(p.muted)
                        .child("Parcel finds commands in package.json, composer.json, Cargo.toml, Go, Python and Xcode projects, Makefiles and deploy configs such as Vercel, Netlify, Cloudflare and Fly. Servers you add here can receive uploads."))
                    .child(h_flex().gap_2()
                        .child(small_button("home-empty-term", "Open terminal", p).on_click(cx.listener(move |ws, _, w, cx| ws.open_terminal_in(t1.clone(), w, cx))))
                        .child(ghost_button("home-empty-server", "Add server", p).on_click(cx.listener(move |ws, _, w, cx| form::open(ws, None, Some(t2.clone()), w, cx)))))
                    .into_any_element()
            }
            Some(0) => {
                let mut col = v_flex().gap_5();
                if let Some(t) = root_commands.as_ref().filter(|_| local) {
                    let (target, kinds) = (t.clone(), root_targets.iter().map(|g| g.kind.label()).collect::<Vec<_>>().join(" · "));
                    col = col.child(v_flex().gap_3()
                        .child(section_head("Commands", &kinds, ui, p).child(div().flex_1())
                            .child(small_button("home-root-details", "Details", p).on_click(cx.listener(move |ws, _, _, cx| ws.open_deploy(target.clone(), cx)))))
                        .child(self.command_groups_in(t, &[0, 1, 3], p, cx)));
                }
                if !dirs.is_empty() { col = col.child(self.home_apps(root, project, &dirs, p, cx)); }
                col.children(self.home_recent(root, project, false, p, cx)).into_any_element()
            }
            Some(1) => {
                let mut col = v_flex().gap_5();
                for t in &deploy_targets {
                    let name = if t.dir == root { t.name.clone() } else { t.dir.strip_prefix(root).unwrap_or(&t.dir).display().to_string() };
                    let env = self.state.deploy_env.get(&t.id).cloned();
                    let target = (*t).clone();
                    col = col.child(v_flex().gap_3()
                        .child(h_flex().gap_2()
                            .child(deploy_logo(t, 14., p))
                            .child(div().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(name))
                            .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 2.)).text_color(p.faint).child(match env { Some(e) => format!("{} · {e}", t.kind.label()), None => t.kind.label().to_string() }))
                            .child(small_button(SharedString::from(format!("home-deploy-{}", t.id)), "Details", p).on_click(cx.listener(move |ws, _, _, cx| ws.open_deploy(target.clone(), cx)))))
                        .child(self.command_groups_in(t, &[2], p, cx)));
                }
                col.children(self.home_recent(root, project, true, p, cx)).into_any_element()
            }
            Some(2) => self.home_servers(root, project, &dirs, p, cx).into_any_element(),
            _ => self.render_notes(root, project, p, cx),
        };

        div().id("home-scroll").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().child(v_flex().w_full().min_w_0().max_w(px(1000.)).mx_auto().p_6().gap_5()
            .child(header)
            .children(picker)
            .child(body))
            .into_any_element()
    }

    /// The apps in a project's subfolders, as cards with their run and deploy commands.
    fn home_apps(&self, root: &Path, project: &Project, dirs: &[PathBuf], p: &Palette, cx: &mut Context<Self>) -> Div {
        let ui = self.ui_size();
        let deploys = self.deploy_targets(root);
        let running: Vec<(PathBuf, String)> = self.running_cmds.keys().filter(|(d, _)| d.starts_with(root)).cloned().collect();
        // Cards fill the page in as many columns as fit (at least 240 px each).
        let side = |hidden: bool, w: Pixels| if hidden { px(16.) } else { w + px(8.) };
        let center = self.viewport_w.get() - side(self.state.layout.left_hidden, self.left_w()) - side(self.state.layout.right_hidden || self.settings_page.is_some(), self.right_w());
        let content_w = f32::from(center).min(1000.) - 48.;
        let cols = (((content_w + 10.) / 250.).floor() as u16).clamp(1, 4);
        let mut apps = div().grid().grid_cols(cols).gap_2p5();
        for dir in dirs {
            let group: Vec<&crate::deploy::Target> = deploys.iter().filter(|t| &t.dir == dir).collect();
            let Some(t) = group.iter().find(|t| t.kind.is_platform()).or(group.first()).copied() else { continue };
            let title = dir.strip_prefix(root).unwrap_or(dir).display().to_string();
            let all = || group.iter().flat_map(|g| g.commands.iter());
            let run = primary_command(&group)
                .or_else(|| group.iter().find_map(|g| g.commands.iter().find(|c| command_group(c) == 0 && !is_deploy_like(c)).map(|c| ((*g).clone(), c.clone()))));
            let ship = deploy_command(&group);
            let app_conns: Vec<&Connection> = project.connections.iter().filter(|c| app_dir(root, dirs, c).as_ref() == Some(dir)).collect();
            let upload = if ship.is_none() { upload_deploy(root, dir, &group, &app_conns) } else { None };
            let running_here: Vec<String> = running.iter().filter(|(d, _)| d == dir).map(|(_, cmd)| all().find(|c| &c.command == cmd).map(|c| c.label.clone()).unwrap_or_else(|| "running".into())).collect();
            let live = project.connections.iter().filter(|c| app_dir(root, dirs, c).as_ref() == Some(dir) && self.conn_dot(c, p) == Some(p.success)).map(|c| c.name.clone()).collect::<Vec<_>>();
            let kinds = group.iter().map(|g| g.kind.label()).collect::<Vec<_>>().join(" · ");
            let target = t.clone();
            let mut acts = h_flex().gap_1p5();
            if let Some((rt, cmd)) = run {
                let (d, n, label) = (rt.dir.clone(), rt.name.clone(), cmd.label.clone());
                let busy = self.running_command(&rt.dir, &cmd.command, cx).is_some();
                acts = acts.child(h_flex().id(SharedString::from(format!("home-run-{}", t.id))).h(px(26.)).px_2().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(if busy { icons::spinner(11., p.icon).into_any_element() } else { Icon::new(IconName::Play).size(px(11.)).text_color(p.success).into_any_element() })
                    .child(div().text_size(px(ui - 1.5)).text_color(p.text).child(if busy { "Running".to_string() } else { label }))
                    .on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.run_command(d.clone(), cmd.clone(), n.clone(), w, cx); })));
            }
            if let Some((rt, cmd)) = ship {
                let (d, n) = (rt.dir.clone(), rt.name.clone());
                acts = acts.child(h_flex().id(SharedString::from(format!("home-ship-{}", t.id))).h(px(26.)).px_2().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
                    .tip(cmd.command.clone())
                    .child(Icon::new(IconName::Rocket).size(px(11.)).text_color(p.icon))
                    .child(div().text_size(px(ui - 1.5)).text_color(p.text).child(cmd.label.clone()))
                    .on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.run_command(d.clone(), cmd.clone(), n.clone(), w, cx); })));
            } else if let Some(u) = upload {
                let busy = u.build.as_ref().is_some_and(|(d, c, _)| self.running_command(d, &c.command, cx).is_some()) || self.conn_busy(&u.conn.id);
                acts = acts.child(h_flex().id(SharedString::from(format!("home-ship-{}", t.id))).h(px(26.)).px_2().gap_1p5().rounded(px(7.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
                    .tip(u.tip.clone())
                    .child(if busy { icons::spinner(11., p.icon).into_any_element() } else { Icon::new(IconName::Rocket).size(px(11.)).text_color(p.icon).into_any_element() })
                    .child(div().text_size(px(ui - 1.5)).text_color(p.text).child("Deploy"))
                    .on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.deploy_upload(u.conn.clone(), u.root.clone(), u.build.clone(), w, cx); })));
            }
            apps = apps.child(v_flex().id(SharedString::from(format!("home-app-{}", t.id))).min_w_0().p_3().gap_2().rounded(px(10.)).border_1().border_color(p.border).cursor_pointer().hover(|d| d.bg(p.hover))
                .child(h_flex().gap_2()
                    .child(deploy_logo(t, 16., p))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(title))
                    .children(running_here.into_iter().take(1).map(|l| chip(l, Some(p.accent), ui, p)))
                    .children(live.into_iter().take(1).map(|l| chip(l, Some(p.success), ui, p))))
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).truncate().child(kinds))
                .child(acts)
                .on_click(cx.listener(move |ws, _, _, cx| ws.open_deploy(target.clone(), cx))));
        }
        v_flex().gap_2().child(section_head("Apps", "Tools found in each folder", ui, p)).child(apps)
    }

    /// The project's servers: connection state, what is waiting to upload, and Connect / Open.
    fn home_servers(&self, root: &Path, project: &Project, dirs: &[PathBuf], p: &Palette, cx: &mut Context<Self>) -> Div {
        let ui = self.ui_size();
        let mut servers = v_flex().rounded(px(10.)).border_1().border_color(p.border);
        for (i, c) in project.connections.iter().enumerate() {
            let dot = self.conn_dot(c, p);
            let app = app_dir(root, dirs, c).filter(|d| d != root).map(|d| d.strip_prefix(root).unwrap_or(&d).display().to_string()).unwrap_or_default();
            let warning = missing_context(root, c);
            let c1 = c.clone();
            servers = servers.child(h_flex().px_3().min_h(px(38.)).py_1().gap_2p5().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .child(div().size(px(8.)).flex_shrink_0().rounded_full().bg(dot.unwrap_or(p.border)))
                .child(v_flex().flex_shrink_0()
                    .child(div().text_size(px(ui - 0.5)).text_color(p.text).child(c.name.clone()))
                    .when_some(warning, |d, w| d.child(div().text_size(px((ui - 2.).max(10.))).text_color(p.warning).child(w))))
                .child(div().flex_1().min_w_0().truncate().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(format!("{}@{}", c.username, c.host)))
                .when(!app.is_empty(), |d| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).child(app)))
                .child(self.upload_state(c, p, cx))
                .child(small_button(SharedString::from(format!("home-conn-{}", c.id)), if dot == Some(p.success) { "Open" } else if self.conn_busy(&c.id) { "Connecting…" } else { "Connect" }, p).on_click(cx.listener(move |ws, _, _, cx| ws.open_tab(c1.clone(), cx)))));
        }
        let add_root = root.to_path_buf();
        v_flex().gap_2()
            .child(section_head("Servers", "Where files are uploaded", ui, p).child(div().flex_1())
                .child(ghost_button("home-add-server", "Add", p).on_click(cx.listener(move |ws, _, w, cx| form::open(ws, None, Some(add_root.clone()), w, cx)))))
            .child(servers)
    }

    /// What ran here lately (commands, or deploys): running ones first, then the last finished, newest first.
    /// Hovering a finished one offers to run it again.
    fn home_recent(&self, root: &Path, project: &Project, deploys_only: bool, p: &Palette, cx: &mut Context<Self>) -> Option<Div> {
        let ui = self.ui_size();
        let small = (ui - 2.).max(10.);
        let targets = self.deploy_targets(root);
        let find = |dir: &Path, command: &str| targets.iter().filter(|t| t.dir == dir).flat_map(|t| t.commands.iter().map(move |c| (t, c))).find(|(_, c)| c.command == command);
        let mut rows: Vec<AnyElement> = vec![];
        let row = |id: SharedString| h_flex().id(id).group("recent-row").relative().h(px(36.)).px_2().gap_2p5().rounded(px(7.)).hover(|d| d.bg(p.hover));
        for (dir, command) in self.running_cmds.keys().filter(|(d, _)| d.starts_with(root)) {
            let found = find(dir, command);
            if found.is_some_and(|(_, c)| (command_group(c) == 2) != deploys_only) || (found.is_none() && deploys_only) { continue; }
            let label = found.map(|(_, c)| c.label.clone()).unwrap_or_else(|| command.clone());
            let (run_dir, cmd, name) = (dir.clone(), found.map(|(_, c)| c.clone()), found.map(|(t, _)| t.name.clone()).unwrap_or_default());
            rows.push(row(SharedString::from(format!("recent-run-{command}"))).cursor_pointer()
                .child(icons::spinner(12., p.icon))
                .child(div().flex_shrink_0().text_size(px(ui - 0.5)).text_color(p.text).child(label))
                .child(div().flex_1().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(command.clone()))
                .child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child("Running"))
                .when_some(cmd, |d, cmd| d.on_click(cx.listener(move |ws, _, w, cx| ws.run_command(run_dir.clone(), cmd.clone(), name.clone(), w, cx))))
                .into_any_element());
        }
        let history: Vec<(usize, &crate::store::RunRecord)> = self.state.run_history.iter().enumerate().rev()
            .filter(|(_, r)| r.dir.starts_with(root) && r.deploy == deploys_only).take(8).collect();
        for (i, r) in history {
            let (icon, color) = match r.code { Some(0) => (IconName::CircleCheck, p.success), Some(_) => (IconName::CircleX, p.danger), None => (IconName::Ban, p.faint) };
            // The branch only when it isn't the one checked out now.
            let branch = r.branch.clone().filter(|b| Some(b) != project.branch.as_ref());
            let took = if r.secs >= 1 { format!(" · {}", super::notifications::duration(r.secs)) } else { String::new() };
            let again = find(&r.dir, &r.command).map(|(t, c)| (r.dir.clone(), c.clone(), t.name.clone()));
            rows.push(row(SharedString::from(format!("recent-{i}")))
                .child(Icon::new(icon).size(px(14.)).text_color(color))
                .child(div().flex_shrink_0().text_size(px(ui - 0.5)).text_color(p.text).child(r.label.clone()))
                .child(div().flex_1().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(r.command.clone()))
                .when_some(branch, |d, b| d.child(chip(b, None, ui, p)))
                .child(h_flex().flex_shrink_0().text_size(px(small)).text_color(p.faint).child(format!("{}{took}", ago(r.started)))
                    .when(r.code.is_some_and(|c| c != 0), |d| d.child(div().text_color(p.danger).child(" · Failed"))))
                // Run again: over the end of the row, only on hover.
                .when_some(again, |d, (dir, cmd, name)| d.child(h_flex().absolute().top_0().right_0().h_full().pl_8().pr_1p5().rounded_r(px(7.))
                    .bg(linear_gradient(90., linear_color_stop(p.card.opacity(0.), 0.), linear_color_stop(p.card, 0.35)))
                    .opacity(0.).group_hover("recent-row", |s| s.opacity(1.))
                    .child(small_button(SharedString::from(format!("recent-again-{i}")), "Run again", p)
                        .on_click(cx.listener(move |ws, _, w, cx| ws.run_command(dir.clone(), cmd.clone(), name.clone(), w, cx))))))
                .into_any_element());
        }
        if rows.is_empty() { return None; }
        Some(v_flex().gap_1().child(section_head("Recent", if deploys_only { "Deploys started here" } else { "Commands started here" }, ui, p)).children(rows))
    }

    fn render_deploy(&self, t: &crate::deploy::Target, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        // The tab keeps the target it was opened with; the current one has the chosen environment applied.
        let current = self.deploys.values().flatten().find(|x| x.id == t.id).cloned();
        let t = current.as_ref().unwrap_or(t);
        let ui = self.ui_size();
        let mut details = v_flex().rounded(px(10.)).border_1().border_color(p.border);
        for (i, (k, v)) in t.details.iter().enumerate() {
            details = details.child(h_flex().px_4().py_2p5().gap_4().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .child(div().w(px(150.)).flex_shrink_0().text_size(px(ui)).text_color(p.muted).child(k.clone()))
                .child(div().flex_1().min_w_0().text_size(px(ui)).text_color(p.text).child(v.clone())));
        }
        let actions = self.command_groups(t, p, cx);
        let (file, dash) = (t.file.clone(), t.dashboard.clone());
        // No deploy command here but a server uploads this folder: Deploy uploads with it.
        let group: Vec<&crate::deploy::Target> = self.deploys.values().flatten().filter(|o| o.dir == t.dir).collect();
        let upload = if deploy_command(&group).is_none() {
            self.projects.iter().filter(|pr| t.dir.starts_with(&pr.root)).max_by_key(|pr| pr.root.as_os_str().len()).and_then(|pr| {
                let mut dirs: Vec<PathBuf> = vec![];
                for o in self.deploy_targets(&pr.root) { if !dirs.contains(&o.dir) { dirs.push(o.dir.clone()); } }
                let conns: Vec<&Connection> = pr.connections.iter().filter(|c| app_dir(&pr.root, &dirs, c).as_ref() == Some(&t.dir)).collect();
                upload_deploy(&pr.root, &t.dir, &group, &conns)
            })
        } else { None };
        let upload_button = upload.map(|u| {
            let busy = u.build.as_ref().is_some_and(|(d, c, _)| self.running_command(d, &c.command, cx).is_some()) || self.conn_busy(&u.conn.id);
            let label = if u.build.is_some() { format!("Build and upload to {}", u.conn.name) } else { format!("Upload to {}", u.conn.name) };
            v_flex().gap_1()
                .child(div().text_size(px(ui - 1.5)).font_weight(FontWeight::MEDIUM).text_color(p.muted).child("Deploy"))
                .child(h_flex().child(h_flex().id("deploy-upload").h(px(26.)).px_2().gap_1p5().rounded(px(6.)).cursor_pointer()
                    .bg(p.update_button).text_color(gpui::white()).hover(|d| d.bg(p.update_button_hover))
                    .tip(u.build.as_ref().map(|(_, c, _)| format!("{} · then uploads {}", c.command, u.conn.context.trim())).unwrap_or_else(|| "What changed since the last upload".to_string()))
                    .child(if busy { icons::spinner(11., gpui::white()).into_any_element() } else { Icon::new(IconName::Rocket).size(px(11.)).text_color(gpui::white()).into_any_element() })
                    .child(div().text_size(px(ui - 1.5)).child(label))
                    .on_click(cx.listener(move |ws, _, w, cx| ws.deploy_upload(u.conn.clone(), u.root.clone(), u.build.clone(), w, cx)))))
        });
        div().id("deploy-scroll").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().child(v_flex().w_full().min_w_0().max_w(px(900.)).mx_auto().p_6().gap_5()
            .child(h_flex().gap_3()
                .child(div().size(px(42.)).rounded(px(11.)).bg(p.hover).flex().items_center().justify_center().child(deploy_logo(t, 22., p)))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(ui + 2.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child(t.name.clone()))
                    .child(div().text_size(px(ui)).text_color(p.muted).child(format!("{} · {}", t.kind.label(), t.dir.display()))))
                .child(ghost_button("open-config", "Open config", p).on_click(cx.listener(move |ws, _, w, cx| ws.open_local_file(file.clone(), w, cx))))
                .when_some(dash, |d, url| d.child(small_button("dashboard", "Dashboard", p).on_click(move |_, _, cx| cx.open_url(&url)))))
            .children(self.app_servers(t, p, cx))
            .children(upload_button)
            .when(!t.commands.is_empty(), |d| d.child(v_flex().gap_3().child(actions)
                .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child("Commands run in the terminal below, in this folder. Production deploys ask before running."))))
            // The environment the commands above use; Default leaves the tool's own default.
            .when(!t.environments.is_empty(), |d| {
                let mut labels: Vec<&str> = vec!["Default"];
                labels.extend(t.environments.iter().map(String::as_str));
                let chosen = self.state.deploy_env.get(&t.id).and_then(|e| t.environments.iter().position(|x| x == e)).map(|i| i + 1).unwrap_or(0);
                let (this, envs, root, tid) = (cx.entity().downgrade(), t.environments.clone(), self.current().map(|p| p.root.clone()).unwrap_or_default(), t.id.clone());
                d.child(h_flex().gap_3().text_size(px(ui - 1.)).text_color(p.muted).child("Environment")
                    .child(metrics::segmented("deploy-env", &labels, chosen, ui - 1.5, p, window, cx, move |i, _, cx| {
                        let env = if i == 0 { None } else { envs.get(i - 1).cloned() };
                        let (root, tid) = (root.clone(), tid.clone());
                        let _ = this.update(cx, |ws, cx| ws.set_deploy_env(root, tid, env, cx));
                    })))
            })
            .children(self.deploys.values().flatten().filter(|o| o.dir == t.dir && o.id != t.id).cloned().collect::<Vec<_>>().into_iter().map(|o| {
                // Other tools in the same folder (e.g. package.json scripts next to a Worker).
                let acts = self.command_groups(&o, p, cx);
                let file = o.file.clone();
                v_flex().gap_2()
                    .child(h_flex().gap_2()
                        .child(deploy_logo(&o, 14., p))
                        .child(div().flex_1().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(format!("{} · {}", o.kind.label(), o.name)))
                        .child(small_button(SharedString::from(format!("open-{}", o.id)), "Open", p).on_click(cx.listener(move |ws, _, w, cx| ws.open_local_file(file.clone(), w, cx)))))
                    .child(acts)
            }))
            .child(v_flex().gap_2().child(div().text_size(px(ui - 1.)).text_color(p.muted).child("Configuration")).child(details)))
    }

    fn render_tabs(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let left = if self.state.layout.left_hidden { px(8.) } else { self.left_w() + px(4.) };
        let right = if self.state.layout.right_hidden { px(8.) } else { self.right_w() + px(4.) };
        // Reserve the card border, bar padding, and the new-tab button.
        let available = (window.viewport_size().width - left - right - px(44.)).max(px(0.));
        let font = cx.theme().font_family.clone();
        let mut visible = self.visible_tabs(cx);
        // A tab in hand sits where the pointer has taken it, the others made way (see `reorder`).
        if self.reorder_drag.as_ref().is_some_and(|d| matches!(d.kind, super::reorder::DragKind::Tab(_))) {
            visible = self.drag_preview("tabs", visible.iter().map(|id| id.to_string()).collect()).iter().filter_map(|k| k.parse().ok()).collect();
        }
        let shown: Vec<&Tab> = visible.iter().filter_map(|id| self.tab(*id)).collect();
        let widths: Vec<_> = shown.iter().map(|tab| text_width(window, &font, &tab.title(), ui, FontWeight::NORMAL)).collect();
        // Tighten side padding before the tab strip needs to scroll.
        // Tabs are as tight as the row needs: side padding shrinks as tabs are added, and a label is at most
        // 170 px, so a long session subject doesn't take the row for itself.
        let padding = [8., 6., 5., 4.].into_iter().find(|padding| {
            widths.iter().map(|width| (*width + px(30. + padding * 2.)).min(px(170.))).sum::<Pixels>() <= available
        }).unwrap_or(4.);
        let mut tabs = h_flex().id("tabs").h_full().min_w_0().overflow_x_scroll().track_scroll(&self.tab_scroll)
            .on_drag_move(cx.listener(|ws, ev: &DragMoveEvent<super::reorder::Dragged>, _, cx| ws.tabs_drag_over(ev.bounds, ev.event.position, cx)));
        // The underline slides from the tab that was in front: note the change and how far along it is.
        let (from, to, since) = self.tab_line.get();
        if to != self.active_tab { self.tab_line.set((to, self.active_tab, std::time::Instant::now())); }
        let (line_from, _, line_since) = self.tab_line.get();
        let line_t = (line_since.elapsed().as_secs_f32() / 0.22).min(1.);
        let line_k = 1. - (1. - line_t).powi(3);
        let _ = (from, since);
        if self.reveal_tab.replace(false) { if let Some(i) = shown.iter().position(|t| Some(t.id) == self.active_tab) { self.tab_scroll.scroll_to_item(i); } }
        for tab in shown {
            let id = tab.id;
            let active = self.active_tab == Some(id);
            let mut attention = false;
            let mut tab_label = tab.title();
            // A project's home tab wears the project's icon, as the sidebar and the deck do.
            let home_avatar = match &tab.kind {
                TabKind::Home { root, .. } => self.home_project(root).map(|pr| (pr.avatar.clone(), pr.app_icon.clone(), pr.logo.clone())),
                _ => None,
            };
            let (icon, dirty, busy) = match &tab.kind {
                TabKind::Remote(r) => (if r.conn.is_global() { IconName::Globe } else { IconName::Server }, false, r.status == Status::Connecting || r.loading),
                TabKind::File(f) => (icons::file_icon(&f.title, false, false), f.save.dirty(), f.save.saving()),
                TabKind::Deploy(t) => (deploy_icon(t.kind), false, self.running_cmds.keys().any(|(d, _)| d == &t.dir)),
                TabKind::Diff { .. } => (IconName::FileDiff, false, false),
                TabKind::Preview(_) => (IconName::Eye, false, false),
                TabKind::Home { .. } => (IconName::LayoutGrid, false, false),
                TabKind::Goals => (IconName::Goal, false, false),
                TabKind::Disk(_) => (IconName::HardDrive, false, false),
                TabKind::Graph(_) => (IconName::GitGraph, false, false),
                TabKind::Changes(_) => (IconName::FileDiff, false, false),
                TabKind::Terminal { agent, view, .. } => {
                    let r = view.read(cx);
                    attention = r.needs_attention;
                    // An agent names its session in the terminal title ("✳ Fix login flow"): the tab shows that.
                    if agent.is_some() && !self.renamed_tabs.contains(&id) {
                        if let Some(t) = r.title.as_deref().map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string()).filter(|t| !t.is_empty()) { tab_label = t; }
                    }
                    if let Some(tool) = &r.active_tool {
                        tab_label = format!("{tab_label} · {tool}");
                    } else if agent.is_none() {
                        if let Some(cmd) = &r.active_command {
                            let short = cmd.split_whitespace().next().unwrap_or(cmd);
                            if !short.is_empty() {
                                tab_label = format!("{tab_label} · {short}");
                            }
                        }
                    }
                    let is_busy = r.busy || self.running_cmds.values().any(|w| w.upgrade().as_ref() == Some(view));
                    (IconName::SquareTerminal, false, is_busy)
                }
            };
            let agent_icon = match &tab.kind {
                TabKind::Terminal { agent, view, .. } => agent
                    .clone()
                    .or_else(|| view.read(cx).active_agent.clone()),
                _ => None,
            };
            // Resting on an agent's tab says which session it is: the name other sessions list it under, and its id.
            let session_tip = match (&tab.kind, &agent_icon) { (TabKind::Terminal { view, .. }, Some(agent)) => Some((view.clone(), agent.clone())), _ => None };
            // Agent icons can be turned off (the tab menu): the name gets the room, a dot still says busy or waiting.
            let bare = agent_icon.is_some() && home_avatar.is_none() && !self.state.settings.tab_agent_icons;
            // A tab making way (or the one in hand) glides from its old place; the one in hand is shaded.
            let (glide, lifted) = if self.reorder_drag.is_some() { (self.slide(&id.to_string()), self.is_dragged(&id.to_string())) } else { (0., false) };
            tabs = tabs.child(
                super::reorder::tab_draggable(h_flex().id(("tab", id as usize)), super::reorder::DragKind::Tab(id), tab_label.clone(), cx.entity().downgrade()).group("tab").relative().left(px(glide)).flex_shrink_0().h_full().px(px(padding)).gap_1p5().max_w(px(170.)).cursor_pointer()
                    .map(|d| match session_tip {
                        Some((view, agent)) => tip_lazy(d, move |cx| {
                            let id = view.read(cx).agent_session.clone()?;
                            let short: String = id.chars().take(8).collect();
                            Some(match crate::resume::session_name(&agent, &id) { Some(name) => format!("{name} · {short}"), None => format!("Session {short}") })
                        }),
                        None => d,
                    })
                    .when(lifted, |d| d.bg(p.hover).rounded(px(6.)))
                    .when(bare && (attention || busy), |d| d.child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(if attention { p.warning } else { p.accent })))
                    .when(!bare, |d| d.child(div().relative().size(px(16.)).flex().items_center().justify_center()
                        .child(match &agent_icon {
                            _ if home_avatar.is_some() => { let (a, own, logo) = home_avatar.as_ref().unwrap(); div().size(px(15.)).child(project_avatar(a, own.as_ref(), logo.as_ref(), p)).into_any_element() }
                            Some(c) => tool_icon(c, 16., p),
                            None if busy => icons::spinner(16., if active { p.text } else { p.faint }).into_any_element(),
                            None => Icon::new(icon).size(px(16.)).text_color(if active { p.text } else { p.faint }).into_any_element(),
                        })
                        .when(attention || (busy && agent_icon.is_some()), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .right(px(-2.))
                                    .top(px(-2.))
                                    .size(px(7.))
                                    .rounded_full()
                                    .bg(if attention { p.warning } else { p.accent })
                                    .border_1()
                                    .border_color(p.card),
                            )
                        })))
                    .child(div().min_w_0().text_size(px(ui)).truncate().text_color(if attention { p.warning } else if active { p.text } else { p.muted }).when(dirty, |d| d.pr(px(14.))).child(tab_label))
                    // The close button lies over the label's end on hover, on a fade into the tab's ground so the
                    // text never shows through it; a dirty file keeps its dot in view.
                    .child(h_flex().absolute().right_0().top_0().bottom_0().pl(px(18.)).pr(px((padding - 2.).max(2.))).items_center()
                        .bg(linear_gradient(90., linear_color_stop(p.card.opacity(0.), 0.), linear_color_stop(p.card, 0.5)))
                        .when(!dirty, |d| d.opacity(0.).group_hover("tab", |s| s.opacity(1.)))
                        .child(div().id(("close", id as usize)).size(px(18.)).flex().items_center().justify_center().rounded(px(4.)).hover(|d| d.bg(p.hover_strong))
                        .when(dirty, |d| d.child(div().size(px(7.)).rounded_full().bg(p.muted)))
                        .when(!dirty, |d| d.child(Icon::new(IconName::X).size(px(12.)).text_color(p.faint)))
                        .cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.request_close_tab(id, w, cx); }))))
                    // Measured, so the underline knows where it comes from.
                    .child({ let bounds = self.tab_bounds.clone(); canvas(move |b, _, _| { bounds.borrow_mut().insert(id, b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
                    .when(active, |d| {
                        let inset = padding.min(8.);
                        let map = self.tab_bounds.borrow();
                        let here = map.get(&id).copied();
                        // From the previous tab's place (relative to this one) to its own, easing out.
                        let (x, w) = match (here, line_from.and_then(|f| map.get(&f).copied())) {
                            (Some(h), Some(f)) if line_t < 1. => {
                                let (hw, fw) = (f32::from(h.size.width) - inset * 2., f32::from(f.size.width) - inset * 2.);
                                let dx = f32::from(f.left() - h.left());
                                (inset + dx * (1. - line_k), fw + (hw - fw) * line_k)
                            }
                            (Some(h), _) => (inset, f32::from(h.size.width) - inset * 2.),
                            _ => (inset, 0.),
                        };
                        let moving = line_t < 1.;
                        d.child(div().absolute().bottom_0().left(px(x)).w(px(w.max(0.))).h(px(2.)).rounded_full().bg(p.text)
                            .when(here.is_none(), |d| d.right(px(inset))))
                            .child(canvas(|_, _, _| {}, move |_, _, window, _| if moving { window.request_animation_frame(); }).size_0())
                    })
                    .on_click(cx.listener(move |ws, _, _, cx| { ws.activate_tab(id, cx); }))
                    // The middle button closes, as in browsers and editors.
                    .on_mouse_up(MouseButton::Middle, cx.listener(move |ws, _, w, cx| ws.request_close_tab(id, w, cx)))
                    // Right-click: what fits the tab (copy its path, rename a terminal…), then closing tabs. Last:
                    // it wraps the tab.
                    .context_menu({
                        let this = cx.entity().downgrade();
                        move |menu, w, cx| {
                            let Some(ws) = this.upgrade() else { return menu };
                            let menu = ws.read(cx).tab_menu(id, menu, this.clone(), cx);
                            let terminal = matches!(ws.read(cx).tab(id).map(|t| &t.kind), Some(TabKind::Terminal { .. }));
                            let targets = ws.read(cx).move_targets(id, cx);
                            // An agent's tab, with its conversation, to another project.
                            let menu = if targets.is_empty() { menu } else {
                                let weak = this.clone();
                                menu.submenu_with_icon(Some(Icon::new(IconName::FolderInput)), "Move to Project", w, cx, move |sub, _, _| {
                                    targets.iter().fold(sub.scrollable(true).max_h(px(360.)), |sub, (name, root)| {
                                        let (weak, root) = (weak.clone(), root.clone());
                                        sub.item(PopupMenuItem::new(name.clone()).on_click(move |_, _, cx| { let _ = weak.update(cx, |ws, cx| ws.move_tab_to_project(id, root.clone(), cx)); }))
                                    })
                                })
                            };
                            // Another agent's review of this one's work (see `review`).
                            let reviewers = if ws.read(cx).can_review(id, cx) { ws.read(cx).reviewers_for(id, cx) } else { vec![] };
                            let menu = if reviewers.is_empty() { menu } else {
                                let weak = this.clone();
                                menu.submenu_with_icon(Some(Icon::new(IconName::Eye)), "Second Opinion", w, cx, move |sub, _, _| {
                                    reviewers.iter().fold(sub, |sub, t| {
                                        let (weak, tool) = (weak.clone(), t.clone());
                                        sub.item(PopupMenuItem::new(t.name.replace(" Legacy", "")).on_click(move |_, w, cx| { let _ = weak.update(cx, |ws, cx| ws.second_opinion(id, Some(tool.clone()), w, cx)); }))
                                    })
                                })
                            };
                            let menu = if terminal { menu.separator() } else { menu };
                            ws.read(cx).tab_menu_close(id, menu, this.clone(), cx)
                        }
                    }),
            );
        }
        // The new-tab control sits right after the last tab, as browsers place it, not at the far end of the
        // bar: the mark of the kind opened last (one click starts it) and a chevron that opens the menu.
        let quick = self.quick_new_tool();
        let quick_tip: SharedString = match &quick { Some(t) => format!("New {} tab (⌘T)", t.name.replace(" Legacy", "")).into(), None => "New terminal tab (⌘T)".into() };
        let quick_mark: AnyElement = match &quick { Some(t) => tool_icon(&t.command, 13., p), None => Icon::new(IconName::SquareTerminal).size(px(13.)).text_color(p.icon).into_any_element() };
        h_flex().flex_shrink_0().h(px(30.)).pt(px(3.)).pl_2().pr_1().gap_0p5()
            .child(tabs)
            // Hovering either half shades both: one control with two halves, not two buttons.
            .child(h_flex().group("new-tab-control").flex_shrink_0().items_center()
                .child(div().id("new-tab").tip(quick_tip).h(px(22.)).w(px(22.)).flex().items_center().justify_center().rounded_l(px(6.)).cursor_pointer()
                    .group_hover("new-tab-control", |d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .child(quick_mark)
                    .on_click(cx.listener(|ws, _, w, cx| ws.open_quick_tab(w, cx))))
                .child(div().id("new-tab-menu").tip("Other agents and terminals").h(px(22.)).w(px(14.)).flex().items_center().justify_center().rounded_r(px(6.)).cursor_pointer()
                    .group_hover("new-tab-control", |d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .child(Icon::new(IconName::ChevronDown).size(px(10.)).text_color(p.faint))
                    .on_click(cx.listener(|ws, ev: &ClickEvent, _, cx| { ws.new_menu = !ws.new_menu; ws.new_menu_at = ws.new_menu.then(|| ev.position()); cx.notify(); }))))
            .child(div().flex_1())
    }

    /// Tabs whose list is virtual (`uniform_list`) and scrolls itself.
    fn right_tab_virtual(&self) -> bool { matches!(self.shown_right_tab(), RightTab::Changes | RightTab::Files) }

    fn render_center(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let bottom_h = px(self.state.layout.bottom_height.unwrap_or(260.));
        // The grid stands in for the card and its tabs, so the active tab isn't laid out while it shows.
        if self.deck_grid {
            let acts = self.activities(cx);
            let all = self.deck(&acts, cx);
            if !all.is_empty() {
                return v_flex().flex_1().min_w_0().h_full().child(self.render_deck_grid(&all, &acts, p, window, cx))
                    .when(self.terminal_open, |d| d.child(self.render_handle(Drag::Bottom, p, cx)).child(self.render_bottom_terminals(p, bottom_h, cx)))
                    .into_any_element();
            }
        }
        let body = { match self.active() {
            None => empty_state(self.ui_size(), p).into_any_element(),
            Some(Tab { id, kind: TabKind::Remote(r) }) => self.render_remote(*id, r, p, cx).into_any_element(),
            Some(Tab { kind: TabKind::Deploy(t), .. }) => self.render_deploy(t, p, window, cx).into_any_element(),
            Some(Tab { kind: TabKind::Home { root, .. }, .. }) => self.render_home(root, p, window, cx).into_any_element(),
            Some(Tab { kind: TabKind::Goals, .. }) => self.render_goals(p, window, cx),
            Some(Tab { kind: TabKind::Disk(d), .. }) => d.clone().into_any_element(),
            Some(Tab { id, kind: TabKind::Graph(_) }) => { let id = *id; self.render_graph_tab(id, p, window, cx) }
            Some(Tab { id, kind: TabKind::Changes(_) }) => self.render_changes_view(*id, p, window, cx),
            Some(Tab { id: tab_id, kind: TabKind::Terminal { view, agent, title } }) => {
                let loading = agent.is_some() && !view.read(cx).ready;
                let tab_id = *tab_id;
                let chat = agent.is_some() && self.chat_tabs.contains_key(&tab_id);
                // Terminal | Chat for agent tabs while the terminal is shown, in the pane's top-right corner on a
                // fade into the card, so text running under it fades out instead of colliding. It takes its own
                // clicks (the terminal under it doesn't start a selection) and lets scrolling through.
                // A second opinion's controls sit before it, in the same corner (see `review`).
                let review = if loading { None } else { self.render_review_corner(tab_id, p, window, cx) };
                let segmented = (!chat && agent.as_deref().is_some_and(super::chat_view::chat_supported)).then(|| {
                    let this = cx.entity().downgrade();
                    metrics::segmented("chat-switch", &["Terminal", "Chat"], chat as usize, self.ui_size() - 2., p, window, cx,
                        move |i, w, cx| { let _ = this.update(cx, |ws, cx| ws.set_chat(tab_id, i == 1, w, cx)); })
                });
                let switch = (review.is_some() || segmented.is_some()).then(|| {
                    h_flex().absolute().top_0().right_0().pl(px(28.)).pr(px(8.)).py(px(5.)).gap_2().items_center().block_mouse_except_scroll()
                        .bg(linear_gradient(90., linear_color_stop(p.card.opacity(0.), 0.), linear_color_stop(p.card, 0.35)))
                        .children(review).children(segmented)
                });
                if let Some(chat) = self.chat_tabs.get(&tab_id).filter(|_| chat).cloned() {
                    if self.focus_chat.take() { let input = chat.read(cx).input.clone(); window.defer(cx, move |window, cx| input.update(cx, |i, cx| i.focus(window, cx))); }
                    // The chat takes the terminal's place in the card, under the tab bar like any tab's body. It is
                    // its own cached view: the workspace redrawing (timers, other panels) doesn't rebuild it, and
                    // its way back to the terminal is in its composer's ⋯ menu.
                    div().flex_1().min_h_0().min_w_0().relative().flex().flex_col()
                        .child(AnyView::from(chat).cached(StyleRefinement::default().flex_1().min_h_0().min_w_0().w_full())).children(switch).into_any_element()
                } else {
                    if self.focus_terminal.take() { let v = view.clone(); window.defer(cx, move |window, cx| v.update(cx, |t, cx| t.focus(window, cx))); }
                    // Cached: the terminal rebuilds its grid only when its own content changes, not on every
                    // window refresh (a spinner's tick, a hover elsewhere).
                    div().flex_1().min_h_0().relative().px_1().pb_1().child(AnyView::from(view.clone()).cached(StyleRefinement::default().size_full())).children(switch)
                        // Loading state until the agent draws its first screen.
                        .when(loading, |d| { d.child(
                            v_flex().absolute().inset_0().bg(p.card).items_center().justify_center().gap_3()
                                .child(div().size(px(44.)).rounded(px(12.)).bg(p.hover).flex().items_center().justify_center().child(tool_icon(agent.as_deref().unwrap_or_default(), 22., p)))
                                .child(h_flex().gap_2().child(icons::spinner(16., p.muted))
                                    .child(div().text_size(px(self.ui_size())).text_color(p.muted).child(format!("Starting {title}…"))))) })
                        .into_any_element()
                }
            }
            Some(Tab { id: tab_id, kind: TabKind::File(f) }) => {
                let ui = self.ui_size();
                let path_text = match &f.origin { FileOrigin::Local(p) => p.display().to_string(), FileOrigin::Remote { path, .. } => path.clone() };
                // Only the folder inside the project (nothing at its root); the full path is on the name's tooltip.
                let dir_text = {
                    let short = self.short_paths(&path_text);
                    match short.rsplit_once(['/', '\\']) { Some((d, _)) if !d.is_empty() => format!("{d}/"), _ => String::new() }
                };
                let rich_kind = has_rich_view(&f.title);
                let rich = f.rich && rich_kind.is_some();
                let this = cx.entity().downgrade();
                let view_switch = rich_kind.map(|_| metrics::segmented("rich-source", &["Rich", "Source"], if rich { 0 } else { 1 }, ui - 1.5, p, window, cx,
                    move |i, _, cx| { let _ = this.update(cx, |ws, cx| ws.set_rich_view(i == 0, cx)); }));
                // The rendered view reads the editor's current text, so unsaved edits show too.
                let body = if rich {
                    let text = f.editor.read(cx).value().to_string();
                    let id = SharedString::from(format!("rich-{tab_id}"));
                    let folder = match &f.origin { FileOrigin::Local(path) => path.parent().map(Path::to_path_buf), FileOrigin::Remote { .. } => None };
                    // Asking for pictures ourselves turns off those written into the text itself; such a file keeps them.
                    let inline = text.contains("data:image/");
                    let view = if rich_kind == Some("html") { gpui_base::TextView::html(id, text) } else { gpui_base::TextView::markdown(id, text) };
                    let view = match folder { Some(folder) if !inline => view.image_source(move |src| super::page_picture(&folder, src)), _ => view };
                    div().id("rich-scroll").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().child(div().max_w(px(860.)).px_8().py_6().text_size(px(ui + 1.)).child(view.selectable(true))).into_any_element()
                } else {
                    div().flex_1().min_h_0().child(Editor::new(&f.editor).bordered(false).appearance(false).h_full().font_family(self.mono_font(cx)).text_size(px(self.state.settings.editor_font_size))).into_any_element()
                };
                v_flex().flex_1().min_h_0()
                    // Quiet by default: the name and its folder, Rich / Source where it applies, Save only with
                    // unsaved changes. Text size and Open in show on hover.
                    .child(h_flex().id("file-bar").group("file-bar").flex_shrink_0().h(px(36.)).px_3().gap_2().border_b_1().border_color(p.border)
                        .child(icons::file_icon_el(&f.title, false, false, 15., p.icon))
                        .child(div().id("file-name").text_size(px(ui)).text_color(p.text).tip(path_text.clone()).child(f.title.clone()))
                        .when(f.save.dirty(), |d| d.child(div().size(px(6.)).rounded_full().bg(p.muted)))
                        .child(div().flex_1().min_w_0().truncate().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(dir_text))
                        .children(view_switch)
                        // Text size: − / + (⌘− / ⌘=), click the number to reset. Source view only.
                        .when(!rich, |d| d.child(h_flex().gap_0p5().text_size(px(ui - 1.5)).text_color(p.muted).opacity(0.).group_hover("file-bar", |s| s.opacity(1.))
                            .child(div().id("editor-smaller").size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                                .tip("Smaller text (⌘−)")
                                .child(Icon::new(IconName::Minus).size(px(12.)).text_color(p.icon)).on_click(cx.listener(|ws, _, _, cx| ws.set_editor_size(-1., cx))))
                            .child(div().id("editor-size").min_w(px(22.)).text_center().cursor_pointer().hover(|d| d.text_color(p.text))
                                .tip("Reset text size (⌘0)")
                                .child(format!("{:.0}", self.state.settings.editor_font_size)).on_click(cx.listener(|ws, _, _, cx| ws.set_editor_size(0., cx))))
                            .child(div().id("editor-larger").size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                                .tip("Larger text (⌘=)")
                                .child(Icon::new(IconName::Plus).size(px(12.)).text_color(p.icon)).on_click(cx.listener(|ws, _, _, cx| ws.set_editor_size(1., cx))))))
                        .when(f.save.dirty() || f.save.saving(), |d| d.child(div().id("editor-save").px_2().h(px(24.)).flex().items_center().rounded(px(6.)).text_size(px(ui - 0.5)).text_color(p.text)
                            .cursor_pointer().hover(|d| d.bg(p.hover)).on_click(cx.listener(|ws, _, w, cx| ws.save_active(w, cx)))
                            .tip("Save (⌘S)")
                            .child(if f.save.saving() { shimmer("file-saving", "Saving…", p.text) } else { swap_in("file-save", div().child("Save")) })))
                        .when(matches!(f.origin, FileOrigin::Local(_)), |d| d.child(div().id("editor-open-in").size(px(24.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                            .when(!self.open_in_menu, |d| d.opacity(0.).group_hover("file-bar", |s| s.opacity(1.)))
                            .tip("Open in…")
                            .child(Icon::new(IconName::ExternalLink).size(px(14.)).text_color(p.icon))
                            .on_click(cx.listener(|ws, _, _, cx| { ws.open_in_menu = !ws.open_in_menu; cx.notify(); })))))
                    .child(body)
                    .into_any_element()
            }
            Some(Tab { kind: TabKind::Preview(v), .. }) => {
                let ui = self.ui_size();
                let picture = preview::is_image(&v.path);
                let (open, reveal) = (v.path.clone(), v.path.clone());
                let mono = self.mono_font(cx);
                let kind = preview::kind(&v.path);
                let centered = |el: AnyElement| div().size_full().p_6().flex().items_center().justify_center().child(el).into_any_element();
                // A card: the file's icon and name, then what it is and why there's no picture of it.
                let card = |first: String, note: Option<String>| centered(v_flex().items_center().gap_2()
                    .child(icons::file_icon_el(&v.title, false, false, 48., p.icon))
                    .child(div().text_size(px(ui)).text_color(p.text).child(v.title.clone()))
                    .child(div().text_size(px(ui - 1.5)).text_color(p.muted).child(first))
                    .when_some(note, |d, n| d.child(div().text_size(px(ui - 1.5)).text_color(p.faint).child(n)))
                    .into_any_element());
                let body: AnyElement = if picture { centered(img(v.path.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element()) } else { match &v.loaded {
                    None => centered(v_flex().items_center().gap_2().child(icons::spinner(18., p.muted)).child(div().text_size(px(ui - 1.)).text_color(p.muted).child("Preparing preview…")).into_any_element()),
                    Some(loaded) => match &loaded.content {
                        preview::Content::Picture(path) | preview::Content::Thumbnail(path) => centered(img(path.clone()).size_full().object_fit(ObjectFit::Contain).into_any_element()),
                        preview::Content::Text(lines) => {
                            let mut col = v_flex().w_full().gap(px(1.));
                            for line in lines { col = col.child(div().w_full().truncate().font_family(mono.clone()).text_size(px(ui - 1.)).text_color(p.text).child(line.clone())); }
                            if lines.len() >= preview::TAB_LINES { col = col.child(div().pt_2().text_size(px(ui - 1.5)).text_color(p.faint).child(format!("First {} lines", lines.len()))); }
                            div().id("preview-text").size_full().overflow_y_scroll().p_3().child(col).into_any_element()
                        }
                        preview::Content::Note(note) => card(format!("{kind} · {}", human_size(v.size)), Some(note.clone())),
                        preview::Content::Empty => card(format!("{kind} · empty"), None),
                    },
                } };
                v_flex().flex_1().min_h_0()
                    .child(h_flex().flex_shrink_0().h(px(36.)).px_3().gap_2().border_b_1().border_color(p.border)
                        .child(icons::file_icon_el(&v.title, false, false, 15., p.icon))
                        .child(div().text_size(px(ui)).text_color(p.text).child(v.title.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 1.5)).text_color(p.faint).child(format!("{} · {}", preview::kind(&v.path), human_size(v.size))))
                        .child(div().id("preview-open").px_2().h(px(24.)).flex().items_center().rounded(px(6.)).cursor_pointer().text_size(px(ui - 0.5)).text_color(p.text).hover(|d| d.bg(p.hover))
                            .child("Open in default app").on_click(move |_, _, _| Workspace::open_with(None, &open)))
                        .when(v.remote.is_none(), |d| d.child(div().id("preview-reveal").px_2().h(px(24.)).flex().items_center().rounded(px(6.)).cursor_pointer().text_size(px(ui - 0.5)).text_color(p.text).hover(|d| d.bg(p.hover))
                            .child(if cfg!(target_os = "macos") { "Reveal in Finder" } else { "Show in folder" }).on_click(move |_, _, _| Workspace::reveal(&reveal)))))
                    .child(div().flex_1().min_h_0().bg(p.hover.opacity(0.5)).child(body))
                    .into_any_element()
            }
            Some(Tab { kind: TabKind::Diff { text, .. }, .. }) => {
                let ui = self.ui_size();
                let mono = self.mono_font(cx);
                let mut lines = v_flex().w_full().py_1();
                for (i, line) in text.lines().enumerate().filter(|(_, l)| !l.starts_with("diff --git") && !l.starts_with("index ") && !l.starts_with("--- ") && !l.starts_with("+++ ")) {
                    let (bg, fg) = if line.starts_with('+') { (Some(p.success.opacity(0.12)), p.text) } else if line.starts_with('-') { (Some(p.danger.opacity(0.12)), p.text) } else if line.starts_with("@@") { (Some(p.hover), p.muted) } else { (None, p.text) };
                    lines = lines.child(div().id(("diff", i)).px_4().h(px(ui + 7.)).flex().items_center().when_some(bg, |d, c| d.bg(c)).text_color(fg).whitespace_nowrap().child(line.to_string()));
                }
                div().id("diff-scroll").flex_1().min_h_0().overflow_scroll().font_family(mono).text_size(px(ui)).child(lines).into_any_element()
            }
        } };
        // Other projects with agents running peek out above the card, like a deck with this one in front.
        let acts = self.activities(cx);
        let mut deck: Vec<DeckCard> = self.deck(&acts, cx).into_iter().filter(|c| self.selected.as_ref() != Some(&c.key)).collect();
        // Past two strips the deepest one says how many more there are (riffling still reaches them).
        // Two strips at most: more read as a tall stack over the card; the rest are counted on the deepest one.
        let hidden: Vec<String> = deck.iter().skip(2).map(|c| c.name.clone()).collect();
        deck.truncate(2);
        // After a switch through the deck the card settles into place from a little higher, fading in.
        let switch = self.deck_anim.as_ref().map(|(at, _)| (at.elapsed().as_secs_f32() / 0.24).min(1.)).filter(|t| *t < 1.);
        if switch.is_some() { window.request_animation_frame(); }
        let switch = switch.map(|t| 1. - (1. - t).powi(3));
        let center = card(p).id("center-card").relative().flex_1().min_h_0()
            .when_some(switch, |d, e| d.opacity(0.5 + 0.5 * e).mt(px(-10. * (1. - e))).mb(px(10. * (1. - e))))
            .on_scroll_wheel(cx.listener(Self::on_swipe))
            .child(self.render_tabs(p, window, cx))
            .child(body);
        let column = v_flex().flex_1().min_w_0().h_full();
        // Nothing is reserved without a deck, so the layout stays as it was.
        let column = if deck.is_empty() { column.child(center) } else {
            let reserve = DECK_EDGE + DECK_STEP * (deck.len() - 1) as f32;
            column.child(v_flex().relative().flex_1().min_h_0().pt(px(reserve)).children(self.render_deck(&deck, &hidden, reserve, p, window, cx))
                // A vertical two-finger swipe over the strips (not the card) riffles the deck.
                .child(div().absolute().top_0().left_0().right_0().h(px(reserve)).child(swipe_capture(cx.entity().downgrade(), Workspace::riffle_deck)))
                .child(center))
        };
        column.when(self.terminal_open, |d| d.child(self.render_handle(Drag::Bottom, p, cx)).child(self.render_bottom_terminals(p, bottom_h, cx))).into_any_element()
    }

    /// Every project with agents as a card in a grid where the center card was: who waits for you first, then who
    /// is working, with what each agent last said. Clicking a card brings that project to the front and closes
    /// the grid; the card of the shown project is outlined. Terminals aren't drawn here, only their last lines
    /// are read, so the grid costs no more than the card it replaces.
    fn render_deck_grid(&self, deck: &[DeckCard], acts: &[Activity], p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.ui_size();
        let small = (ui - 2.).max(10.);
        let mono = self.mono_font(cx);
        let rank = |s: u8| match s { 1 => 0, 0 => 1, _ => 2 };
        // Cards at least 280 px wide, as many per row as fit, sharing the width. The grid is measured as it is
        // drawn; the first frame goes by the window and is redrawn at once if that guess was off.
        let (gap, pad) = (12., 12.);
        let measured = self.deck_grid_w.get();
        let width = if measured > 0. { measured } else {
            let left = if self.state.layout.left_hidden { px(8.) } else { self.left_w() + px(4.) };
            let right = if self.state.layout.right_hidden { px(8.) } else { self.right_w() + px(4.) };
            f32::from(window.viewport_size().width - left - right)
        };
        let avail = (width - pad * 2.).max(200.);
        let cols = (((avail + gap) / (280. + gap)).floor() as usize).clamp(1, deck.len().max(1));
        let cell_w = (avail - gap * (cols - 1) as f32) / cols as f32;
        let measure = self.deck_grid_w.clone();
        let ruler = canvas(move |b, window, _| { let w = f32::from(b.size.width); if (measure.get() - w).abs() > 0.5 { measure.set(w); window.request_animation_frame(); } }, |_, _, _, _| {})
            .absolute().top_0().left_0().right_0().h_0();
        // Sessions, as the title bar's pill counts them (a project can have several waiting).
        let waiting = acts.iter().filter(|a| a.state == 1 && a.project.as_ref().is_some_and(|k| deck.iter().any(|c| &c.key == k))).count();
        let heading = h_flex().h(px(30.)).px(px(pad + 2.)).gap_1().text_size(px(small)).text_color(p.muted)
            .child(div().font_weight(FontWeight::MEDIUM).text_color(p.text).child(format!("{} project{} with agents", deck.len(), if deck.len() == 1 { "" } else { "s" })))
            .when(waiting > 0, |d| d.child(div().child("·")).child(div().text_color(p.warning).child(format!("{waiting} waiting for you"))))
            .child(div().flex_1())
            .child(div().text_color(p.faint).child("Click a card to open it · Esc closes · ⌥⌘O or the grid button brings it back"));
        let mut grid = div().flex().flex_wrap().gap(px(gap)).px(px(pad)).pb(px(pad));
        for c in deck {
            let (app_icon, logo) = self.deck_icon(&c.key, cx);
            let current = self.selected.as_ref() == Some(&c.key);
            let dot = match c.rank { 0 => p.warning, 1 => p.success, _ => p.faint };
            let top = acts.iter().filter(|a| a.project.as_ref() == Some(&c.key)).min_by_key(|a| rank(a.state));
            let lines: Vec<String> = top.and_then(|a| a.term.as_ref()).map(|t| t.read(cx).screen_text(6)).unwrap_or_default();
            let agent = top.and_then(|a| a.agent.clone());
            let state = match c.rank { 0 => "Waiting for you", 1 => "Working", _ => "Idle" };
            let header = h_flex().h(px(34.)).flex_shrink_0().pl(px(10.)).pr(px(12.)).gap_2()
                .child(div().size(px(18.)).flex_shrink_0().child(project_avatar(&c.avatar, app_icon, logo, p)))
                .child(div().flex_shrink_0().max_w(px(cell_w * 0.5)).truncate().text_size(px(ui - 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(c.name.clone()))
                .when(!c.branch.is_empty() && c.branch != c.name, |d| d.child(div().min_w_0().truncate().text_size(px(ui - 1.)).text_color(p.muted).child(c.branch.clone())))
                .when_some(c.ws_name.clone(), |d, w| d.child(div().min_w(px(24.)).truncate().text_size(px(ui - 1.)).text_color(p.muted).child(w)))
                .child(div().flex_1())
                .when(c.count > 1, |d| d.child(div().flex_shrink_0().text_size(px(small)).text_color(p.muted).child(c.count.to_string())))
                .child(if c.rank == 1 { icons::spinner(10., p.muted).into_any_element() } else { div().size(px(6.)).flex_shrink_0().rounded_full().bg(dot).into_any_element() });
            let status = h_flex().flex_shrink_0().px(px(10.)).pb(px(6.)).gap_1p5().text_size(px(small))
                .child(div().text_color(if c.rank == 2 { p.muted } else { dot }).child(state))
                .when_some(agent, |d, a| d.child(div().text_color(p.faint).child(a)));
            let mut preview = v_flex().flex_1().min_h_0().px(px(10.)).pb(px(8.)).gap_0p5().overflow_hidden()
                .font_family(mono.clone()).text_size(px(small)).text_color(p.muted);
            if lines.is_empty() { preview = preview.child(div().text_color(p.faint).child("No output yet")); }
            for l in lines { preview = preview.child(div().truncate().whitespace_nowrap().child(l)); }
            let (key, tab) = (c.key.clone(), c.tab);
            grid = grid.child(card(p).id(ElementId::Name(format!("grid-{}", c.key).into())).w(px(cell_w)).h(px(180.)).cursor_pointer()
                .when(current, |d| d.border_color(p.accent.opacity(0.55)))
                // Waiting for an answer: framed in amber where it stands (cards never move for it).
                .when(!current && c.rank == 0, |d| d.border_color(p.warning.opacity(0.7)))
                .when(!current && c.rank != 0, |d| d.hover(|d| d.border_color(p.border_strong)))
                .tip(match &c.ws_name { Some(w) => format!("Open {} in {w}", c.name), None => format!("Open {}", c.name) })
                .child(header)
                .child(div().flex_shrink_0().px(px(10.)).pb(px(4.)).text_size(px(ui - 1.)).text_color(p.text).truncate().child(c.title.clone()))
                .child(status)
                .child(preview)
                .on_click(cx.listener(move |ws, _, _, cx| if ws.selected.as_ref() == Some(&key) { ws.deck_grid = false; cx.notify(); } else { ws.deck_switch(key.clone(), tab, cx); })));
        }
        v_flex().relative().flex_1().min_h_0().child(ruler).child(heading).child(div().id("deck-grid").flex_1().min_h_0().overflow_y_scroll().child(grid)).into_any_element()
    }

    /// The deck's strips, deepest first so nearer ones (and then the card) cover their lower part. Only the
    /// visible band of each strip takes the pointer; the rest of its surface hangs below it, under the card.
    /// How many strips peek out behind the center card (other projects with agents; two at most).
    /// Whether any project has agents (the grid toggle shows only then).
    fn deck_has_cards(&self, cx: &App) -> bool {
        if self.welcome_open || self.setup_open { return false; }
        let acts = self.activities(cx);
        !self.deck(&acts, cx).is_empty()
    }

    fn deck_strips(&self, cx: &App) -> usize {
        if self.settings_page.is_some() || self.welcome_open || self.setup_open || self.deck_grid { return 0; }
        let acts = self.activities(cx);
        self.deck(&acts, cx).into_iter().filter(|c| self.selected.as_ref() != Some(&c.key)).count().min(2)
    }

    fn render_deck(&self, deck: &[DeckCard], hidden: &[String], reserve: f32, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let ui = self.ui_size();
        let ease = |t: f32| 1. - (1. - t).powi(3);
        let short = |s: &str| if s.chars().count() > 60 { format!("{}…", s.chars().take(59).collect::<String>()) } else { s.to_string() };
        let mut out = vec![];
        for (k, c) in deck.iter().enumerate().rev() {
            let (app_icon, logo) = self.deck_icon(&c.key, cx);
            let kf = k as f32;
            let top = reserve - DECK_EDGE - DECK_STEP * kf;
            // Hovering lifts the strip 3 px over 120 ms; leaving lets it down the same way.
            let lift = match &self.deck_hover {
                Some((key, at, up)) if key == &c.key => {
                    let t = (at.elapsed().as_secs_f32() / 0.12).min(1.);
                    if t < 1. { window.request_animation_frame(); }
                    3. * if *up { ease(t) } else { 1. - ease(t) }
                }
                _ => 0.,
            };
            // The project that just went back rises into its place from behind the card.
            let (drop, fade) = match &self.deck_anim {
                Some((at, key)) if key == &c.key => { let e = ease((at.elapsed().as_secs_f32() / 0.24).min(1.)); ((DECK_EDGE + DECK_STEP * kf) * (1. - e), e) }
                _ => (0., 1.),
            };
            let dot = match c.rank { 0 => p.warning, 1 => p.success, _ => p.faint };
            let surface = div().absolute().left_0().right_0().top(px(drop - lift)).h(px(DECK_EDGE + DECK_STEP * kf + 14.))
                .bg(p.peek).border_1().border_color(p.card_border).rounded_t(px(12.)).opacity((1. - 0.14 * kf) * fade).shadow(card_shadow(p));
            // The front strip has room for the project; deeper ones show only their edge and state.
            let surface = if k == 0 {
                surface.child(h_flex().h(px(DECK_EDGE - 2.)).pl(px(10.)).pr(px(12.)).gap_1p5()
                    .child(div().size(px(14.)).flex_shrink_0().child(project_avatar(&c.avatar, app_icon, logo, p)))
                    .child(div().flex_shrink_0().max_w(px(220.)).truncate().text_size(px(ui - 1.)).text_color(p.text).child(c.name.clone()))
                    .when(!c.branch.is_empty() && c.branch != c.name, |d| d.child(div().min_w_0().truncate().text_size(px(ui - 1.)).text_color(p.muted).child(c.branch.clone())))
                    .when_some(c.ws_name.clone(), |d, w| d.child(div().min_w(px(24.)).truncate().text_size(px(ui - 1.)).text_color(p.muted).child(w)))
                    .child(div().flex_1())
                    .when(c.count > 1, |d| d.child(div().flex_shrink_0().text_size(px((ui - 2.).max(10.))).text_color(p.muted).child(c.count.to_string())))
                    .child(if c.rank == 1 { icons::spinner(10., p.muted) } else { div().size(px(6.)).flex_shrink_0().rounded_full().bg(dot) }))
            } else {
                surface.child(div().absolute().top(px((DECK_STEP - 6.) / 2.)).right(px(14.)).size(px(6.)).rounded_full().bg(dot))
            };
            let (key, hkey, tab) = (c.key.clone(), c.key.clone(), c.tab);
            let inset = px(12. * (kf + 1.));
            out.push(div().id(ElementId::Name(format!("deck-{}", c.key).into())).absolute().top(px(top)).left(inset).right(inset)
                .h(px(if k == 0 { DECK_EDGE } else { DECK_STEP })).cursor_pointer()
                .child(surface)
                .when(k == 1 && !hidden.is_empty(), |d| d.child(div().id("deck-more").absolute().top(px(drop - lift)).right(px(22.)).h(px(DECK_STEP)).flex().items_center()
                    .text_size(px(ui - 3.)).line_height(px(DECK_STEP)).text_color(p.faint).opacity(fade).child(format!("+{}", hidden.len()))
                    .tip(hidden.join("\n"))))
                .tip(match &c.ws_name { Some(w) => format!("Switch to {} in {w} · {}", c.name, short(&c.title)), None => format!("Switch to {} · {}", c.name, short(&c.title)) })
                .on_hover(cx.listener(move |ws, h: &bool, _, cx| if *h || ws.deck_hover.as_ref().is_some_and(|x| x.0 == hkey) {
                    ws.deck_hover = Some((hkey.clone(), std::time::Instant::now(), *h)); cx.notify();
                }))
                .on_click(cx.listener(move |ws, _, _, cx| ws.deck_switch(key.clone(), tab, cx)))
                .into_any_element());
        }
        out
    }

    /// The bottom terminal panel: a tab per shell or command, drawn on the window without a card ("ghost").
    fn render_bottom_terminals(&self, p: &Palette, height: Pixels, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let mut tabs = h_flex().id("bterms").flex_1().min_w_0().gap_0p5().overflow_hidden()
            .on_drag_move(cx.listener(|ws, ev: &DragMoveEvent<super::reorder::Dragged>, _, cx| ws.tabs_drag_over(ev.bounds, ev.event.position, cx)));
        // A terminal tab in hand sits where the pointer has taken it, the others made way (see `reorder`).
        let mut order: Vec<usize> = (0..self.bottom_terms.len()).collect();
        if self.reorder_drag.as_ref().is_some_and(|d| matches!(d.kind, super::reorder::DragKind::Bottom(_))) {
            let keys: Vec<String> = self.bottom_terms.iter().map(|t| t.entity_id().as_u64().to_string()).collect();
            order = self.drag_preview("bottom", keys.clone()).iter().filter_map(|k| keys.iter().position(|x| x == k)).collect();
        }
        for i in order {
            let Some(t) = self.bottom_terms.get(i) else { continue };
            let (eid, key) = (t.entity_id().as_u64(), t.entity_id().as_u64().to_string());
            let (glide, lifted) = if self.reorder_drag.is_some() { (self.slide(&key), self.is_dragged(&key)) } else { (0., false) };
            let r = t.read(cx);
            let active = self.terminal.as_ref() == Some(t);
            let busy = r.busy || self.running_cmds.values().any(|w| w.upgrade().as_ref() == Some(t));
            let status = if r.exited || r.last_command_exit.is_some() { Some(if r.exited { r.exit_code } else { r.last_command_exit }) } else { None };
            let icon_el = if busy { icons::spinner(12., p.icon).into_any_element() }
                else if r.needs_attention { Icon::new(IconName::Bell).size(px(12.)).text_color(p.warning).into_any_element() }
                else if let Some(code) = status { Icon::new(if code == Some(0) { IconName::Check } else { IconName::CircleAlert }).size(px(12.)).text_color(if code == Some(0) { p.success } else { p.danger }).into_any_element() }
                else { Icon::new(IconName::SquareTerminal).size(px(12.)).text_color(p.icon).into_any_element() };
            let label = r.active_tool.clone().or_else(|| r.active_command.clone())
                .or_else(|| r.title.clone().filter(|s| !s.is_empty()).map(|t| t.split(" (").next().unwrap_or(&t).to_string()))
                .unwrap_or_else(|| r.cwd.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "Terminal".into()));
            let full = format!("{} — {}", label, r.cwd.display());
            tabs = tabs.child(super::reorder::tab_draggable(h_flex().id(("bterm", i)), super::reorder::DragKind::Bottom(eid), label.clone(), cx.entity().downgrade()).group("bterm").relative().left(px(glide)).h(px(24.)).max_w(px(220.)).min_w_0().pl_1p5().pr_0p5().gap_1().rounded(px(7.)).cursor_pointer()
                .when(active || lifted, |d| d.bg(p.row_active).text_color(p.text)).when(!active && !lifted, |d| d.text_color(p.muted).hover(|d| d.bg(p.hover).text_color(p.text)))
                .tip(full)
                .child(icon_el)
                .child(div().min_w_0().truncate().text_size(px(ui - 1.)).child(label))
                .child(div().id(("bterm-x", i)).size(px(16.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
                    .when(!active, |d| d.opacity(0.).group_hover("bterm", |s| s.opacity(1.)))
                    .child(Icon::new(IconName::X).size(px(10.)).text_color(p.icon))
                    .on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.close_bottom_terminal(i, w, cx); })))
                // Measured, so a drag knows how wide each tab is.
                .child({ let bounds = self.bottom_bounds.clone(); canvas(move |b, _, _| { bounds.borrow_mut().insert(eid, b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
                .on_click(cx.listener(move |ws, _, w, cx| ws.select_bottom_terminal(i, w, cx)))
                .on_mouse_up(MouseButton::Middle, cx.listener(move |ws, _, w, cx| ws.close_bottom_terminal(i, w, cx))));
        }
        tabs = tabs.child(div().id("bterm-new").tip("New terminal").size(px(24.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
            .child(thin_plus(11., p.icon))
            .on_click(cx.listener(|ws, _, w, cx| ws.new_bottom_terminal(w, cx))));
        let bypass = self.state.settings.bypass_permissions;
        v_flex().h(height).flex_shrink_0()
            .child(h_flex().flex_shrink_0().h(px(28.)).px_0p5().gap_1p5()
                .child(tabs)
                .child(h_flex().id("parcel-bypass-badge")
                    .tip(if bypass { "CLI permission bypass is on (Claude, Codex, Antigravity…). Click to turn it off." } else { "CLI permission bypass is off. Click to turn it on." })
                    .px_1p5().py_0p5().gap_1().rounded(px(5.)).cursor_pointer()
                    .bg(if bypass { p.warning.opacity(0.14) } else { p.hover }).hover(|d| d.bg(if bypass { p.warning.opacity(0.22) } else { p.hover_strong }))
                    .text_size(px((ui - 2.5).max(10.))).text_color(if bypass { p.warning } else { p.faint })
                    .child(div().size(px(5.)).rounded_full().bg(if bypass { p.warning } else { p.faint }))
                    .child(if bypass { "bypass permissions on" } else { "bypass permissions off" })
                    .on_click(cx.listener(|ws, _, _, cx| ws.toggle_bypass_permissions(cx))))
                // The new-tab menu, opened from here too: a + with a small chevron, the menu beside it.
                .child(h_flex().id("term-new-tab").tip("New tab (⌘T)").h(px(22.)).px_1().gap(px(1.)).flex_shrink_0().rounded(px(6.)).cursor_pointer()
                    .hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                    .child(Icon::new(IconName::Plus).size(px(13.)).text_color(p.icon))
                    .child(Icon::new(IconName::ChevronDown).size(px(10.)).text_color(p.faint))
                    .on_click(cx.listener(|ws, ev: &ClickEvent, _, cx| { let reopen = !ws.new_menu || ws.new_menu_at.is_none(); ws.new_menu = reopen; ws.new_menu_at = reopen.then(|| ev.position()); cx.notify(); })))
                .child(small_icon_button("close-term", IconName::X, p, cx.listener(|ws, _, w, cx| ws.toggle_terminal(w, cx)))))
            .child(div().flex_1().min_h_0().pb_0p5().children(self.terminal.clone().map(|v| AnyView::from(v).cached(StyleRefinement::default().size_full()))))
    }

    /// Monospace font for the editor: the terminal's family, else the platform's.
    pub(super) fn mono_font(&self, cx: &App) -> SharedString {
        terminal::resolve_font(&self.state.settings.terminal_font_family, cx).family
    }

    fn render_remote(&self, id: u64, r: &RemoteTab, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        match &r.status {
            Status::Connecting => return v_flex().flex_1().items_center().justify_center().gap_3()
                .child(icons::spinner(20., p.icon))
                .child(div().text_size(px(ui)).text_color(p.muted).child(format!("Connecting to {}:{}…", r.conn.host, r.conn.port)))
                .into_any_element(),
            Status::Failed(err) => {
                let changed = err.contains("has changed");
                return v_flex().flex_1().items_center().justify_center().gap_3().px_8()
                    .child(Icon::new(IconName::Unplug).size(px(22.)).text_color(p.danger))
                    .child(div().text_size(px(ui + 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(format!("Could not connect to {}", r.conn.name)))
                    .child(div().max_w(px(480.)).text_center().text_size(px(ui)).text_color(p.muted).child(err.clone()))
                    .child(h_flex().gap_2()
                        .child(small_button("retry", "Try again", p).on_click(cx.listener(move |ws, _, _, cx| ws.connect(id, cx))))
                        .when(err.to_lowercase().contains("password"), |d| d.child(ghost_button("pw", "Enter password", p).on_click(cx.listener(move |ws, _, w, cx| dialogs::secret(ws, id, false, w, cx)))))
                        .when(changed, |d| d.child(ghost_button("forget", "Forget saved host key", p).on_click(cx.listener(move |ws, _, _, cx| ws.forget_host(id, cx))))))
                    .into_any_element();
            }
            Status::Idle => return v_flex().flex_1().items_center().justify_center().gap_3()
                .child(Icon::new(IconName::Server).size(px(22.)).text_color(p.icon))
                .child(div().text_size(px(ui + 1.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(r.conn.name.clone()))
                .child(div().text_size(px(ui)).text_color(p.muted).child(r.conn.summary()))
                .when_some(self.conn_warning(&r.conn), |d, w| d.child(div().text_size(px(ui - 1.)).text_color(p.warning).child(w)))
                .child(small_button("idle-connect", "Connect", p).on_click(cx.listener(move |ws, _, _, cx| ws.connect(id, cx))))
                .into_any_element(),
            Status::Connected => {}
        }
        // Breadcrumb
        let mut crumbs = h_flex().flex_1().min_w_0().gap_0p5().overflow_hidden();
        let mut acc = String::new();
        let parts: Vec<&str> = r.cwd.split('/').filter(|s| !s.is_empty()).collect();
        crumbs = crumbs.child(crumb("crumb-root", "/", "/".into(), id, p, cx));
        for (i, part) in parts.iter().enumerate() {
            acc = format!("{acc}/{part}");
            crumbs = crumbs.child(Icon::new(IconName::ChevronRight).size(px(11.)).text_color(p.faint))
                .child(crumb(SharedString::from(format!("crumb-{i}")), part, acc.clone(), id, p, cx));
        }
        let selected_files = r.entries.iter().filter(|e| r.selected.contains(&e.path) && !e.is_dir).count();
        let up = remote::parent(&r.cwd);
        let toolbar = h_flex().group("remote-toolbar").flex_shrink_0().h(px(38.)).px_2().gap_0p5().border_b_1().border_color(p.border)
            .child(tip_button("up", IconName::ArrowUp, "Parent folder", p, cx.listener(move |ws, _, _, cx| ws.navigate(id, up.clone(), cx))))
            .child(tip_button("home", IconName::House, "Connection's remote path", p, { let home = r.conn.remote_path.clone(); cx.listener(move |ws, _, _, cx| ws.navigate(id, home.clone(), cx)) }))
            .child(crumbs)
            // Secondary actions fade in on hover, to the left of the always-visible Find / Refresh pair.
            .child(h_flex().gap_0p5().opacity(0.).group_hover("remote-toolbar", |s| s.opacity(1.))
                .child(tip_button("view-options", IconName::SlidersHorizontal, "Display options", p, cx.listener(|ws, _, _, cx| { ws.view_menu = !ws.view_menu; cx.notify(); })))
                .child(tip_button("go-to", IconName::CornerDownRight, "Go to folder… (⇧⌘G)", p, cx.listener(move |ws, _, w, cx| ws.go_to_folder(id, w, cx))))
                .when(r.conn.protocol.is_ssh(), |d| { let (conn, cwd) = (r.conn.clone(), r.cwd.clone()); d.child(tip_button("ssh", IconName::SquareTerminal, "Open terminal here (SSH)", p, cx.listener(move |ws, _, w, cx| ws.open_ssh(&conn, Some(cwd.clone()), w, cx)))) })
                .child(tip_button("new-folder", IconName::FolderPlus, "New folder", p, cx.listener(move |ws, _, w, cx| ws.new_remote_folder(id, w, cx)))))
            .when(r.loading, |d| d.child(icons::spinner(14., p.icon)))
            .when(r.filter_open, |d| d.when_some(r.filter.clone(), |d, f| d.child(div().w(px(170.)).flex_shrink_0()
                .on_key_down(cx.listener(move |ws, ev: &KeyDownEvent, w, cx| if ev.keystroke.key == "escape" { cx.stop_propagation(); ws.close_filter(id, w, cx); }))
                .child(gpui_component::input::Input::new(&f).small().cleanable(true).prefix(Icon::new(IconName::Search).size(px(12.)).text_color(p.faint))))))
            .when(!r.filter_open, |d| d.child(tip_button("find", IconName::Search, "Find (Enter searches the server)", p, cx.listener(move |ws, _, w, cx| { if let Some(t) = ws.remote_mut(id) { t.filter_open = true; if let Some(f) = t.filter.clone() { f.update(cx, |s, cx| s.focus(w, cx)); } } cx.notify(); }))))
            .child(tip_button("refresh-remote", IconName::RefreshCw, "Refresh", p, { let cwd = r.cwd.clone(); cx.listener(move |ws, _, _, cx| ws.navigate(id, cwd.clone(), cx)) }))
            .when(selected_files > 0, |d| d.child(
                h_flex().id("download").h(px(24.)).px_2().gap_1().rounded(px(6.)).bg(p.text).text_color(p.card).cursor_pointer()
                    .child(Icon::new(IconName::Download).size(px(12.))).child(div().text_size(px((ui - 1.5).max(10.))).child(format!("Download {selected_files}")))
                    .on_click(cx.listener(move |ws, _, w, cx| ws.start_download(id, w, cx)))));
        let (sort_col, sort_asc) = r.sort;
        let col = |c: u8, label: &'static str, cx: &mut Context<Self>| h_flex().id(("sort-col", c as usize)).gap_1().cursor_pointer().hover(|d| d.text_color(p.text))
            .when(sort_col == c, |d| d.text_color(p.muted).font_weight(FontWeight::MEDIUM))
            .child(label)
            .when(sort_col == c, |d| d.child(Icon::new(if sort_asc { IconName::ArrowUp } else { IconName::ArrowDown }).size(px(10.))))
            .on_click(cx.listener(move |ws, _, _, cx| ws.set_column_sort(id, c, cx)));
        let header = h_flex().flex_shrink_0().h(px(28.)).px_4().gap_3().text_size(px((ui - 2.).max(10.))).text_color(p.faint).border_b_1().border_color(p.border)
            .child(div().flex_1().min_w_0().child(col(0, "Name", cx))).child(h_flex().w(px(80.)).flex_shrink_0().justify_end().child(col(1, "Size", cx))).child(h_flex().w(px(90.)).flex_shrink_0().justify_end().child(col(2, "Modified", cx)));
        let query = r.filter.as_ref().map(|f| f.read(cx).value().to_lowercase()).unwrap_or_default();
        let show_hidden = self.state.settings.browser_show_hidden;
        let mut rows = v_flex().w_full().py_1();
        if let Some(e) = &r.list_error { rows = rows.child(div().px_4().py_3().text_size(px(ui)).text_color(p.danger).child(e.clone())); }
        if r.entries.is_empty() && r.list_error.is_none() && !r.loading { rows = rows.child(div().px_4().py_3().text_size(px(ui)).text_color(p.faint).child("This folder is empty")); }
        if let Some((q, found)) = &r.search {
            rows = rows.child(h_flex().px_4().py_1p5().gap_2().text_size(px(ui - 1.)).text_color(p.muted)
                .child(Icon::new(IconName::Search).size(px(12.)))
                .child(div().flex_1().truncate().child(match found { None => format!("Searching for \"{q}\" below {}…", r.cwd), Some(v) => format!("{} result{} for \"{q}\" below {}", v.len(), if v.len() == 1 { "" } else { "s" }, r.cwd) }))
                .child(small_button("clear-search", "Show folder", p).on_click(cx.listener(move |ws, _, _, cx| { if let Some(t) = ws.remote_mut(id) { t.search = None; if let Some(f) = &t.filter { let _ = f; } } cx.notify(); }))));
            for (i, e) in found.iter().flatten().enumerate() {
                let entry = e.clone();
                let rel = e.path.strip_prefix(&format!("{}/", r.cwd.trim_end_matches('/'))).unwrap_or(&e.path).to_string();
                rows = rows.child(h_flex().id(("found", i)).flex_shrink_0().h(px(28.)).mx_1().px_3().gap_2().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(icons::file_icon_el(&e.name, e.is_dir, false, 15., p.icon))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(rel))
                    .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(if e.is_dir { String::new() } else { human_size(e.size) }))
                    .on_click(cx.listener(move |ws, ev: &ClickEvent, w, cx| if ev.click_count() >= 2 {
                        if entry.is_dir { ws.navigate(id, entry.path.clone(), cx); } else { let (dir, e) = (crate::remote::parent(&entry.path), entry.clone()); ws.navigate(id, dir, cx); ws.open_remote_file(id, e, w, cx); }
                        if let Some(t) = ws.remote_mut(id) { t.search = None; }
                    })));
            }
        }
        // Only the rows on screen are built (uniform_list), so large folders stay fast.
        let visible: std::rc::Rc<Vec<usize>> = std::rc::Rc::new(if r.search.is_some() { vec![] } else {
            r.entries.iter().enumerate().filter(|(_, e)| (show_hidden || !e.name.starts_with('.')) && (query.is_empty() || e.name.to_lowercase().contains(&query))).map(|(i, _)| i).collect()
        });
        let list = (!visible.is_empty()).then(|| {
            let vis = visible.clone();
            uniform_list(("remote-rows", id as usize), vis.len(), cx.processor(move |ws: &mut Workspace, range: std::ops::Range<usize>, _window, cx| {
                let p = Palette::new(cx.theme());
                let Some(r) = ws.remote(id) else { return vec![] };
                let ui = ws.ui_size();
                range.filter_map(|k| vis.get(k).copied()).filter_map(|i| r.entries.get(i).map(|e| ws.remote_entry_row(id, i, e, r, ui, &p, cx).into_any_element())).collect::<Vec<_>>()
            })).flex_1().px_1().py_1()
        });
        let warning = self.conn_warning(&r.conn);
        v_flex().flex_1().min_h_0()
            .child(toolbar)
            .when_some(warning, |d, w| d.child(h_flex().flex_shrink_0().h(px(26.)).px_4().gap_1p5().border_b_1().border_color(p.border).text_size(px((ui - 1.5).max(10.))).text_color(p.warning)
                .child(Icon::new(IconName::TriangleAlert).size(px(12.))).child(div().min_w_0().truncate().child(w))))
            .child(header)
            // Dropping files uploads them here. Not `drag_over` / `on_drop`: gpui only counts a hovered element, and
            // after typing a drag from another app never hovers. Drag moves arrive regardless, so the list notes what
            // is over it and takes the release itself.
            .child(v_flex().id("remote-scroll").relative().flex_1().min_h_0().when(list.is_none(), |d| d.overflow_y_scroll())
                .when(cx.has_active_drag() && self.remote_drop.as_ref().is_some_and(|(t, _)| *t == id), |d| d.bg(p.selected))
                .on_drag_move(cx.listener(move |ws, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
                    let over = ev.bounds.contains(&ev.event.position);
                    let was = ws.remote_drop.as_ref().is_some_and(|(t, _)| *t == id);
                    if over { ws.remote_drop = Some((id, ev.drag(cx).paths().to_vec())); } else if was { ws.remote_drop = None; }
                    if over != was { cx.notify(); }
                }))
                // Rows dragged from the Files tab (or the Changes list) upload the same way.
                .on_drag_move(cx.listener(move |ws, ev: &DragMoveEvent<terminal::FileDrag>, _, cx| {
                    let over = ev.bounds.contains(&ev.event.position);
                    let was = ws.remote_drop.as_ref().is_some_and(|(t, _)| *t == id);
                    if over { ws.remote_drop = Some((id, ev.drag(cx).paths.clone())); } else if was { ws.remote_drop = None; }
                    if over != was { cx.notify(); }
                }))
                .child(canvas(|_, _, _| {}, {
                    let this = cx.entity().downgrade();
                    move |_, _, window, _| {
                        let this = this.clone();
                        window.on_mouse_event(move |_: &MouseUpEvent, phase, window, cx| {
                            if phase != DispatchPhase::Capture { return; }
                            let _ = this.update(cx, |ws, cx| {
                                if !ws.remote_drop.as_ref().is_some_and(|(t, _)| *t == id) { return; }
                                let Some((_, files)) = ws.remote_drop.take() else { return };
                                cx.notify();
                                // Set only while the pointer is over the list (see `on_drag_move`), so no bounds check
                                // here: this canvas scrolls with the rows.
                                if !cx.has_active_drag() { return; }
                                cx.stop_active_drag(window);
                                cx.stop_propagation();
                                ws.drop_upload(id, files, window, cx);
                            });
                        });
                    }
                }).absolute().top_0().left_0().size_full())
                .child(rows)
                .children(list))
            .into_any_element()
    }

    fn remote_entry_row(&self, id: u64, i: usize, e: &Entry, r: &RemoteTab, ui: f32, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement + use<> {
    let sel = r.selected.contains(&e.path);
    // Dragged onto a folder of the list, a row (with the selected ones, when it is one) moves there.
    let drag = terminal::RemoteDrag { tab: id, lead: e.clone(), label: if sel && r.selected.len() > 1 { format!("{} items", r.selected.len()).into() } else { e.name.clone().into() } };
    let row = h_flex().id(("entry", i)).w_full().flex_shrink_0().h(px(26.)).px_3().gap_3().rounded(px(6.)).cursor_default()
            .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
            .when(e.is_dir, |d| {
                let (tint, path, folder) = (p.accent.opacity(0.22), e.path.clone(), e.path.clone());
                d.drag_over::<terminal::RemoteDrag>(move |style, drag, _, _| if drag.tab == id && drag.lead.path != path { style.bg(tint) } else { style })
                    .on_drop(cx.listener(move |ws, drag: &terminal::RemoteDrag, _, cx| if drag.tab == id { ws.drop_move_remote(drag, folder.clone(), cx) }))
            })
            .when(sel, |d| d.bg(p.selected)).when(!sel, |d| d.hover(|d| d.bg(p.hover)))
            .child(h_flex().flex_1().min_w_0().gap_2()
                .child(icons::file_icon_el(&e.name, e.is_dir, false, 15., p.icon))
                .child(div().text_size(px(ui)).text_color(p.text).truncate().child(e.name.clone())))
            .child(div().w(px(80.)).flex_shrink_0().text_right().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(if e.is_dir { String::new() } else { human_size(e.size) }))
            .child(div().w(px(90.)).flex_shrink_0().text_right().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(e.modified.map(human_time).unwrap_or_default()))
            .on_click(cx.listener(move |ws, ev: &ClickEvent, w, cx| ws.click_entry(id, i, ev, w, cx)))
            .on_mouse_down(MouseButton::Right, { let path = e.path.clone(); cx.listener(move |ws, _, _, cx| ws.select_for_menu(id, &path, cx)) })
            .context_menu({
                let (this, entry) = (cx.entity().downgrade(), e.clone());
                move |menu, _, _| {
                    let item = |label: &str, icon: IconName| PopupMenuItem::new(label.to_string()).icon(Icon::new(icon));
                    let (t1, t2, t3, t4, t5, t6) = (this.clone(), this.clone(), this.clone(), this.clone(), this.clone(), this.clone());
                    let (e1, e2, e3) = (entry.clone(), entry.clone(), entry.clone());
                    menu.item(item(if entry.is_dir { "Open folder" } else { "Open" }, if entry.is_dir { IconName::FolderOpen } else { IconName::FilePen })
                            .on_click(move |_, w, cx| { let e = e1.clone(); let _ = t1.update(cx, |ws, cx| if e.is_dir { ws.navigate(id, e.path, cx) } else { ws.open_remote_file(id, e, w, cx) }); }))
                        .item(item("Download", IconName::Download).disabled(entry.is_dir)
                            .on_click(move |_, w, cx| { let _ = t2.update(cx, |ws, cx| ws.start_download(id, w, cx)); }))
                        .item(item("Copy path", IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(e2.path.clone()))))
                        .item(item("Open terminal here", IconName::SquareTerminal).on_click({ let (t, e) = (this.clone(), entry.clone()); move |_, w, cx| { let e = e.clone(); let _ = t.update(cx, |ws, cx| { if let Some(conn) = ws.remote(id).map(|r| r.conn.clone()) { let dir = if e.is_dir { e.path.clone() } else { crate::remote::parent(&e.path) }; ws.open_ssh(&conn, Some(dir), w, cx); } }); } }))
                        .item(item("Go to folder…", IconName::CornerDownRight).on_click({ let t = this.clone(); move |_, w, cx| { let _ = t.update(cx, |ws, cx| ws.go_to_folder(id, w, cx)); } }))
                        .separator()
                        .item(item("Rename…", IconName::Pencil).on_click(move |_, w, cx| { let e = e3.clone(); let _ = t3.update(cx, |ws, cx| ws.rename_remote(id, e, w, cx)); }))
                        .item(item("New folder…", IconName::FolderPlus).on_click(move |_, w, cx| { let _ = t4.update(cx, |ws, cx| ws.new_remote_folder(id, w, cx)); }))
                        .separator()
                        .item(item("Delete…", IconName::Trash).on_click(move |_, w, cx| { let _ = t5.update(cx, |ws, cx| { let sel = ws.selected_entries(id); ws.delete_remote(id, sel, w, cx) }); }))
                        .item(item("Refresh", IconName::RefreshCw).on_click(move |_, _, cx| { let _ = t6.update(cx, |ws, cx| if let Some(c) = ws.remote(id).map(|t| t.cwd.clone()) { ws.navigate(id, c, cx) }); }))
                }
            });
    // A pixel above and below the shade, so neighbouring selected and hovered rows stay apart.
    div().w_full().flex_shrink_0().h(px(28.)).py(px(1.)).child(row)
    }

    fn render_right(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.right_ui();
        // Tabs with one highlight that slides to the chosen tab, stretching a little on the way.
        let tabs = self.right_tabs();
        let tab = self.shown_right_tab();
        let idx = |t: RightTab| tabs.iter().position(|x| *x == t).unwrap_or(0);
        let b = *self.seg_bounds.borrow();
        let rel = |i: usize| (b[i].0 - b[4].0, b[i].1);
        let (last, mut slide) = self.seg_slide.get();
        let (tx, tw) = rel(idx(tab));
        if last != tab && b[idx(last)].1 > 0. {
            let (fx, fw) = rel(idx(last));
            slide = Some((std::time::Instant::now(), fx, fw));
        }
        let (x, w) = match slide {
            Some((at, fx, fw)) => {
                let t = (at.elapsed().as_secs_f32() / 0.36).min(1.);
                if t >= 1. { slide = None; (tx, tw) } else {
                    { let me = cx.entity().downgrade(); cx.defer(move |cx| { let _ = me.update(cx, |_, cx| cx.notify()); }); }
                    let (c1, c3) = (1.15f32, 2.15f32);
                    let e = 1. + c3 * (t - 1.).powi(3) + c1 * (t - 1.).powi(2);
                    let stretch = (std::f32::consts::PI * t).sin() * (tx - fx).abs() * 0.22;
                    (fx + (tx - fx) * e - stretch / 2., fw + (tw - fw) * e + stretch)
                }
            }
            None => (tx, tw),
        };
        self.seg_slide.set((tab, slide));
        let measure = |i: usize, bounds: std::rc::Rc<std::cell::RefCell<[(f32, f32); 5]>>| canvas(move |bb, window, _| {
            let v = (f32::from(bb.origin.x), f32::from(bb.size.width));
            let mut cur = bounds.borrow_mut();
            if (cur[i].0 - v.0).abs() > 0.5 || (cur[i].1 - v.1).abs() > 0.5 { cur[i] = v; window.refresh(); }
        }, |_, _, _, _| {}).absolute().top_0().left_0().size_full();
        let shown = tab;
        let seg = |id: &'static str, label: String, tab: RightTab, cx: &mut Context<Self>| {
            let active = shown == tab;
            div().id(id).relative().px_2().h(px(24.)).flex().items_center().rounded(px(6.)).text_size(px(ui - 1.)).cursor_pointer()
                .child(measure(idx(tab), self.seg_bounds.clone()))
                .when(active, |d| d.text_color(p.text))
                .when(!active, |d| d.text_color(p.muted).hover(|d| d.text_color(p.text)))
                // Counts in the label ("Changes 21", "↓3 ↑2") roll in as they change.
                .child(ticker(id, &label)).on_click(cx.listener(move |ws, _, _, cx| ws.set_right_tab(tab, cx)))
        };
        let mut header = h_flex().relative().w_full().min_w_0().flex_shrink_0().justify_center().px_2().h(px(34.)).gap_1()
            .child(measure(4, self.seg_bounds.clone()))
            .when(w > 0., |d| d.child(div().absolute().top(px(5.)).h(px(24.)).left(px(x)).w(px(w)).rounded(px(6.)).bg(p.card).border_1().border_color(p.border).shadow_xs()))
            .child(seg("rt-files", "Files".into(), RightTab::Files, cx))
            .child(seg("rt-changes", format!("Changes {}", self.changes.len()), RightTab::Changes, cx))
            .child(seg("rt-history", {
                // What waits on Git, so it's visible from any tab: ↓ to pull, ↑ to push.
                let (down, up) = (self.incoming.len(), self.unpushed.as_ref().map_or(0, |u| u.len()));
                let mut label = "History".to_string();
                if down > 0 { label.push_str(&format!(" ↓{down}")); }
                if up > 0 { label.push_str(&format!(" ↑{up}")); }
                if self.branch_checks().is_some_and(|c| c.state == crate::github::CheckState::Failing) { label.push_str(" ✕"); }
                label
            }, RightTab::History, cx));
        // Tests joins them when there is something to run or read.
        if tabs.contains(&RightTab::Tests) { header = header.child(seg("rt-tests", self.tests_label(), RightTab::Tests, cx)); }
        let body = match tab {
            RightTab::Files => self.render_files(p, cx).into_any_element(),
            RightTab::Changes => self.render_changes_virtual(p, cx),
            RightTab::History => self.render_history(p, window, cx).into_any_element(),
            RightTab::Tests => self.render_tests(p, window, cx),
        };
        let picked = self.picked.len();
        let target = self.upload_target().and_then(|id| self.remote(id)).map(|t| t.conn.name.clone());
        v_flex().id("right-panel").group("right-panel").size_full().relative().on_scroll_wheel(cx.listener(|ws, _: &ScrollWheelEvent, _, cx| ws.clear_file_hover(cx))).child(swipe_capture(cx.entity().downgrade(), Workspace::swipe_right_panel)).child(header).child({ let (dx, alpha) = self.right_swipe_offset(window); div().id("right-scroll").flex_1().min_h_0().flex().flex_col().when(!self.right_tab_virtual(), |d| d.overflow_y_scroll().overflow_x_hidden()).when(self.right_tab_virtual(), |d| d.overflow_hidden()).child(div().relative().left(px(dx)).opacity(alpha).when(self.right_tab_virtual(), |d| d.size_full().min_h_0().flex().flex_col()).child(body)) })
            // Changes: flat list or folder tree.
            .when(self.right_tab == RightTab::Changes && !self.changes.is_empty(), |d| { let tree = self.state.changes_tree; d.child(h_flex().flex_shrink_0().h(px(26.)).px_1p5().justify_end()
                .child(div().id("changes-view").size(px(20.)).flex().items_center().justify_center().rounded(px(5.)).cursor_pointer()
                    .when(tree, |d| d.bg(p.hover_strong)).hover(|d| d.bg(p.hover_strong))
                    .tip(if tree { "Show as list" } else { "Show as tree" })
                    .child(Icon::new(IconName::ListTree).size(px(12.)).text_color(if tree { p.text } else { p.icon }))
                    .on_click(cx.listener(|ws, _, _, cx| { ws.state.changes_tree = !ws.state.changes_tree; ws.save_state(); cx.notify(); })))) })
            .when(self.right_tab == RightTab::Changes && picked == 0, |d| d.children(self.render_ship_card(p, window, cx)))
            .when(picked > 0 && self.can_upload(), |d| d.child(v_flex().flex_shrink_0().m_1().p_2().gap_2().rounded(px(10.)).bg(p.card).border_1().border_color(p.border)
                .child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child(match &target { Some(n) => format!("{picked} selected → {n}"), None => format!("{picked} selected · open a connection to upload") }))
                .child(h_flex().gap_2()
                    .child(ghost_button("clear-picked", "Clear", p).on_click(cx.listener(|ws, _, _, cx| { ws.picked.clear(); cx.notify(); })))
                    .child(div().flex_1())
                    .child(h_flex().id("upload-picked").h(px(28.)).px_3().gap_1p5().rounded(px(7.)).cursor_pointer()
                        .when(target.is_some(), |d| d.bg(p.text).text_color(p.card)).when(target.is_none(), |d| d.bg(p.hover_strong).text_color(p.faint))
                        .child(Icon::new(IconName::Upload).size(px(13.))).child(div().text_size(px(ui - 1.)).child("Upload"))
                        .on_click(cx.listener(|ws, _, w, cx| { let files: Vec<PathBuf> = ws.picked.iter().cloned().collect(); ws.start_upload(files, w, cx); }))))))
    }

    /// The project's files as a tree, with the files opened last above it and a search over every file of the
    /// project. Virtual, like Changes: only the rows on screen are built, so a project with many folders open
    /// costs the same per frame as a small one.
    fn render_files(&self, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let Some(root) = self.current().map(|p| p.root.clone()) else { return v_flex().into_any_element() };
        let ui = self.right_ui();
        let small = (ui - 2.).max(10.);
        let mut body = v_flex().size_full().min_h_0();
        let search_btn = |id: &'static str, icon: IconName, tip: &'static str| div().id(id).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press)).tip(tip)
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon));
        let query = self.files_search.as_ref().map(|i| i.read(cx).value().trim().to_string()).unwrap_or_default();
        let recent = self.recent_files();
        let folded = self.state.recent_folded;
        // The top row: the search box while searching; otherwise the Recent section's header with the search
        // button at the end.
        body = body.child(match &self.files_search {
            Some(input) => h_flex().flex_shrink_0().h(px(30.)).mx_1p5().mt_1().mb_0p5().px_2().gap_1p5().rounded(px(6.)).border_1().border_color(p.border).bg(p.card)
                .child(Icon::new(IconName::Search).size(px(13.)).text_color(p.icon))
                .child(div().flex_1().min_w_0().child(gpui_component::input::Input::new(input).appearance(false).small()))
                .child(search_btn("files-search-close", IconName::X, "Close search").on_click(cx.listener(|ws, _, _, cx| { ws.files_search = None; cx.notify(); })))
                .into_any_element(),
            None => h_flex().flex_shrink_0().h(px(28.)).pl_1p5().pr_1p5().pt_0p5().items_center()
                .child(h_flex().id("files-recent").h(px(22.)).px_1p5().gap_1().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .text_size(px(small)).text_color(p.faint)
                    .child(Icon::new(if folded || recent.is_empty() { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(11.)))
                    .child(if recent.is_empty() { "No recent files".to_string() } else { format!("Recent {}", recent.len()) })
                    .when(!recent.is_empty(), |d| d.tip(if folded { "Show the files opened last" } else { "Hide the files opened last" })
                        .on_click(cx.listener(|ws, _, _, cx| { ws.state.recent_folded = !ws.state.recent_folded; ws.save_state(); cx.notify(); }))))
                .child(div().flex_1())
                .child(tip_button("files-new-file", IconName::FilePlus, "New file", p, cx.listener(|ws, _, w, cx| { let dir = ws.files_new_dir(); ws.new_local(dir, false, w, cx) })))
                .child(tip_button("files-new-folder", IconName::FolderPlus, "New folder", p, cx.listener(|ws, _, w, cx| { let dir = ws.files_new_dir(); ws.new_local(dir, true, w, cx) })))
                .when(!self.tree_open.is_empty(), |d| d.child(tip_button("files-collapse", IconName::ChevronsDownUp, "Collapse all folders", p, cx.listener(|ws, _, _, cx| ws.collapse_tree(cx)))))
                .child(search_btn("files-search", IconName::Search, "Search files (name or folder)").on_click(cx.listener(|ws, _, w, cx| ws.open_files_search(w, cx))))
                .into_any_element(),
        });
        let uploadable = self.can_upload();
        if !query.is_empty() {
            let hits = self.files_search_hits(&query);
            if hits.is_empty() {
                let note = if self.files_indexing { "Reading the project's files…" } else { "No matching files" };
                return body.child(div().px_3().py_2().text_size(px(small)).text_color(p.faint).child(note)).into_any_element();
            }
            let hits = std::rc::Rc::new(hits);
            return body.child(uniform_list("file-search-rows", hits.len(), cx.processor(move |ws: &mut Workspace, range: std::ops::Range<usize>, _, cx| {
                let p = Palette::new(cx.theme());
                range.filter_map(|i| hits.get(i).map(|path| ws.file_row(&entry_of(path), 0, uploadable, Some(&root), "s", &p, cx))).collect::<Vec<_>>()
            })).flex_1().min_h_0().px_1p5().pb_2()).into_any_element();
        }
        if self.tree_loading.contains(&root) {
            body = body.child(h_flex().flex_shrink_0().px_3p5().h(px(metrics::row_height())).gap_2()
                .child(icons::spinner(13., p.icon))
                .child(div().text_size(px(metrics::small())).text_color(p.muted).child("Loading files…")));
        }
        // Recent files first (their folder after the name), a thin rule, then the tree.
        let mut rows: Vec<FileRow> = vec![];
        if !folded { rows.extend(recent.iter().map(|p| FileRow::Recent(p.clone()))); }
        if !rows.is_empty() { rows.push(FileRow::Rule); }
        let mut tree = vec![];
        self.collect_tree(&root, 0, &mut tree);
        rows.extend(tree.into_iter().map(|(e, d)| FileRow::Entry(e, d)));
        // A file asked for (Go to File): its row scrolls into view once the folders above it are read.
        let target = self.files_reveal.borrow().clone();
        if let Some((target, found)) = target {
            if let Some(i) = rows.iter().position(|r| matches!(r, FileRow::Entry(e, _) if e.path == target)) {
                let found = found.unwrap_or_else(std::time::Instant::now);
                if found.elapsed() < std::time::Duration::from_millis(400) {
                    self.files_scroll.scroll_to_item_strict(i, ScrollStrategy::Center);
                    *self.files_reveal.borrow_mut() = Some((target, Some(found)));
                } else {
                    *self.files_reveal.borrow_mut() = None;
                }
            }
        }
        let rows = std::rc::Rc::new(rows);
        let list = uniform_list("file-rows", rows.len(), cx.processor({ let rows = rows.clone(); let root = root.clone(); move |ws: &mut Workspace, range: std::ops::Range<usize>, _, cx| {
            let p = Palette::new(cx.theme());
            range.filter_map(|i| rows.get(i).map(|row| match row {
                FileRow::Entry(entry, depth) => ws.file_row(entry, *depth, uploadable, None, "f", &p, cx),
                FileRow::Recent(path) => ws.file_row(&entry_of(path), 0, uploadable, Some(&root), "r", &p, cx),
                FileRow::Rule => div().h(px(metrics::row_height())).flex().items_center().px_2().child(div().w_full().h(px(1.)).bg(p.border)).into_any_element(),
            })).collect::<Vec<_>>()
        } })).track_scroll(&self.files_scroll).size_full().px_1p5().pb_2();
        // Files dragged over the tree (from its own rows or from Finder) drop into the folder under the pointer, or
        // into the project's folder over empty space. Drag moves arrive wherever the pointer is, and a drag from
        // another app never "hovers" anything, so the list works out the row itself and takes the release itself
        // (the same way the server's list takes dropped files).
        let (row_h, scroll) = (metrics::row_height(), self.files_scroll.clone());
        let on_own = { let (rows, root, scroll) = (rows.clone(), root.clone(), scroll.clone()); cx.listener(move |ws, ev: &DragMoveEvent<terminal::FileDrag>, _, cx| {
            let d = ev.drag(cx);
            if !d.tree { ws.files_drag_end(cx); return; }
            let paths = if ws.files_drag.paths == d.paths { vec![] } else { d.paths.clone() };
            let y = scroll.0.borrow().base_handle.offset().y;
            match files_drop_target(&rows, &root, row_h, y, ev.bounds, ev.event.position) { (Some(dir), edge) => ws.files_drag_over(dir, paths, false, ev.event.modifiers.alt, edge, cx), (None, _) => ws.files_drag_end(cx) }
        }) };
        let on_outside = { let (rows, root, scroll) = (rows.clone(), root.clone(), scroll.clone()); cx.listener(move |ws, ev: &DragMoveEvent<ExternalPaths>, _, cx| {
            let d = ev.drag(cx);
            let paths = if ws.files_drag.paths.as_slice() == d.paths() { vec![] } else { d.paths().to_vec() };
            let y = scroll.0.borrow().base_handle.offset().y;
            match files_drop_target(&rows, &root, row_h, y, ev.bounds, ev.event.position) { (Some(dir), edge) => ws.files_drag_over(dir, paths, true, false, edge, cx), (None, _) => ws.files_drag_end(cx) }
        }) };
        let this = cx.entity().downgrade();
        let into_root = cx.has_active_drag() && self.files_drag.dir.as_deref() == Some(root.as_path());
        body.child(div().id("files-list").relative().flex_1().min_h_0()
            .when(into_root, |d| d.bg(p.accent.opacity(0.10)))
            .on_drag_move(on_own)
            .on_drag_move(on_outside)
            .child(canvas(|_, _, _| {}, move |bounds, _, window, _| {
                let this = this.clone();
                window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
                    if phase != DispatchPhase::Capture { return; }
                    let inside = bounds.contains(&ev.position);
                    let _ = this.update(cx, |ws, cx| {
                        if ws.files_drag.dir.is_none() { return; }
                        // Let go elsewhere, or nothing is being dragged any more: what was noted is forgotten.
                        if !inside || !cx.has_active_drag() { ws.files_drag_end(cx); return; }
                        cx.stop_active_drag(window);
                        cx.stop_propagation();
                        ws.files_drop(cx);
                    });
                });
            }).absolute().top_0().left_0().size_full())
            .child(list)).into_any_element()
    }

    /// One row of the Files tree: a folder opens and closes on click, a file opens and shows its card on hover.
    /// With `under`, the file's folder relative to it follows the name in a fainter tone (Recent and search
    /// rows, which stand outside the tree). `kind` keeps the ids of the same file apart across the sections.
    fn file_row(&self, entry: &LocalEntry, depth: usize, uploadable: bool, under: Option<&Path>, kind: &'static str, p: &Palette, cx: &mut Context<Self>) -> AnyElement {
        let ui = self.right_ui();
            let open = self.tree_open.contains(&entry.path);
            let picked = self.picked.contains(&entry.path);
            let chosen = self.files_selected.as_ref() == Some(&entry.path) && kind == "f";
            let (path, pick_path) = (entry.path.clone(), entry.path.clone());
            let is_dir = entry.is_dir;
            let (hover_key, hover_target) = (format!("{kind}|{}", entry.path.display()), preview::Target::File(entry.path.clone()));
            // Dragging a picked row takes every picked one along.
            let drag = {
                let paths = if picked { let mut v: Vec<PathBuf> = self.picked.iter().cloned().collect(); v.sort(); v } else { vec![entry.path.clone()] };
                let label: SharedString = if paths.len() > 1 { format!("{} items", paths.len()).into() } else { entry.name.clone().into() };
                terminal::FileDrag { paths, label, tree: true }
            };
            // A folder a drag would drop into shows it.
            let drop_here = is_dir && kind == "f" && cx.has_active_drag() && self.files_drag.dir.as_deref() == Some(entry.path.as_path());
            let drop_copy = drop_here && self.files_drag.copy;
            let folder = under.and_then(|u| entry.path.parent().and_then(|d| d.strip_prefix(u).ok())).map(|d| d.display().to_string()).filter(|d| !d.is_empty());
            // Rows are measured by content in the virtual list: full width, or the hover shade stops at the text.
            let row = h_flex().id(SharedString::from(format!("{kind}-{}", entry.path.display()))).group("file-row").relative().w_full().flex_shrink_0().h(px(metrics::row_height() - 2.)).pl(px(6. + depth as f32 * 14.)).pr_1p5().gap_1p5().rounded(px(6.)).cursor_pointer()
                // Drag a row onto a terminal to type its path there.
                .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
                .when(picked || chosen, |d| d.bg(p.selected)).when(!picked && !chosen, |d| d.hover(|d| d.bg(p.row_hover)))
                .when(drop_here, |d| d.bg(p.accent.opacity(0.22)))
                .child(div().w(px(12.)).flex_shrink_0().when(is_dir, |d| d.child(if self.tree_loading.contains(&entry.path) { icons::spinner(12., p.faint).into_any_element() } else { Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(12.)).text_color(p.faint).into_any_element() })))
                .child(icons::file_icon_el(&entry.name, is_dir, open, 15., p.icon))
                .child(h_flex().flex_1().min_w_0().gap_1p5().items_baseline()
                    .child(div().flex_shrink_0().max_w_full().text_size(px(ui)).text_color(p.text).truncate().child(entry.name.clone()))
                    .when_some(folder, |d, f| d.child(div().flex_1().min_w_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).truncate().child(f))))
                .when(uploadable, |d| d.child(checkbox(SharedString::from(format!("pick-{kind}-{}", entry.path.display())), picked, p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.toggle_pick(pick_path.clone(), cx); }))))
                // ⌥ while dragging copies instead of moving; the folder says so.
                .when(drop_copy, |d| d.child(div().absolute().right(px(8.)).text_size(px(10.)).text_color(p.accent).child("Copy")))
                .on_click(cx.listener(move |ws, _, w, cx| { ws.files_selected = Some(path.clone()); if is_dir { ws.toggle_dir(path.clone(), cx) } else { ws.open_local_file(path.clone(), w, cx) } }));
            // Folders open and close on click; files also show their card on hover. Wired before the context
            // menu, which wraps the row in a type without hover listeners.
            let row = if is_dir { row } else { self.hover_wire(row, hover_key, hover_target, cx) };
            let row = row.context_menu({
                let (this, entry, root) = (cx.entity().downgrade(), entry.clone(), self.current().map(|p| p.root.clone()).unwrap_or_default());
                move |menu, _, cx| file_ops::row_menu(menu, &this, &entry, uploadable, &root, cx)
            });
        // A pixel above and below the shade: a selected row and the hovered one next to it read as two.
        div().w_full().flex_shrink_0().h(px(metrics::row_height())).py(px(1.)).child(row).into_any_element()
    }

    pub(super) fn collect_tree(&self, dir: &Path, depth: usize, out: &mut Vec<(LocalEntry, usize)>) {
        for e in self.tree.get(dir).into_iter().flatten() {
            out.push((e.clone(), depth));
            if e.is_dir && self.tree_open.contains(&e.path) { self.collect_tree(&e.path, depth + 1, out); }
        }
    }

    fn render_history(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.right_ui();
        let small = (ui - 2.).max(10.);
        let root = self.current().map(|p| p.root.clone()).unwrap_or_default();
        let mut list = v_flex().w_full().px_1p5().gap(px(2.));
        let status = self.git_status.as_ref();
        let upstream = status.and_then(|s| s.upstream.clone());
        let busy = self.git_busy;
        let is_unpushed = |h: &str| self.unpushed.as_ref().is_some_and(|u| u.contains(h));

        // Why there's no pushed / not pushed distinction, when there isn't.
        // One short line; the explanation on hover.
        let note = match status {
            Some(s) if !s.has_remote => Some(("No remote · commits stay here", "This project isn't connected to a remote like GitHub, so commits stay on this computer.")),
            Some(s) if upstream.is_none() && s.branch.is_some() && !self.commits.is_empty() => Some(("Branch not on the remote yet", "This branch isn't on the remote yet. Push it to share its commits.")),
            _ => None,
        };
        if let Some((short, long)) = note { list = list.child(div().id("history-note").px_2().pt_1().pb_1().text_size(px(small)).text_color(p.faint).truncate().tip(long).child(short)); }
        if self.commits.is_empty() && self.incoming.is_empty() { return list.child(div().p_3().text_size(px(ui)).text_color(p.faint).child("No Git history")); }
        // GitHub: the branch's checks and the pull requests that concern you.
        if let Some(gh) = self.render_github_history(p, cx) { list = list.child(gh); }

        // Today / Week / All narrows the history already on the remote. What still has to be pulled or pushed
        // always shows: it's what needs doing.
        // The range picker centred, a search button at the end; searching puts a box in the same row and
        // looks through every loaded commit (subject, author, hash), whatever the range.
        let query = self.history_search.as_ref().map(|i| i.read(cx).value().trim().to_lowercase()).unwrap_or_default();
        let searching = !query.is_empty();
        let range = if searching { 2 } else { self.history_range.min(2) };
        let search_btn = |id: &'static str, icon: IconName, tip: &'static str| div().id(id).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover)).tip(tip)
            .child(Icon::new(icon).size(px(13.)).text_color(p.icon));
        list = list.child(match &self.history_search {
            // Edge to edge with the rows below and the same rounding, so it reads as one of them.
            Some(input) => h_flex().h(px(30.)).mt_1().px_2().gap_1p5().rounded(px(6.)).border_1().border_color(p.border).bg(p.card)
                .child(Icon::new(IconName::Search).size(px(13.)).text_color(p.icon))
                .child(div().flex_1().min_w_0().child(gpui_component::input::Input::new(input).appearance(false).small()))
                .child(search_btn("history-search-close", IconName::X, "Close search").on_click(cx.listener(|ws, _, _, cx| { ws.history_search = None; cx.notify(); })))
                .into_any_element(),
            None => {
                let this_range = cx.entity().downgrade();
                h_flex().relative().px_1().pt_1().pb_0p5().justify_center()
                    .child(metrics::segmented("history-range", &["Today", "Week", "All"], range, small, p, window, cx,
                        move |i, _, cx| { let _ = this_range.update(cx, |ws, cx| { ws.history_range = i; cx.notify(); }); }))
                    .child(div().absolute().left(px(4.)).top(px(6.)).child(search_btn("history-all", IconName::GitFork, if self.state.history_all { "Showing all branches · show this branch only" } else { "Show all branches" })
                        .when(self.state.history_all, |d| d.bg(p.hover_strong))
                        .on_click(cx.listener(|ws, _, _, cx| ws.toggle_history_all(cx)))))
                    .child(h_flex().absolute().right(px(4.)).top(px(6.)).gap_0p5()
                        .child(search_btn("history-graph", IconName::Maximize2, "Open the Commit Graph").on_click(cx.listener({ let root = root.clone(); move |ws, _, _, cx| ws.open_graph(root.clone(), cx) })))
                        .child(search_btn("history-search", IconName::Search, "Search commits")
                            .on_click(cx.listener(|ws, _, w, cx| ws.open_history_search(w, cx)))))
                    .into_any_element()
            }
        });
        // The graph runs through incoming, not pushed and pushed commits in the order they show (each list is
        // children before parents, and each group sits above the one it comes from). Not while searching: the
        // matches aren't a continuous history.
        let waiting_all: Vec<&Commit> = self.commits.iter().filter(|c| is_unpushed(&c.hash)).collect();
        let pushed_all: Vec<&Commit> = self.commits.iter().filter(|c| !is_unpushed(&c.hash)).collect();
        let (graph_rows, lanes) = if searching { (vec![], 0) } else {
            super::graph::layout(self.incoming.iter().chain(waiting_all.iter().copied()).chain(pushed_all.iter().copied()).map(|c| (c.hash.as_str(), c.parents.as_slice())))
        };
        let graph: HashMap<&str, &super::graph::Row> = if searching { HashMap::new() } else {
            self.incoming.iter().chain(waiting_all.iter().copied()).chain(pushed_all.iter().copied()).map(|c| c.hash.as_str()).zip(graph_rows.iter()).collect()
        };
        let dark = p.dark;
        // Straight lines carried past something that isn't a commit (a header, an open commit's files).
        let carry = |el: AnyElement, below: &[(usize, usize)]| -> AnyElement {
            if lanes == 0 || below.is_empty() { return el; }
            h_flex().w_full().min_w_0().items_stretch().pl(px(2.)).child(super::graph::gutter(below, lanes, dark)).child(div().flex_1().min_w_0().child(el)).into_any_element()
        };
        let today = crate::git::local_day(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0));
        let matches = |c: &Commit| !searching || c.subject.to_lowercase().contains(&query) || c.author.to_lowercase().contains(&query) || c.hash.starts_with(&query);
        let in_range = |c: &Commit| matches(c) && match range { 0 => crate::git::local_day(c.time) == today, 1 => crate::git::local_day(c.time) > today - 7, _ => true };

        let header = |id: &'static str, icon: IconName, color: Hsla, label: String, action: Option<(&'static str, crate::git::RemoteAction, &'static str)>, cx: &mut Context<Self>| {
            let root = root.clone();
            h_flex().w_full().min_w_0().px_2().pt_2().pb_1().gap_1p5().text_size(px(small))
                .child(Icon::new(icon).size(px(12.)).text_color(color))
                .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(color).child(label))
                .when_some(action, |d, (button, act, done)| d.child(if busy { icons::spinner(12., p.muted).into_any_element() } else {
                    small_button(id, button, p).on_click(cx.listener(move |ws, _, _, cx| ws.run_git(root.clone(), move |r| crate::git::remote_action(r, act).map(|_| done.into()), cx))).into_any_element()
                }))
        };
        // Unpushed: a filled dot in the ship colour. New on the remote (not pulled): a hollow ring, faded text.
        // On the remote: no mark.
        let row = |c: &Commit, mark: Mark, cx: &mut Context<Self>| {
            let faded = mark == Mark::Incoming;
            let open = self.commit_open.as_ref() == Some(&c.hash);
            let hash = c.hash.clone();
            let node = graph.get(c.hash.as_str()).copied();
            let lane_color = node.map_or(p.muted, |n| super::graph::color(n.color, dark));
            // Branches and tags here, as small pills before the subject, tinted with its lane.
            let pills = h_flex().flex_shrink_0().gap_1().children(c.refs.iter().take(3).map(|r| {
                let (icon, name) = match r.strip_prefix("tag: ") { Some(t) => (IconName::Tag, t.to_string()), None => (IconName::GitBranch, r.clone()) };
                h_flex().flex_shrink_0().max_w(px(140.)).h(px(17.)).px_1().gap(px(3.)).rounded(px(4.)).bg(lane_color.opacity(0.14)).text_size(px((small - 0.5).max(9.5))).text_color(p.text)
                    .child(Icon::new(icon).size(px(10.)).text_color(lane_color)).child(div().min_w_0().truncate().child(name))
            }));
            let has_pills = !c.refs.is_empty();
            let body = v_flex().flex_1().min_w_0().py_1p5().gap_0p5()
                .when(!open, |d| d.child(h_flex().min_w_0().gap_1p5().when(has_pills, |d| d.child(pills)).child(div().flex_1().min_w_0().text_size(px(ui)).text_color(if faded { p.muted } else { p.text }).truncate().child(c.subject.clone()))))
                .when(open, |d| d.child(div().text_size(px(ui)).line_height(px(ui + 5.)).text_color(p.text).whitespace_normal().child(if self.commit_message.is_empty() { c.subject.clone() } else { self.commit_message.clone() })))
                .child(h_flex().gap_2().items_center().text_size(px(small)).text_color(p.faint)
                    .when(mark == Mark::Unpushed, |d| d.child(div().flex_shrink_0().size(px(6.)).rounded_full().bg(p.ship_text)))
                    .when(mark == Mark::Incoming && node.is_none(), |d| d.child(div().flex_shrink_0().size(px(7.)).rounded_full().border_1().border_color(p.accent)))
                    .child(c.short.clone()).child(c.author.clone()).child(c.when.clone()));
            // The node sits level with the subject's first line.
            let node_y = 6. + (ui + 5.) / 2.;
            h_flex().id(SharedString::from(format!("commit-{}", c.hash))).flex_shrink_0().items_stretch().pr_2().rounded(px(6.)).cursor_pointer().when(open, |d| d.bg(p.hover)).hover(|d| d.bg(p.hover))
                .map(|d| match node {
                    Some(n) => d.pl(px(2.)).gap_1().child(super::graph::cell(n, lanes, node_y, faded, dark, p.window_solid)),
                    None => d.pl_2(),
                })
                .child(body)
                .on_click(cx.listener(move |ws, _, _, cx| ws.toggle_commit(hash.clone(), cx)))
                .context_menu(self.commit_menu(c, mark, cx))
        };
        let files = |list: Div, c: &Commit, cx: &mut Context<Self>| {
            if self.commit_open.as_ref() != Some(&c.hash) { return list; }
            let paths: Vec<PathBuf> = self.commit_files.iter().filter(|f| f.status != 'D').map(|f| root.join(&f.path)).collect();
            let below: Vec<(usize, usize)> = graph.get(c.hash.as_str()).map(|n| n.below.clone()).unwrap_or_default();
            let mut block = v_flex().w_full().min_w_0().gap(px(2.));
            if self.can_upload() { block = block.child(h_flex().w_full().min_w_0().pl_3().pr_2().py_0p5().gap_2().items_start().text_size(px(small)).text_color(p.faint)
                .child(div().flex_1().min_w_0().line_height(px(ui + 2.)).child("Uploads send the files on disk now, not this commit's versions."))
                .child(div().flex_shrink_0().opacity(0.).group_hover("right-panel", |s| s.opacity(1.)).child(small_button("pick-commit", "Select all", p).on_click(cx.listener(move |ws, _, _, cx| { ws.picked.extend(paths.iter().filter(|p| p.exists()).cloned()); cx.notify(); }))))); }
            let opening = self.opening_in_changes(Some(&c.hash));
            for f in &self.commit_files { let spin = opening.as_deref() == Some(f.path.as_str()); block = block.child(div().pl_2().child(self.departing_row(&root.join(&f.path), change_row(f, &root, &self.picked, self.can_upload(), &c.short, ui, &Guides::default(), 0, None, spin, p, cx).into_any_element()))); }
            list.child(carry(block.into_any_element(), &below))
        };

        let remote = upstream.clone().unwrap_or_default();
        let mut grouped = false;
        // The lanes running below the last commit shown, carried through the headers that follow it.
        let below_of = |c: &Commit| graph.get(c.hash.as_str()).map(|n| n.below.clone()).unwrap_or_default();
        let mut last_below: Vec<(usize, usize)> = vec![];
        if !self.incoming.is_empty() {
            let n = self.incoming.len();
            let pull = status.is_some_and(|s| s.clean()).then_some(("Pull", crate::git::RemoteAction::Pull, "Pull complete"));
            list = list.child(header("history-pull", IconName::ArrowDown, p.text, format!("{n} new on {remote}"), pull, cx));
            if pull.is_none() { list = list.child(div().px_2().pb_1().text_size(px(small)).text_color(p.faint).child("Commit or set aside your changes to pull these.")); }
            for c in self.incoming.iter().filter(|c| matches(c)) { list = list.child(row(c, Mark::Incoming, cx)); list = files(list, c, cx); last_below = below_of(c); }
            grouped = true;
        }
        let waiting: Vec<&Commit> = self.commits.iter().filter(|c| is_unpushed(&c.hash) && matches(c)).collect();
        if !waiting.is_empty() {
            let n = waiting.len();
            // Push only once the new commits on the remote are pulled; until then the remote would refuse it.
            let push = self.incoming.is_empty().then_some(("Push", crate::git::RemoteAction::Push, "Push complete"));
            list = list.child(carry(header("history-push", IconName::ArrowUp, p.ship_text, format!("{n} not pushed yet"), push, cx).into_any_element(), &last_below));
            for c in waiting { list = list.child(row(c, Mark::Unpushed, cx)); list = files(list, c, cx); last_below = below_of(c); }
            grouped = true;
        }
        let all_pushed: Vec<&Commit> = self.commits.iter().filter(|c| !is_unpushed(&c.hash)).collect();
        let pushed: Vec<&Commit> = all_pushed.iter().copied().filter(|c| in_range(*c)).collect();
        let hidden = if searching { 0 } else { all_pushed.len() - pushed.len() };
        if grouped && !all_pushed.is_empty() {
            let label = if upstream.is_some() { format!("On {remote}") } else { "Earlier".to_string() };
            list = list.child(carry(h_flex().px_2().pt_2().pb_1().gap_2().text_size(px(small)).text_color(p.faint)
                .child(div().flex_shrink_0().child(label)).child(div().flex_1().h(px(1.)).bg(p.border)).into_any_element(), &last_below));
        }
        if pushed.is_empty() && !all_pushed.is_empty() {
            list = list.child(div().px_2().py_1().text_size(px(small)).text_color(p.faint).child(if searching { "No commits match." } else if range == 0 { "No commits today." } else { "No commits this week." }));
        }
        // 40 commits a page: rows past that are a click away, not a cost on every frame.
        let page = 40 * (self.history_more + 1);
        let more = pushed.len().saturating_sub(page);
        for c in pushed.iter().take(page) { list = list.child(row(c, Mark::None, cx)); list = files(list, c, cx); }
        if more > 0 {
            list = list.child(div().id("history-page-more").mx_1().mt_1().px_1().py_0p5().text_size(px(small)).text_color(p.muted).cursor_pointer().rounded(px(5.)).hover(|d| d.text_color(p.text).bg(p.hover))
                .child(format!("{more} more commit{} · Show more", if more == 1 { "" } else { "s" }))
                .on_click(cx.listener(|ws, _, _, cx| { ws.history_more += 1; cx.notify(); })));
        }
        // What the range leaves out, one click from showing.
        if hidden > 0 {
            // From Today, the week is next when it adds something; otherwise straight to everything.
            let next = if range == 0 && all_pushed.iter().any(|c| { let d = crate::git::local_day(c.time); d != today && d > today - 7 }) { 1 } else { 2 };
            let label = format!("{hidden} earlier · {}", if next == 1 { "Show this week" } else { "Show all" });
            list = list.child(div().id("history-more").mx_1().mt_1().mb_2().px_1().py_0p5().text_size(px(small)).text_color(p.muted).cursor_pointer().rounded(px(5.)).hover(|d| d.text_color(p.text).bg(p.hover))
                .child(label)
                .on_click(cx.listener(move |ws, _, _, cx| { ws.history_range = next; cx.notify(); })));
        }
        list
    }

    /// A History commit's right-click menu: look at it (changes, hash, message, on GitHub), start from it
    /// (branch, tag), undo it (revert; for commits not pushed yet, undo or reset keeping the changes).
    pub(super) fn commit_menu(&self, c: &Commit, mark: Mark, cx: &mut Context<Self>) -> impl Fn(gpui_component::menu::PopupMenu, &mut Window, &mut Context<gpui_component::menu::PopupMenu>) -> gpui_component::menu::PopupMenu + 'static {
        let this = cx.entity().downgrade();
        let root = self.current().map(|p| p.root.clone()).unwrap_or_default();
        let (hash, short, subject) = (c.hash.clone(), c.short.clone(), c.subject.clone());
        let head = c.head;
        let unpushed = mark == Mark::Unpushed;
        let incoming = mark == Mark::Incoming;
        move |menu, _, _| {
            let item = |label: &str, icon: IconName| PopupMenuItem::new(label.to_string()).icon(Icon::new(icon));
            let (t, r, h, sh, su) = (this.clone(), root.clone(), hash.clone(), short.clone(), subject.clone());
            let mut menu = menu
                .item(item("Show changes", IconName::FileDiff).on_click({ let (t, h, sh, su) = (t.clone(), h.clone(), sh.clone(), su.clone()); move |_, _, cx| { let _ = t.update(cx, |ws, cx| ws.open_commit_changes(h.clone(), sh.clone(), su.clone(), None, cx)); } }))
                .item(item("Copy hash", IconName::Copy).on_click({ let h = h.clone(); move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(h.clone())); crate::ui::toast("Hash copied", cx); } }))
                .item(item("Copy message", IconName::Copy).on_click({ let su = su.clone(); move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(su.clone())); crate::ui::toast("Message copied", cx); } }));
            if !unpushed {
                menu = menu.item(item("Open on GitHub", IconName::ExternalLink).on_click({ let (r, h) = (r.clone(), h.clone()); move |_, _, cx| {
                    let (r, h) = (r.clone(), h.clone());
                    cx.spawn(async move |cx| {
                        let url = cx.background_spawn(async move { crate::git::web_url(&r).map(|u| format!("{u}/commit/{h}")) }).await;
                        let _ = cx.update(|cx| match url { Some(u) => cx.open_url(&u), None => crate::ui::toast("This project has no web remote.", cx) });
                    }).detach();
                } }));
            }
            if incoming { return menu; }
            menu = menu.separator()
                .item(item("New branch from here…", IconName::GitBranchPlus).on_click({ let (t, r, h) = (t.clone(), r.clone(), h.clone()); move |_, w, cx| { let (r, h) = (r.clone(), h.clone()); let _ = t.update(cx, |ws, cx| dialogs::prompt(ws, "New branch", format!("Starts at {}.", &h[..h.len().min(7)]), String::new(), "Create", move |ws, name, cx| { let (r, h) = (r.clone(), h.clone()); ws.run_git(r, move |root| crate::git::branch_at(root, &name, &h), cx) }, w, cx)); } }))
                .item(item("Tag…", IconName::Tag).on_click({ let (t, r, h) = (t.clone(), r.clone(), h.clone()); move |_, w, cx| { let (r, h) = (r.clone(), h.clone()); let _ = t.update(cx, |ws, cx| dialogs::prompt(ws, "Tag this commit", "A name such as v1.2.0.".into(), String::new(), "Tag", move |ws, name, cx| { let (r, h) = (r.clone(), h.clone()); ws.run_git(r, move |root| crate::git::tag_at(root, &name, &h), cx) }, w, cx)); } }))
                .separator()
                .item(item("Revert commit…", IconName::RotateCcw).on_click({ let (t, r, h, su) = (t.clone(), r.clone(), h.clone(), su.clone()); move |_, w, cx| { let (r, h) = (r.clone(), h.clone()); let _ = t.update(cx, |ws, cx| dialogs::confirm_here(ws, "Revert this commit?".into(), format!("A new commit undoes \"{su}\". The history stays as it is."), "Revert", move |ws, _, cx| { let (r, h) = (r.clone(), h.clone()); ws.run_git(r, move |root| crate::git::revert_commit(root, &h), cx) }, w, cx)); } }));
            if unpushed && head {
                // Only while this commit is still the branch's last: HEAD is checked again when it runs.
                menu = menu.item(item("Undo commit…", IconName::Undo2).on_click({ let (t, r, h) = (t.clone(), r.clone(), h.clone()); move |_, w, cx| { let (r, h) = (r.clone(), h.clone()); let _ = t.update(cx, |ws, cx| dialogs::confirm_here(ws, "Undo this commit?".into(), "It comes off the branch; its changes stay, staged, so nothing is lost.".into(), "Undo", move |ws, _, cx| { let (r, h) = (r.clone(), h.clone()); ws.run_git(r, move |root| crate::git::reset_soft(root, "HEAD~1", Some(&h)), cx) }, w, cx)); } }));
            } else if unpushed {
                menu = menu.item(item("Reset branch to here…", IconName::RotateCcw).on_click({ let (t, r, h) = (t.clone(), r.clone(), h.clone()); move |_, w, cx| { let (r, h) = (r.clone(), h.clone()); let _ = t.update(cx, |ws, cx| dialogs::confirm_here(ws, "Reset the branch to this commit?".into(), "The commits after it are undone; their changes stay, staged.".into(), "Reset", move |ws, _, cx| { let (r, h) = (r.clone(), h.clone()); ws.run_git(r, move |root| crate::git::reset_soft(root, &h, None), cx) }, w, cx)); } }));
            }
            menu
        }
    }

    /// The next step for a branch whose work is committed and pushed, as the action button walks it: resolve
    /// conflicts, create the pull request, fix CI, fix review comments, update from the base, mark it
    /// ready, investigate what blocks it, merge it, then delete the branch (or the whole worktree) once merged.
    /// Parcel adds deploying between the merge and the cleanup. None while there is something to commit or push
    /// (that comes first) or nothing to do (awaiting review, checks running).
    ///
    /// When the button ships to a server or a deploy instead of Git, Parcel's own flow keeps it (uploading and
    /// deploying what changed): of these steps only resolving, merging and cleaning up take it, as before.
    fn ship_special(&self) -> Option<ShipSpecial> {
        let git_target = self.ship_choice().is_none_or(|c| c.0 == "git");
        let next = self.branch_step(git_target)?;
        let shared = matches!(next, ShipSpecial::Resolve | ShipSpecial::Merge(_) | ShipSpecial::Deploy(..) | ShipSpecial::Delete(..) | ShipSpecial::DeleteWorktree(..));
        (git_target || shared).then_some(next)
    }

    fn branch_step(&self, git_target: bool) -> Option<ShipSpecial> {
        use crate::github::{CheckState, Review};
        let st = self.git_status.as_ref()?;
        if st.conflicts > 0 { return Some(ShipSpecial::Resolve); }
        let branch = st.branch.clone()?;
        let base = self.base_branch()?;
        if branch == base || !self.changes.is_empty() || st.ahead > 0 { return None; }
        let gh = self.github_now();
        // Merged (GitHub says so, or its remote branch was deleted after the merge): deploy it, then clean up.
        if gh.and_then(|g| g.merged_for(&branch)).is_some() || self.branch_track.get(&branch).is_some_and(|t| t.gone) || self.branch_merged {
            if let Some((key, name)) = self.merge_deploy(&branch, !git_target) { return Some(ShipSpecial::Deploy(key, name)); }
            if let Some(w) = self.current().and_then(|pr| pr.worktrees.iter().find(|w| w.path == pr.root && !w.main)) {
                return Some(ShipSpecial::DeleteWorktree(branch, w.path.clone()));
            }
            return Some(ShipSpecial::Delete(branch, base));
        }
        let gh = gh?;
        let Some(pr) = gh.pr_for(&branch) else {
            // Work beyond the base that is pushed (or can be, with the pull request): open one.
            return (st.has_remote && !self.committed.is_empty()).then_some(ShipSpecial::CreatePr);
        };
        let checks = pr.checks.as_ref().map(|c| c.state);
        if let Some(c) = pr.checks.as_ref().filter(|c| c.state == CheckState::Failing) { return Some(ShipSpecial::FixCi(c.failed)); }
        if pr.review == Review::ChangesRequested { return Some(ShipSpecial::FixComments(pr.number)); }
        if matches!(pr.merge_state.as_str(), "BEHIND" | "DIRTY") { return Some(ShipSpecial::Update(base)); }
        if pr.draft { return Some(ShipSpecial::Ready(pr.number)); }
        if checks == Some(CheckState::Pending) { return None; }
        if pr.merge_state == "BLOCKED" {
            // Waiting for a review is not something to fix: the line above the button says so.
            return (pr.review != Review::Required).then_some(ShipSpecial::Investigate(pr.number));
        }
        Some(ShipSpecial::Merge(pr.number))
    }

    /// Where merged work goes next when the project ships somewhere besides Git: its first deploy (a target with
    /// a main command), else a tracked server still missing files. Once per merged branch: deploying or
    /// skipping moves on to the cleanup.
    /// With `chosen`, the server or deploy the button ships to comes first.
    fn merge_deploy(&self, branch: &str, chosen: bool) -> Option<(String, String)> {
        let project = self.current()?;
        if self.state.merge_deployed.contains(&merge_key(project, branch)) { return None; }
        let pending = |c: &Connection| self.pending_uploads.get(&crate::ui::upload_key(c, &project.root)).is_some_and(|u| !u.files.is_empty());
        if chosen {
            if let Some((key, name, _)) = self.ship_choice() {
                if key.starts_with("deploy:") { return Some((key, name)); }
                if let Some(c) = key.strip_prefix("conn:").and_then(|id| project.connections.iter().find(|c| c.id == id)) { if pending(c) { return Some((key, name)); } }
            }
        }
        if let Some(t) = self.deploy_targets(&project.root).iter().find(|t| t.commands.iter().any(|c| c.primary)) {
            return Some((format!("deploy:{}", t.id), t.name.clone()));
        }
        project.connections.iter().find(|c| pending(c)).map(|c| (format!("conn:{}", c.id), c.name.clone()))
    }

    /// What a click and a ⌘-click on the ship button do for this step, from its routing (Settings › Actions).
    fn route_tip(&self, special: &Option<ShipSpecial>) -> Option<String> {
        let action = match special {
            Some(ShipSpecial::Resolve) => "resolve_conflicts",
            Some(ShipSpecial::FixCi(_)) => "fix_ci",
            Some(ShipSpecial::FixComments(_)) => "fix_comments",
            Some(ShipSpecial::Investigate(_)) => "fix_merge_blocked",
            Some(ShipSpecial::CreatePr) => "create_pr",
            None if self.git_status.as_ref().is_some_and(|s| s.has_remote) => "commit_push",
            None => "commit",
            _ => return None,
        };
        let r = self.action_route(action);
        let name = |m: &str| crate::store::ROUTE_MODES.iter().find(|(k, _)| *k == m).map(|(_, n)| *n).unwrap_or("");
        let cmd = if cfg!(target_os = "macos") { "⌘-click" } else { "Ctrl-click" };
        Some(format!("Click: {} · {cmd}: {}", name(&r.click), name(&r.cmd_click)))
    }

    /// The ship button names the Git step under way until it finishes (cleared in `run_git`).
    pub(crate) fn git_step(&mut self, label: &'static str) { if !self.git_busy { self.ship_action = Some(label); self.ship_agent = false; } }

    /// The ship button names what an agent was asked to do until its turn ends (cleared in `check_ship`).
    pub(crate) fn agent_step(&mut self, label: &'static str) { self.ship_action = Some(label); self.ship_agent = true; self.ship_agent_at = Some(std::time::Instant::now()); }

    /// How the branch's pull request is merged: the way last chosen here when the repository allows it, else
    /// its default. (method, button label)
    pub(crate) fn merge_way(&self) -> (&'static str, &'static str) {
        self.github_now().map(|g| g.merge_methods.clone()).unwrap_or_default().pick(self.state.merge_method.as_deref())
    }

    /// What shipping means now, with what the button is doing: "Checking" after an agent's turn, the step under
    /// way ("Merging", "Fixing"…), or "No changes" for a moment when a check found nothing to do.
    fn ship_state(&self, cx: &App) -> Option<ShipState> {
        let doing = |summary: String, label: &str, icon: IconName, busy: bool| ShipState { summary, label: label.into(), icon, busy, still: false, git_sync: None, sync_only: None, special: None };
        self.ship_choice()?;
        if self.ship_checking { return Some(doing("Checking what's next".into(), "Checking", IconName::RefreshCw, true)); }
        let state = self.ship_state_now(cx);
        let stale = self.ship_agent && self.ship_agent_at.is_some_and(|t| t.elapsed().as_secs() > 1800);
        if let Some(action) = self.ship_action.filter(|_| !stale) {
            let mut st = state.unwrap_or_else(|| doing(format!("{action}…"), action, IconName::RefreshCw, true));
            st.label = action.into(); st.busy = true; st.git_sync = None;
            return Some(st);
        }
        if state.is_none() && self.ship_quiet.is_some_and(|t| t.elapsed().as_secs_f32() < 3.) {
            return Some(ShipState { still: true, ..doing("Nothing to commit or ship".into(), "No changes", IconName::Check, false) });
        }
        state
    }

    /// What is waiting to ship. None when nothing is.
    fn ship_state_now(&self, cx: &App) -> Option<ShipState> {
        let count = self.changes.len();
        let st = self.git_status.as_ref();
        let (key, name, deploy) = self.ship_choice()?;
        // Conflicts, a pull request to merge or a merged branch take the button whatever the target.
        if let Some(sp) = self.ship_special() {
            let branch = st.and_then(|s| s.branch.clone()).unwrap_or_default();
            let s_ = |n: usize| if n == 1 { "" } else { "s" };
            let (summary, label, icon) = match &sp {
                ShipSpecial::Resolve => { let n = st.map_or(0, |s| s.conflicts); (format!("{n} conflicted file{}", s_(n)), "Resolve".to_string(), IconName::Sparkles) }
                ShipSpecial::CreatePr => { let n = self.committed.len().max(1); (format!("{n} commit{} on {branch}, no pull request", s_(n)), "Create pull request".to_string(), IconName::GitPullRequestCreate) }
                ShipSpecial::FixCi(n) => (format!("{n} check{} failing", s_(*n)), format!("Fix CI ({n} failing)"), IconName::Sparkles),
                ShipSpecial::FixComments(n) => (format!("#{n} · changes requested"), "Fix comments".to_string(), IconName::Sparkles),
                ShipSpecial::Update(base) => (if self.behind_base > 0 { format!("Behind {base}: {}", self.behind_base) } else { format!("Behind {base}") }, "Update branch".to_string(), IconName::ArrowDown),
                ShipSpecial::Ready(n) => (format!("#{n} is a draft"), "Ready for review".to_string(), IconName::GitPullRequest),
                ShipSpecial::Investigate(n) => (format!("#{n} · merging is blocked"), "Investigate merge blocker".to_string(), IconName::Sparkles),
                ShipSpecial::Merge(n) => (format!("#{n} ready to merge"), self.merge_way().1.to_string(), IconName::GitMerge),
                ShipSpecial::Deploy(key, name) if key.starts_with("deploy:") => (format!("{branch} was merged · not deployed yet"), format!("Deploy {name}"), IconName::Rocket),
                ShipSpecial::Deploy(key, name) => {
                    let n = self.current().and_then(|pr| pr.connections.iter().find(|c| Some(c.id.as_str()) == key.strip_prefix("conn:")).and_then(|c| self.pending_uploads.get(&crate::ui::upload_key(c, &pr.root)))).map_or(0, |u| u.files.len());
                    (format!("{branch} was merged · {n} file{} not on {name}", s_(n)), format!("Upload to {name}"), IconName::Upload)
                }
                ShipSpecial::Delete(b, base) => (format!("{b} was merged into {base}"), "Delete branch".to_string(), IconName::Trash),
                ShipSpecial::DeleteWorktree(b, _) => (format!("{b} was merged"), "Delete worktree".to_string(), IconName::Trash),
            };
            return Some(ShipState { summary, label, icon, busy: self.git_busy, still: false, git_sync: None, sync_only: None, special: Some(sp) });
        }
        let is_git = key == "git";
        let plural = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
        let sync = st.filter(|s| s.has_remote && (s.ahead > 0 || s.behind > 0)).map(|s| if s.ahead > 0 && s.behind > 0 {
            (format!("{} unpushed · {} behind", s.ahead, s.behind), "Pull and push", IconName::ArrowUpDown, crate::git::RemoteAction::PullAndPush, "Pulled and pushed")
        } else if s.ahead > 0 {
            (plural(s.ahead, "unpushed commit"), "Push", IconName::ArrowUp, crate::git::RemoteAction::Push, "Push complete")
        } else {
            (plural(s.behind, "incoming commit"), "Pull", IconName::ArrowDown, crate::git::RemoteAction::Pull, "Pull complete")
        });
        if count == 0 && (is_git || !deploy) {
            // Nothing local to send: what Git still has to push or pull, whatever the target.
            let (summary, label, icon, act, done) = sync?;
            return Some(ShipState { summary, label: if self.git_busy { "Syncing…".into() } else { label.into() }, icon, busy: self.git_busy, still: false, git_sync: None, sync_only: Some((act, done)), special: None });
        }
        let busy = if is_git { self.git_busy } else if let Some(id) = key.strip_prefix("conn:") { self.conn_busy(id) } else if let Some(id) = key.strip_prefix("deploy:") {
            self.current().is_some_and(|pr| self.deploy_targets(&pr.root).iter().find(|t| t.id == id)
                .and_then(|t| t.commands.iter().find(|c| c.primary).map(|c| self.running_command(&t.dir, &c.command, cx).is_some())).unwrap_or(false))
        } else { false };
        let files = plural(count, "file");
        let (label, icon) = if is_git {
            (if busy { if st.is_some_and(|s| s.has_remote) { "Committing and pushing".to_string() } else { "Committing".to_string() } } else if st.is_some_and(|s| s.has_remote) { format!("Commit and push {files}") } else { format!("Commit {files}") }, IconName::GitBranch)
        } else if deploy {
            (if busy { "Deploying…".to_string() } else { format!("Deploy {name}") }, IconName::Rocket)
        } else {
            (if busy { "Uploading…".to_string() } else { format!("Upload {files}") }, IconName::Upload)
        };
        let summary = match (count, deploy, is_git) {
            (0, _, _) => format!("Ready to deploy {name}"),
            (_, true, _) => format!("{} · ready for {name}", plural(count, "change")),
            (_, _, true) => format!("{} to commit", plural(count, "change")),
            _ => format!("{} for {name}", plural(count, "change")),
        };
        Some(ShipState { summary, label, icon, busy, still: false, git_sync: if is_git { sync } else { None }, sync_only: None, special: None })
    }

    /// The bottom bar's link to the ship card: where things stand ("3 changes · ready for
    /// Production") and an arrow. It opens Changes in the right panel, where they are shipped: Parcel ships
    /// from beside the files, the bar only says what is waiting.
    fn render_ship_link(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.ui_size();
        let state = self.ship_state(cx)?;
        let here = self.right_tab == RightTab::Changes && !self.state.layout.right_hidden && self.settings_page.is_none();
        // Red while the branch's checks fail on GitHub, whatever is waiting.
        let failing = self.branch_checks().is_some_and(|c| c.state == crate::github::CheckState::Failing);
        let color = if failing { p.danger } else { p.ship_text };
        Some(h_flex().id("ship-link").group("ship-link").flex_shrink_0().h(px(24.)).px_1p5().gap_1p5().rounded(px(6.)).cursor_pointer()
            .text_size(px(ui - 1.)).text_color(color)
            .tip(if here { "Ship from the row under Changes" } else { "Open Changes to ship" })
            .hover(|d| d.bg(p.hover))
            .when(state.busy, |d| d.child(icons::spinner(11., color)))
            .child(if state.busy { shimmer("ship-link", state.summary.clone(), color) } else { swap_in(&format!("ship-link-{}", state.summary), div().child(state.summary)) })
            .child(div().opacity(0.6).group_hover("ship-link", |d| d.opacity(1.)).child(Icon::new(IconName::ArrowRight).size(px(12.))))
            .on_click(cx.listener(|ws, _, _, cx| ws.show_ship_card(cx)))
            .into_any_element())
    }

    /// The right panel's ship card under the Changes list: where the changes go (Git, a server, a deploy)
    /// and one wide action that names what it does. Git's push / pull sits beside a commit as a square button.
    fn render_ship_card(&self, p: &Palette, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let ui = self.right_ui();
        let state = self.ship_state(cx)?;
        let (key, name, deploy) = self.ship_choice()?;
        let is_git = key == "git";
        let kind = if is_git { "Git" } else if deploy { "Deploy" } else { "Server" };
        let root = self.current()?.root.clone();
        let busy = state.busy;
        let still = state.still;
        // A deploy over failing checks still goes, but says so: the button turns red and reads "anyway".
        let failing = self.branch_checks().filter(|c| c.state == crate::github::CheckState::Failing).cloned();
        let risky = deploy && failing.is_some() && !busy;
        let label = if risky { format!("{} anyway", state.label) } else { state.label.clone() };
        // The button's colour says what it does: amber to commit and push (and for
        // review work), red to resolve or fix CI, green to merge, violet to clean up, light for the steps that
        // only open or update something (Create PR, Update, Ready) and while checking; dark to deploy or upload.
        let amber = hsla(40. / 360., 0.58, if p.dark { 0.42 } else { 0.36 }, 1.);
        let light = (p.text, p.card);
        let neutral = self.ship_checking || state.still || matches!(state.special, Some(ShipSpecial::CreatePr | ShipSpecial::Update(_) | ShipSpecial::Ready(_)));
        let (fg, bg) = match &state.special {
            _ if neutral => light,
            Some(ShipSpecial::Resolve | ShipSpecial::FixCi(_)) => (gpui::white(), p.danger),
            Some(ShipSpecial::FixComments(_) | ShipSpecial::Investigate(_)) => (gpui::white(), amber),
            Some(ShipSpecial::Merge(_)) => (gpui::white(), p.success),
            Some(ShipSpecial::Delete(..) | ShipSpecial::DeleteWorktree(..)) => (gpui::white(), hsla(262. / 360., 0.42, if p.dark { 0.58 } else { 0.52 }, 1.)),
            None if risky => (gpui::white(), p.danger),
            None if is_git => (gpui::white(), amber),
            _ => (p.card, p.text.opacity(if p.dark { 0.86 } else { 0.84 })),
        };
        // Steps an agent does: a click prepares the prompt in its tab, ⌘-click sends it in a new one.
        let agent_step = matches!(state.special, Some(ShipSpecial::Resolve | ShipSpecial::FixCi(_) | ShipSpecial::FixComments(_) | ShipSpecial::Investigate(_) | ShipSpecial::CreatePr)) || (is_git && state.special.is_none() && !self.changes.is_empty());
        self.ship_colors.set((fg, bg));
        let hover_t = self.hover_t("ship-go", window);
        let primary = {
            let root = root.clone();
            let sync_only = state.sync_only;
            let special = state.special.clone();
            // Hover: the face brightens a little, easing in and out; the icon stays put.
            let ht = if busy { 0. } else { hover_t };
            h_flex().id("ship-go").flex_1().min_w_0().h_full().px_2p5().gap_1p5().justify_center().text_size(px(ui - 0.5))
                .when(busy || still, |d| d.opacity(0.7))
                .when(!busy && !still, |d| d.cursor_pointer().bg(gpui::white().opacity(0.10 * ht)))
                .on_hover(cx.listener(|ws, h: &bool, _, cx| ws.set_hover("ship-go", *h, cx)))
                .when_some((agent_step && !busy).then(|| self.route_tip(&state.special)).flatten(), |d, t| d.tip(t))
                .child(if busy { icons::spinner(11., fg).into_any_element() } else { Icon::new(state.icon).size(px(12.)).into_any_element() })
                .child(if busy { shimmer("ship-busy", label.clone(), fg) } else { swap_in(&format!("ship-{label}"), div().truncate().child(label)) })
                .when(!busy && !still, |d| d.on_click(cx.listener(move |ws, ev: &ClickEvent, w, cx| { ws.agent_cmd = ev.modifiers().secondary(); match (&special, sync_only) {
                    (Some(ShipSpecial::Resolve), _) => { ws.agent_step("Resolving"); ws.agent_resolve(w, cx) }
                    (Some(ShipSpecial::CreatePr), _) => {
                        // Parcel's pull request dialog, or an agent (Settings › Actions).
                        if ws.action_route("create_pr").mode(ws.agent_cmd) == "dialog" { ws.pr_dialog(w, cx) } else { ws.agent_step("Creating"); ws.agent_create_pr(w, cx) }
                    }
                    (Some(ShipSpecial::FixCi(_)), _) => { ws.agent_step("Fixing"); ws.agent_fix_ci(w, cx) }
                    (Some(ShipSpecial::FixComments(n)), _) => { ws.agent_step("Fixing"); ws.agent_fix_comments(*n, w, cx) }
                    (Some(ShipSpecial::Update(base)), _) => { let (r, b) = (root.clone(), base.clone()); ws.git_step("Updating"); ws.run_git(r, move |root| crate::git::update_branch(root, &b), cx); }
                    (Some(ShipSpecial::Ready(n)), _) => { ws.git_step("Marking ready"); ws.ready_pr(*n, cx) }
                    (Some(ShipSpecial::Investigate(n)), _) => { ws.agent_step("Investigating"); ws.agent_investigate_merge(*n, w, cx) }
                    (Some(ShipSpecial::Merge(n)), _) => { let way = ws.merge_way().0; ws.git_step("Merging"); ws.merge_pr(*n, way, cx); }
                    (Some(ShipSpecial::Deploy(key, _)), _) => ws.deploy_merged(key.clone(), w, cx),
                    (Some(ShipSpecial::DeleteWorktree(_, path)), _) => { if let Some(key) = ws.current().map(|p| p.key.clone()) { ws.delete_worktree(key, path.clone(), w, cx); } }
                    (Some(ShipSpecial::Delete(b, base)), _) => {
                        let (r, b, base) = (root.clone(), b.clone(), base.clone());
                        dialogs::confirm_here(ws, format!("Delete {b}?"), format!("Its pull request is merged. Parcel switches to {base}, brings it up to date and deletes {b} here."), "Delete", move |ws, _, cx| { let (r, b, base) = (r.clone(), b.clone(), base.clone()); ws.git_step("Deleting"); ws.run_git(r, move |root| crate::git::delete_merged_branch(root, &b, &base), cx) }, w, cx);
                    }
                    (None, Some((act, done))) => {
                        ws.git_step(match act { crate::git::RemoteAction::Pull => "Pulling", crate::git::RemoteAction::PullAndPush => "Pulling and pushing", _ => "Pushing" });
                        ws.run_git(root.clone(), move |r| crate::git::remote_action(r, act).map(|_| done.into()), cx)
                    }
                    (None, None) => ws.ship(w, cx),
                } ws.agent_cmd = false; })))
        };
        // The arrow beside the action opens the menu above: other Git actions and where the button ships to.
        let button = h_flex().relative().w_full().h(px(26.)).rounded(px(6.)).overflow_hidden().bg(bg).text_color(fg).when(neutral, |d| d.border_1().border_color(p.border))
            .child({ let cell = self.ship_anchor.clone(); canvas(move |b, _, _| cell.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full() })
            .child(primary)
            .child(div().w(px(1.)).h(px(14.)).bg(fg.opacity(0.25)))
            .child(div().id("ship-more").h_full().px_2().flex().items_center().cursor_pointer().hover(|d| d.bg(gpui::white().opacity(0.08)))
                .tip(format!("More · ships to {}", if is_git { "Git".to_string() } else { format!("{name} ({kind})") }))
                .when(self.ship_menu, |d| d.bg(gpui::white().opacity(0.12)))
                .child(Icon::new(IconName::ChevronUp).size(px(13.)))
                .on_click(cx.listener(|ws, _, _, cx| { ws.ship_menu = !ws.ship_menu; cx.notify(); })));
        // One row: the action and its menu. GitHub's line and a failing-checks warning sit above it only when there's
        // something to say.
        Some(v_flex().flex_shrink_0().px_1p5().pt_0p5().pb_1().gap_1()
            .children(self.render_github_ship_line(p, cx.entity().downgrade()))
            .when_some(failing.filter(|_| risky), |d, c| d.child(div().px_1().text_size(px((ui - 1.5).max(10.))).text_color(p.danger)
                .child(format!("{} on this branch: {}", c.label(), c.name))))
            .child(button)
            .into_any_element())
    }

    fn close_whats_new(&mut self, cx: &mut Context<Self>) {
        self.whats_new_open = false;
        self.cli_news.clear();
        if self.state.whats_new.take().is_some() { self.save_state(); }
        cx.notify();
    }

    /// After an update: what's new in this version of Parcel (its release notes, by kind) and which agents
    /// were updated, from which version to which, with their own release notes a click away.
    fn render_whats_new(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let app = self.state.whats_new.as_ref().filter(|w| w.version == crate::update::VERSION);
        let width = 440.;
        let left = ((self.viewport_w.get() - px(width)) / 2.).max(px(8.));
        let mut col = v_flex().gap_3();
        if let Some(w) = app {
            for (kind, label, icon) in [("new", "New", IconName::Sparkles), ("improved", "Improved", IconName::ArrowUp), ("faster", "Faster", IconName::Zap), ("fixed", "Fixed", IconName::Wrench)] {
                let items: Vec<_> = w.changes.iter().filter(|c| c.kind == kind || (kind == "new" && !["improved", "faster", "fixed"].contains(&c.kind.as_str()))).collect();
                if items.is_empty() { continue; }
                let mut group = v_flex().gap_1().child(h_flex().gap_1p5().text_size(px((ui - 1.5).max(10.))).text_color(p.faint)
                    .child(Icon::new(icon).size(px(12.)).text_color(p.icon)).child(label));
                for c in items {
                    group = group.child(v_flex().pl(px(18.))
                        .child(div().text_size(px(ui)).text_color(p.text).child(c.title.clone()))
                        .when(!c.detail.is_empty(), |d| d.child(div().text_size(px((ui - 1.5).max(10.))).line_height(px(ui + 3.)).text_color(p.muted).child(c.detail.clone()))));
                }
                col = col.child(group);
            }
        }
        if !self.cli_news.is_empty() {
            let mut group = v_flex().gap_1().child(div().text_size(px((ui - 1.5).max(10.))).text_color(p.faint).child("Agents updated"));
            for (i, (key, name, from, to)) in self.cli_news.iter().enumerate() {
                let notes = match key.as_str() {
                    "claude" => Some("https://github.com/anthropics/claude-code/blob/main/CHANGELOG.md"),
                    "codex" => Some("https://github.com/openai/codex/releases"),
                    "opencode" => Some("https://github.com/sst/opencode/releases"),
                    _ => None,
                };
                group = group.child(h_flex().h(px(30.)).gap_2()
                    .child(tool_icon(key, 15., p))
                    .child(div().flex_1().min_w_0().truncate().text_size(px(ui)).text_color(p.text).child(name.clone()))
                    .child(div().text_size(px((ui - 1.).max(10.))).text_color(p.faint).child(format!("{from} → ")))
                    .child(div().text_size(px((ui - 1.).max(10.))).text_color(p.text).child(to.clone()))
                    .when_some(notes, |d, url| d.child(div().id(("news-notes", i)).ml_1().px_1p5().h(px(22.)).flex().items_center().gap_1().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.hover))
                        .text_size(px((ui - 1.5).max(10.))).text_color(p.muted).child("Release notes").child(Icon::new(IconName::ExternalLink).size(px(10.)))
                        .on_click(move |_, _, cx| cx.open_url(url)))));
            }
            col = col.child(group);
        }
        let subtitle = match (app, self.cli_news.len()) {
            (Some(w), 0) => format!("Parcel {}", w.version),
            (Some(w), n) => format!("Parcel {} and {n} agent{}", w.version, if n == 1 { "" } else { "s" }),
            (None, n) => format!("{n} agent{} updated", if n == 1 { "" } else { "s" }),
        };
        popup(p).id("whats-new").w(px(width)).max_w(self.viewport_w.get() - px(16.)).left(left).top(px(TITLE_H + 40.)).max_h((self.viewport_h.get() - px(TITLE_H + 80.)).max(px(200.))).p_4().gap_3()
            .child(v_flex().gap_0p5()
                .child(div().text_size(px(ui + 4.)).font_weight(FontWeight::SEMIBOLD).text_color(p.text).child("What's new"))
                .child(div().text_size(px((ui - 1.).max(10.))).text_color(p.muted).child(subtitle)))
            .child(div().id("whats-new-list").flex_1().min_h_0().overflow_y_scroll().overflow_x_hidden().child(col))
            .child(h_flex().justify_end().child(div().id("whats-new-ok").h(px(28.)).px_3().flex().items_center().rounded(px(7.)).cursor_pointer()
                .bg(p.text).text_color(p.card).text_size(px((ui - 0.5).max(10.))).hover(|d| d.opacity(0.9)).child("Got it")
                .on_click(cx.listener(|ws, _, _, cx| ws.close_whats_new(cx)))))
    }

    /// The in-place confirmation (see `dialogs::confirm_here`): just under the pointer, kept inside the window,
    /// easing in like the other popovers.
    fn render_inline_confirm(&self, p: &Palette, cx: &mut Context<Self>) -> Option<AnyElement> {
        let c = self.inline_confirm.as_ref()?;
        let ui = self.ui_size();
        let width = 280.;
        let left = (c.at.x - px(16.)).min(self.viewport_w.get() - px(width + 8.)).max(px(8.));
        // Under the pointer; above it when there's no room below.
        let below = c.at.y + px(if c.option.is_some() { 170. } else { 140. }) < self.viewport_h.get();
        let t = (c.opened.elapsed().as_secs_f32() / 0.16).min(1.);
        let e = 1. - (1. - t).powi(3);
        let on_ok = c.on_ok.clone();
        let el = popup(p).id("inline-confirm").w(px(width)).left(left).p_3().gap_1p5().opacity(0.3 + 0.7 * e)
            .when(below, |d| d.top(c.at.y + px(8. - 4. * (1. - e))))
            .when(!below, |d| d.bottom(self.viewport_h.get() - c.at.y + px(8. - 4. * (1. - e))))
            .child(div().text_size(px(ui)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(c.title.clone()))
            .when(!c.message.is_empty(), |d| d.child(div().text_size(px((ui - 1.5).max(10.))).line_height(px(ui + 3.)).text_color(p.muted).child(c.message.clone())))
            .when_some(c.option.clone(), |d, (label, cell)| { let on = cell.get();
                d.child(h_flex().id("inline-confirm-option").pt_0p5().gap_2().cursor_pointer()
                    .child(div().size(px(14.)).flex().items_center().justify_center().rounded(px(4.)).border_1().border_color(p.border_strong)
                        .when(on, |d| d.bg(p.accent).border_color(p.accent).child(Icon::new(IconName::Check).size(px(11.)).text_color(gpui::white()))))
                    .child(div().text_size(px((ui - 1.).max(10.))).text_color(p.text).child(label))
                    .on_click(cx.listener(move |_, _, _, cx| { cell.set(!cell.get()); cx.notify(); }))) })
            .child(h_flex().pt_1().justify_end()
                .child(div().id("inline-confirm-ok").h(px(26.)).px_3().flex().items_center().rounded(px(6.)).cursor_pointer()
                    .bg(p.danger).text_color(gpui::white()).text_size(px((ui - 0.5).max(10.))).hover(|d| d.opacity(0.9))
                    .child(c.button)
                    .on_click(cx.listener(move |ws, _, w, cx| { ws.inline_confirm = None; on_ok(ws, w, cx); cx.notify(); }))))
            .child(canvas(|_, _, _| {}, move |_, _, window, _| if t < 1. { window.request_animation_frame(); }).size_0());
        Some(el.into_any_element())
    }

    fn render_ship_menu(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let current = self.ship_choice().map(|c| c.0);
        // Grown out of the ship button: its width and its dark face, just above it. What Git can do now, then
        // where the button ships to.
        let at = self.ship_anchor.get();
        let width = at.size.width.max(px(200.));
        let left = at.left().min(self.viewport_w.get() - width - px(8.)).max(px(8.));
        let bottom = (self.viewport_h.get() - at.top() + px(4.)).max(px(0.));
        let (fg, bg) = self.ship_colors.get();
        let (dim, faint, line, hover) = (fg.opacity(0.75), fg.opacity(0.5), fg.opacity(0.14), fg.opacity(0.10));
        let mut menu = v_flex().id("ship-target-menu").absolute().p(px(3.)).rounded(px(8.)).bg(bg).occlude()
            .shadow(popup_shadow(p))
            .max_h((at.top() - px(TITLE_H + 8.)).max(px(120.))).overflow_y_scroll().bottom(bottom).left(left).w(width);
        let item_id = |id: SharedString, icon: IconName, label: String, hint: String| h_flex().id(id).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(hover))
            .child(div().w(px(14.)))
            .child(Icon::new(icon).size(px(13.)).text_color(dim))
            .child(div().flex_1().text_size(px(ui - 0.5)).text_color(fg).truncate().child(label))
            .child(div().text_size(px((ui - 2.).max(10.))).text_color(faint).child(hint));
        let item = |id: &'static str, icon: IconName, label: String, hint: String| item_id(SharedString::from(id), icon, label, hint);
        if let (Some(st), Some(root)) = (self.git_status.as_ref(), self.current().map(|pr| pr.root.clone())) {
            let n = self.changes.len();
            let files = format!("{n} file{}", if n == 1 { "" } else { "s" });
            let mut any = false;
            if n > 0 && st.has_remote {
                let r = root.clone();
                menu = menu.child(item("ship-commit-push", IconName::ArrowUp, "Commit and push".into(), files.clone()).on_click(cx.listener(move |ws, _, w, cx| { ws.ship_menu = false; ws.git_commit_dialog(r.clone(), true, w, cx); })));
                any = true;
            }
            // A pull request ready to merge: the ways to merge it.
            // The ways the repository allows, the one in use checked; the one chosen is remembered (as GitHub does).
            if let Some(ShipSpecial::Merge(num)) = self.ship_special() {
                let way = self.merge_way().0;
                for (method, label) in self.github_now().map(|g| g.merge_methods.clone()).unwrap_or_default().allowed() {
                    let id = match method { "squash" => "ship-squash", "merge" => "ship-merge", _ => "ship-rebase" };
                    menu = menu.child(item(id, IconName::GitMerge, label.into(), if method == way { "✓".into() } else { format!("#{num}") }).on_click(cx.listener(move |ws, _, _, cx| {
                        ws.ship_menu = false; ws.state.merge_method = Some(method.to_string()); ws.save_state(); ws.merge_pr(num, method, cx);
                    })));
                }
                any = true;
            }
            // Merged: every place the project ships to (deploys, servers missing files), and the way past it.
            let special = self.ship_special();
            if matches!(special, Some(ShipSpecial::Deploy(..) | ShipSpecial::Delete(..) | ShipSpecial::DeleteWorktree(..))) {
                if let Some(pr) = self.current() {
                    for t in self.deploy_targets(&pr.root).iter().filter(|t| t.commands.iter().any(|c| c.primary)) {
                        let key = format!("deploy:{}", t.id);
                        menu = menu.child(item_id(SharedString::from(format!("ship-md-{}", t.id)), IconName::Rocket, format!("Deploy {}", t.name), "merged".into())
                            .on_click(cx.listener(move |ws, _, w, cx| { ws.ship_menu = false; ws.deploy_merged(key.clone(), w, cx); })));
                    }
                    for c in pr.connections.iter() {
                        let n = self.pending_uploads.get(&crate::ui::upload_key(c, &pr.root)).map_or(0, |u| u.files.len());
                        if n == 0 { continue; }
                        let key = format!("conn:{}", c.id);
                        menu = menu.child(item_id(SharedString::from(format!("ship-mu-{}", c.id)), IconName::Upload, format!("Upload to {}", c.name), format!("{n} file{}", if n == 1 { "" } else { "s" }))
                            .on_click(cx.listener(move |ws, _, w, cx| { ws.ship_menu = false; ws.deploy_merged(key.clone(), w, cx); })));
                    }
                }
                if matches!(special, Some(ShipSpecial::Deploy(..))) {
                    menu = menu.child(item("ship-skip-deploy", IconName::Trash, "Skip deploying, clean up".into(), String::new()).on_click(cx.listener(|ws, _, _, cx| { ws.ship_menu = false; ws.skip_merge_deploy(cx); })));
                }
                any = true;
            }
            if let Some(pr) = self.branch_pr().filter(|pr| pr.draft) {
                let n = pr.number;
                menu = menu.child(item("ship-ready", IconName::GitPullRequest, "Ready for review".into(), format!("#{n}")).on_click(cx.listener(move |ws, _, _, cx| { ws.ship_menu = false; ws.ready_pr(n, cx); })));
                any = true;
            }
            if let Some(pr) = self.branch_pr().filter(|pr| pr.review == crate::github::Review::ChangesRequested) {
                let n = pr.number;
                menu = menu.child(item("ship-fix-comments", IconName::Sparkles, "Fix comments".into(), format!("#{n}")).on_click(cx.listener(move |ws, ev: &ClickEvent, w, cx| { ws.ship_menu = false; ws.agent_cmd = ev.modifiers().secondary(); ws.agent_fix_comments(n, w, cx); ws.agent_cmd = false; })));
                any = true;
            }
            if st.conflicts > 0 {
                menu = menu.child(item("ship-resolve", IconName::Sparkles, "Resolve with an agent".into(), format!("{} file{}", st.conflicts, if st.conflicts == 1 { "" } else { "s" }))
                    .on_click(cx.listener(|ws, ev: &ClickEvent, w, cx| { ws.ship_menu = false; ws.agent_cmd = ev.modifiers().secondary(); ws.agent_resolve(w, cx); ws.agent_cmd = false; })));
                any = true;
            }
            if n > 0 {
                // An agent commits for you: it splits the work into commits and writes them in context.
                menu = menu.child(item("ship-agent", IconName::Sparkles, "Ask the agent to commit".into(), if st.has_remote { "and push".into() } else { String::new() })
                    .on_click(cx.listener(|ws, ev: &ClickEvent, w, cx| { ws.ship_menu = false; ws.agent_cmd = ev.modifiers().secondary(); let push = ws.git_status.as_ref().is_some_and(|s| s.has_remote); ws.agent_commit(push, w, cx); ws.agent_cmd = false; })));
            }
            if n > 0 {
                let r = root.clone();
                menu = menu.child(item("ship-commit", IconName::GitBranch, if st.has_remote { "Commit only".into() } else { "Commit".into() }, files.clone()).on_click(cx.listener(move |ws, _, w, cx| { ws.ship_menu = false; ws.git_commit_dialog(r.clone(), false, w, cx); })));
                any = true;
            }
            if st.has_remote && st.ahead > 0 {
                let r = root.clone();
                menu = menu.child(item("ship-push", IconName::ArrowUp, "Push".into(), format!("{} commit{}", st.ahead, if st.ahead == 1 { "" } else { "s" }))
                    .on_click(cx.listener(move |ws, _, _, cx| { ws.ship_menu = false; ws.run_git(r.clone(), |root| crate::git::remote_action(root, crate::git::RemoteAction::Push).map(|_| "Push complete".into()), cx); })));
                any = true;
            }
            if st.has_remote && st.behind > 0 {
                let r = root.clone();
                menu = menu.child(item("ship-pull", IconName::ArrowDown, "Pull".into(), format!("{} commit{}", st.behind, if st.behind == 1 { "" } else { "s" }))
                    .on_click(cx.listener(move |ws, _, _, cx| { ws.ship_menu = false; ws.run_git(r.clone(), |root| crate::git::remote_action(root, crate::git::RemoteAction::Pull).map(|_| "Pull complete".into()), cx); })));
                any = true;
            }
            // The branch's checks fail on GitHub: an agent looks at the logs and fixes it.
            if let Some(c) = self.branch_checks().filter(|c| c.state == crate::github::CheckState::Failing) {
                menu = menu.child(item("ship-fix-ci", IconName::Sparkles, format!("Fix CI ({} failing)", c.failed), String::new())
                    .on_click(cx.listener(|ws, ev: &ClickEvent, w, cx| { ws.ship_menu = false; ws.agent_cmd = ev.modifiers().secondary(); ws.agent_fix_ci(w, cx); ws.agent_cmd = false; })));
                any = true;
            }
            // The branch it merges into has moved on: bring its changes in.
            if let Some(base) = self.base_branch().filter(|b| st.has_remote && st.branch.as_ref() != Some(b)) {
                let r = root.clone();
                let hint = if self.behind_base > 0 { format!("{} commit{} from {base}", self.behind_base, if self.behind_base == 1 { "" } else { "s" }) } else { format!("from {base}") };
                menu = menu.child(item("ship-update", IconName::ArrowDown, "Update branch".into(), hint)
                    .on_click(cx.listener(move |ws, _, _, cx| { ws.ship_menu = false; let (r, b) = (r.clone(), base.clone()); ws.run_git(r, move |root| crate::git::update_branch(root, &b), cx); })));
                any = true;
            }
            // A branch with no pull request yet: open one, written by the agent.
            let base = self.base_branch();
            if st.has_remote && st.branch.is_some() && st.branch != base && self.branch_pr().is_none() && self.github_now().is_some() {
                menu = menu.child(item("ship-pr", IconName::GitPullRequestCreate, "Create pull request…".into(), base.map(|b| format!("into {b}")).unwrap_or_default())
                    .on_click(cx.listener(|ws, _, w, cx| { ws.ship_menu = false; ws.pr_dialog(w, cx); })));
                any = true;
            }
            if !st.has_remote {
                menu = menu.child(div().px_2p5().py_1().text_size(px((ui - 2.).max(10.))).text_color(faint).child("No remote: push and pull need one (git remote add)."));
                any = true;
            }
            if any { menu = menu.child(div().h(px(1.)).mx_1().my_1().bg(line)); }
        }
        menu = menu.child(div().px_2().pt_1().pb_0p5().text_size(px((ui - 2.).max(10.))).text_color(faint).child("The button ships to"));
        for (i, (key, name, deploy)) in self.ship_targets().into_iter().enumerate() {
            let on = current.as_ref() == Some(&key);
            let is_git = key == "git";
            let icon = if is_git { IconName::GitBranch } else if deploy { IconName::Cloud } else { IconName::Server };
            let kind = if is_git { "Git" } else if deploy { "Deploy" } else { "Upload" };
            menu = menu.child(h_flex().id(("ship", i)).h(px(metrics::menu_row())).px_1p5().gap_2().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(hover))
                .child(div().w(px(14.)).when(on, |d| d.child(Icon::new(IconName::Check).size(px(12.)).text_color(fg))))
                .child(Icon::new(icon).size(px(13.)).text_color(dim))
                .child(div().flex_1().text_size(px(ui - 0.5)).text_color(fg).truncate().child(name))
                .child(div().text_size(px((ui - 2.).max(10.))).text_color(faint).child(kind))
                .on_click(cx.listener(move |ws, _, _, cx| ws.set_ship_target(key.clone(), cx))));
        }
        menu
    }

    fn render_bottom_bar(&self, p: &Palette, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = self.ui_size();
        let left_w = if self.state.layout.left_hidden { px(90.) } else { self.left_w() };
        // The folder's name; its full path on hover, copied on click.
        let path = self.current().map(|p| p.root.display().to_string()).unwrap_or_default();
        let folder = self.current().and_then(|p| p.root.file_name()).map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        h_flex().flex_shrink_0().h(px(BOTTOM_H)).pr(px(14.))
            .child(h_flex().w(left_w).flex_shrink_0().pl(px(10.)).pr_1().gap(px(2.))
                .child(bar_button("settings", IconName::Settings, p, cx.listener(|ws, _, w, cx| ws.toggle_settings(w, cx))))
                // Back to the welcome page (the first-launch tour and setup) from anywhere.
                .child(bar_button_tip("home", IconName::House, "Welcome", p, cx.listener(|ws, _, _, cx| { ws.settings_page = None; ws.welcome_open = !ws.welcome_open; ws.welcome_over = ws.active_tab; cx.notify(); })))
                .child(div().flex_1()))
            .child(h_flex().flex_1().min_w_0().ml(px(if self.state.layout.left_hidden { 0. } else { 4. })).pl_3().gap_2().text_size(px(ui - 1.)).text_color(p.muted)
                // The project's folder, branch and what's waiting: none of it applies in Settings.
                .when(self.settings_page.is_none(), |d| d
                // The folder first; its full path on hover, copied on click.
                .child(h_flex().id("bottom-path").flex_shrink_0().max_w(px(220.)).h(px(24.)).px_1().gap_1p5().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .tip(format!("{path} · click to copy"))
                    .child(Icon::new(IconName::Folder).size(px(14.)).text_color(p.icon))
                    .child(div().min_w_0().truncate().child(folder))
                    .on_click(move |_, _, cx| { cx.write_to_clipboard(ClipboardItem::new_string(path.clone())); crate::ui::toast("Path copied", cx); }))
                // Then the branch. The branch it merges into slides out beside it on hover (or while a picker is
                // open) and takes no room otherwise.
                .when_some(self.git_status.as_ref().and_then(|s| s.branch.clone()), |d, branch| {
                    let base = self.base_branch();
                    let open = self.branch_menu.as_ref().map(|(b, _)| *b);
                    let (hovered, since) = self.branch_hover.unwrap_or((false, std::time::Instant::now() - std::time::Duration::from_secs(1)));
                    let t = (since.elapsed().as_secs_f32() / 0.18).min(1.);
                    let e = 1. - (1. - t).powi(3);
                    let reveal = if open.is_some() { 1. } else if hovered { e } else { 1. - e };
                    let animating = t < 1. && open.is_none();
                    let pill = |id: &'static str, label: String, active: bool, is_base: bool, anchor: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, cx: &mut Context<Self>| h_flex().id(id).relative().flex_shrink_0().h(px(24.)).px_1p5().gap_1().rounded(px(6.)).cursor_pointer()
                        .child(canvas(move |b, _, _| anchor.set(b), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
                        .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                        .text_color(if is_base { p.muted } else { p.text }).when(active, |d| d.bg(p.hover_strong)).hover(|d| d.bg(p.hover_strong))
                        // The branch icon sits inside the pill, so its hover wraps both.
                        .when(!is_base, |d| d.child(Icon::new(IconName::GitBranch).size(px(14.)).text_color(p.icon)))
                        .child(div().max_w(px(180.)).truncate().child(label))
                        .on_click(cx.listener(move |ws, _, w, cx| ws.open_branch_menu(is_base, w, cx)));
                    let base_w = self.base_w.clone();
                    d.child(h_flex().id("branch-area").flex_shrink_0().ml_1()
                        .on_hover(cx.listener(|ws, hovered: &bool, _, cx| {
                            if ws.branch_hover.map(|h| h.0) != Some(*hovered) { ws.branch_hover = Some((*hovered, std::time::Instant::now())); cx.notify(); }
                        }))
                        .child(pill("branch-pick", branch.clone(), open == Some(false), false, self.branch_anchor[0].clone(), cx).when(open.is_none(), |d| d.tip("Switch branch")))
                        // The branch it merges into moved on: bring those commits in. Shown whenever it applies, not only on hover; spins while updating.
                        .when_some(self.base_branch().filter(|b| *b != branch && self.behind_base > 0), |d, base| {
                            let n = self.behind_base;
                            let updating = self.ship_action == Some("Updating");
                            let root = self.current().map(|pr| pr.root.clone());
                            d.child(div().id("update-from-base").size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.))
                                .tip(format!("Bring in {n} commit{} from {base}", if n == 1 { "" } else { "s" }))
                                .child(if updating { icons::spinner(12., p.icon).into_any_element() } else { Icon::new(IconName::ArrowDownToLine).size(px(14.)).text_color(p.icon).into_any_element() })
                                .when(!updating && !self.git_busy, |d| d.cursor_pointer().hover(|d| d.bg(p.hover_strong))
                                    .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); })
                                    .on_click(cx.listener(move |ws, _, _, cx| {
                                        let Some(r) = root.clone() else { return };
                                        let b = base.clone();
                                        ws.git_step("Updating");
                                        ws.run_git(r, move |root| crate::git::update_branch(root, &b), cx);
                                    }))))
                        })
                        .when_some(base, |d, base| {
                            let tip = if base == branch { format!("Compared with {base}. Pick the branch this one will merge into") } else { format!("Merges into {base}: Committed changes and pull requests compare with it") };
                            let inner = h_flex().relative().flex_shrink_0().gap_0p5()
                                .child(canvas(move |b, _, _| base_w.set(f32::from(b.size.width)), move |_, _, window, _| { if animating { window.request_animation_frame(); } }).absolute().top_0().left_0().size_full())
                                .child(Icon::new(IconName::ArrowRight).size(px(12.)).text_color(p.faint))
                                .child(pill("base-pick", base, open == Some(true), true, self.branch_anchor[1].clone(), cx)
                                    .child(Icon::new(IconName::ChevronUp).size(px(11.)).text_color(p.faint))
                                    .when(open.is_none(), |d| d.tip(tip)));
                            d.child(div().flex_shrink_0().overflow_hidden().w(px(self.base_w.get() * reveal)).opacity(reveal).child(inner))
                        }))
                })
                .child(div().flex_1())
                .children(self.render_ship_link(p, cx))))
            .child(h_flex().flex_shrink_0().justify_end().gap_0p5()
                .when(!(self.state.layout.right_hidden || self.settings_page.is_some()), |d| d.w(self.right_w() + px(6.)).pl_2())
                .child({
                    let term_busy = self.terminal.as_ref().is_some_and(|t| t.read(cx).busy || self.running_cmds.values().any(|w| w.upgrade().as_ref() == Some(t)));
                    let term_attn = self.terminal.as_ref().is_some_and(|t| t.read(cx).needs_attention);
                    div().id("toggle-terminal").tip("Toggle terminal (⌃`)").relative().size(px(28.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
                        .child(Icon::new(IconName::SquareTerminal).size(px(15.)).text_color(if term_attn { p.warning } else if self.terminal_open { p.text } else { p.icon }))
                        .when(term_attn || term_busy, |d| d.child(div().absolute().right(px(3.)).top(px(3.)).size(px(6.)).rounded_full().bg(if term_attn { p.warning } else { p.accent })))
                        .on_click(cx.listener(|ws, _, w, cx| ws.toggle_terminal(w, cx)))
                }))
    }
}

// ───────────────────────────── small pieces ─────────────────────────────

/// Floating menu surface, with a light shadow.
pub(super) fn popup(p: &Palette) -> Div {
    // Opaque, so nothing shows through it; in dark the border carries the edge and the shadow stays tight
    // (a wide dark shadow on a dark window reads as a smudge).
    v_flex().absolute().p(px(3.)).rounded(px(metrics::POPUP_RADIUS)).bg(p.peek).border_1().border_color(if p.dark { p.border_strong } else { p.card_border }).occlude()
        .shadow(popup_shadow(p))
}

/// The one shadow every floating surface uses (menus, popovers, the palette, toasts): a 1 px hairline and a
/// short soft drop, so nothing reads as hovering far above the window.
pub(super) fn popup_shadow(p: &Palette) -> Vec<BoxShadow> {
    vec![
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.26 } else { 0.05 }), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false },
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.18 } else { 0.07 }), offset: point(px(0.), px(3.)), blur_radius: px(if p.dark { 8. } else { 10. }), spread_radius: px(-3.), inset: false },
    ]
}

/// Popover entrance: drops in a few pixels from above while fading in.
/// The wrapper covers the window (absolute, inset 0) so the popover's own absolute position stays in window
/// coordinates — taffy positions absolute children against their direct parent.
fn drop_in(el: impl IntoElement, t: f32) -> AnyElement {
    let e = 1. - (1. - t).powi(3);
    div().absolute().inset_0().opacity(0.25 + 0.75 * e).mt(px(-5. * (1. - e))).child(el).into_any_element()
}

/// The same for a popover that opens upward out of its button (the ship menu): it rises a few pixels into
/// place while fading in.
fn rise_in(el: impl IntoElement, t: f32) -> AnyElement {
    let e = 1. - (1. - t).powi(3);
    div().absolute().inset_0().opacity(0.2 + 0.8 * e).mt(px(8. * (1. - e))).child(el).into_any_element()
}

pub(super) fn card(p: &Palette) -> Div {
    v_flex().bg(p.card).rounded(px(12.)).border_1().border_color(p.card_border).overflow_hidden().shadow(card_shadow(p))
}

/// The card's soft shadow, shared with the deck's strips so they read as cards of the same stack.
fn card_shadow(p: &Palette) -> Vec<BoxShadow> {
    vec![
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.22 } else { 0.035 }), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false },
        BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.12 } else { 0.02 }), offset: point(px(0.), px(3.)), blur_radius: px(10.), spread_radius: px(-4.), inset: false },
    ]
}

/// "N more …" / "Show fewer" under a shortened list in the sidebar.
fn more_row(id: SharedString, label: String, ui: f32, p: &Palette) -> Stateful<Div> {
    h_flex().id(id).flex_shrink_0().ml(px(CHILD_ML)).mr_1().pl(px(30.)).h(px(24.)).rounded(px(7.)).cursor_pointer()
        .text_size(px((ui - 1.5).max(10.))).text_color(p.faint).hover(|d| d.bg(p.hover).text_color(p.muted))
        .child(label)
}

/// Floating card for a peeking sidebar: full height like a window, sliding a little in from its edge as it fades in.
fn peek(p: &Palette, left: bool, e: f32) -> Div {
    let slide = px(-28. * (1. - e) + 6.);
    let d = v_flex().absolute().top(px(6.)).bottom(px(6.)).bg(p.peek).rounded(px(12.)).border_1().border_color(p.card_border).occlude().overflow_hidden().opacity(e).shadow(vec![
        BoxShadow { color: hsla(0., 0., 0., 0.14 * e), offset: point(px(0.), px(8.)), blur_radius: px(28.), spread_radius: px(0.), inset: false },
    ]);
    if left { d.left(slide) } else { d.right(slide) }
}

/// A grab strip on the peek card's inner edge: resizes the sidebar like the docked panel's handle.
fn peek_resize(kind: Drag, bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>, cx: &mut Context<Workspace>) -> Stateful<Div> {
    // 10 px wide, centred on the card's inner edge. Its bounds stand in for the docked handle's (a 4 px strip
    // ending at the edge), so the same grip pill shows on hover and while dragging.
    div().id(if kind == Drag::Left { "peek-resize-left" } else { "peek-resize-right" }).absolute().top(px(6.)).bottom(px(6.)).w(px(10.))
        .child(canvas(move |b, _, _| { let edge = Bounds { origin: point(if kind == Drag::Left { b.origin.x + px(1.) } else { b.origin.x + px(5.) }, b.origin.y), size: size(px(4.), b.size.height) }; bounds.set(edge); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .on_mouse_move(cx.listener(move |ws, ev: &MouseMoveEvent, _, cx| { ws.handle_hover = Some((kind, ev.position)); cx.notify(); }))
        .on_hover(cx.listener(move |ws, h: &bool, _, cx| if !*h && ws.drag != Some(kind) { ws.handle_hover = None; cx.notify(); }))
        .cursor_col_resize()
        .on_mouse_down(MouseButton::Left, cx.listener(move |ws, ev: &MouseDownEvent, _, cx| { ws.drag = Some(kind); ws.drag_peek = true; ws.handle_hover = Some((kind, ev.position)); cx.stop_propagation(); cx.notify(); }))
}

/// The peek card's own top bar: its toggle docks the sidebar again.
/// On the left it leaves room for the window's close / minimize / zoom buttons.
fn peek_header(left: bool, p: &Palette, cx: &mut Context<Workspace>) -> impl IntoElement {
    h_flex().flex_shrink_0().h(px(TITLE_H - 6.)).px_2().gap_1().when(left && cfg!(target_os = "macos"), |d| d.pl(px(78.))).when(!left, |d| d.justify_end())
        // Windows and Linux draw minimize / maximize / close at the top right instead.
        .when(!left && !cfg!(target_os = "macos"), |d| d.pr(px(116.)))
        .child(div().id(if left { "peek-pin-left" } else { "peek-pin-right" }).tip(if left { "Keep sidebar open (⌘B)" } else { "Keep right panel open (⌥⌘B)" })
            .size(px(26.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover_strong))
            .child(Icon::new(if left { IconName::PanelLeft } else { IconName::PanelRight }).size(px(15.)).text_color(p.icon))
            .on_click(cx.listener(move |ws, _, _, cx| ws.set_hidden(left, cx))))
}

/// Natural width of a single line of text, so labels keep their size and only truncate when space runs out.
fn text_width(window: &mut Window, family: &SharedString, text: &str, size: f32, weight: FontWeight) -> Pixels {
    let font = Font { family: family.clone(), weight, ..Font::default() };
    let run = TextRun { len: text.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    window.text_system().layout_line(text, px(size), &[run], None).width + px(1.)
}

/// Hairline plus, lighter than the icon font's.
/// A quiet action row standing in for an empty sidebar section: one short label that always fits (the
/// row truncates, never overflows the sidebar), the longer explanation in its tooltip.
fn empty_row(id: &'static str, icon: IconName, label: &'static str, tip: &'static str, ui: f32, p: &Palette) -> Stateful<Div> {
    h_flex().id(id).tip(tip).flex_shrink_0().mx_2().pl(px(12.)).pr_2().h(px(32.)).gap_2().rounded(px(9.)).cursor_pointer().overflow_hidden()
        .text_size(px(ui - 1.)).text_color(p.faint).hover(|d| d.bg(p.row_hover).text_color(p.muted))
        .child(Icon::new(icon).size(px(13.)).flex_shrink_0())
        .child(div().flex_1().min_w_0().truncate().whitespace_nowrap().child(label))
}

fn thin_plus(size: f32, color: Hsla) -> impl IntoElement {
    div().relative().size(px(size))
        .child(div().absolute().left(px(0.)).right(px(0.)).top(px(size / 2. - 0.5)).h(px(1.1)).rounded_full().bg(color))
        .child(div().absolute().top(px(0.)).bottom(px(0.)).left(px(size / 2. - 0.5)).w(px(1.1)).rounded_full().bg(color))
}

/// Icons for release notes, by Lucide name.
fn change_icon(name: &str) -> IconName {
    match name {
        "search" => IconName::Search, "terminal" | "square-terminal" => IconName::SquareTerminal, "folder" => IconName::Folder, "file" | "file-text" => IconName::FileText,
        "git-branch" => IconName::GitBranch, "upload" => IconName::Upload, "download" => IconName::Download, "cloud" => IconName::Cloud, "server" => IconName::Server,
        "zap" | "bolt" => IconName::Zap, "bug" => IconName::Bug, "shield" | "shield-check" => IconName::ShieldCheck, "settings" => IconName::Settings, "palette" => IconName::Palette,
        "keyboard" => IconName::Keyboard, "globe" => IconName::Globe, "rocket" => IconName::Rocket, "bot" => IconName::Bot,
        _ => IconName::Sparkles,
    }
}

/// Most widely used agents first.
/// A row of the Files tab: a recently opened file, the rule under them, or an entry of the tree at its depth.
enum FileRow { Recent(PathBuf), Rule, Entry(LocalEntry, usize) }

/// What a drag at `pos` over the Files list (whose bounds are `bounds`, scrolled by `offset_y`) would do: `None` when
/// the pointer is off the list, else the folder it would drop into (`None` over a row that takes nothing: a Recent
/// file, the rule) and how hard it presses on the top (-1) or bottom (+1) edge, which scrolls the list.
fn files_drop_target(rows: &[FileRow], root: &Path, row_h: f32, offset_y: Pixels, bounds: Bounds<Pixels>, pos: Point<Pixels>) -> (Option<Option<PathBuf>>, f32) {
    if !bounds.contains(&pos) { return (None, 0.); }
    const ZONE: f32 = 28.;
    let (dy, h) = (f32::from(pos.y - bounds.top()), f32::from(bounds.size.height));
    let edge = if dy < ZONE { -((ZONE - dy) / ZONE).clamp(0., 1.) } else if h - dy < ZONE { ((ZONE - (h - dy)) / ZONE).clamp(0., 1.) } else { 0. };
    let i = ((dy - f32::from(offset_y)) / row_h).floor();
    let dir = match (i >= 0.).then(|| rows.get(i as usize)) {
        None => None,
        Some(Some(FileRow::Entry(e, _))) => Some(if e.is_dir { e.path.clone() } else { e.path.parent().map(Path::to_path_buf).unwrap_or_else(|| root.to_path_buf()) }),
        Some(Some(_)) => None,
        // Empty space under the rows: the project's own folder.
        Some(None) => Some(root.to_path_buf()),
    };
    (Some(dir), edge)
}

/// A tree entry for a file known by path alone (Recent and search rows).
fn entry_of(path: &Path) -> LocalEntry {
    LocalEntry { path: path.to_path_buf(), name: path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(), is_dir: false, size: 0 }
}

pub(super) fn tool_rank_of(command: &str) -> usize { tool_rank(command) }

fn tool_rank(command: &str) -> usize {
    const ORDER: [&str; 16] = ["claude", "codex", "copilot", "cursor-agent", "opencode", "qwen", "kimi", "grok", "kiro-cli", "droid", "agy", "hermes", "pi", "omp", "prime-agent", "fx"];
    ORDER.iter().position(|c| *c == command).unwrap_or(ORDER.len())
}

fn row_action(id: SharedString, icon: IconName, color: Hsla, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let tip: &'static str = if id.starts_with("go-") { "Connect" } else if id.starts_with("run-") { "Run" } else if id.starts_with("cfg-") { "Open config" } else { "Settings" };
    div().id(id).tip(tip).size(px(22.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(13.)).text_color(color)).on_click(on_click)
}

#[allow(dead_code)]
fn child_row(id: SharedString, nested: bool, selected: bool, p: &Palette) -> Stateful<Div> {
    h_flex().id(id).group("child-row").flex_shrink_0().ml(px(if nested { 26. } else { 8. })).mr_2().pl(px(12.)).pr_1().py(px(6.)).min_h(px(44.)).gap_2p5().rounded(px(9.)).cursor_pointer()
        .border_1().border_color(gpui::transparent_black())
        .when(selected, |d| d.bg(p.selected).border_color(p.card_border))
        .when(!selected, |d| d.hover(|d| d.bg(p.hover)))
}

fn deploy_icon(kind: crate::deploy::Kind) -> IconName {
    match kind.icon_hint() {
        "cloud" => IconName::Cloud, "triangle" => IconName::Triangle, "hexagon" => IconName::Hexagon, "flame" => IconName::Flame, "plane" => IconName::Plane,
        "box" => IconName::Box, "container" => IconName::Container, "smartphone" => IconName::Smartphone, "square-terminal" => IconName::SquareTerminal, "gamepad" => IconName::Gamepad2,
        _ => IconName::Hammer,
    }
}

#[allow(dead_code)] // the shared 24 px icon button named in AGENTS.md; kept for new bars
fn icon_button(id: &'static str, icon: IconName, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).when_some(tip_for(id), |d, t| d.tip(t)).on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(14.)).text_color(p.icon)).on_click(on_click)
}

pub(super) fn bar_button_tip(id: &'static str, icon: IconName, tip: &'static str, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    bar_button_tip_enabled(id, icon, tip, p, true, on_click)
}

/// The same bar control, with a visible, noninteractive disabled state.
pub(super) fn bar_button_tip_enabled(id: &'static str, icon: IconName, tip: &'static str, p: &Palette, enabled: bool, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.))
        .tip(tip).child(Icon::new(icon).size(px(14.)).text_color(p.icon))
        .when(!enabled, |d| d.opacity(0.35))
        .when(enabled, |d| d.cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
            .on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).on_click(on_click))
}

fn bar_button(id: &'static str, icon: IconName, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).when_some(tip_for(id), |d, t| d.tip(t)).on_mouse_down(MouseButton::Left, |_, window, cx| { window.prevent_default(); cx.stop_propagation(); }).size(px(24.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(14.)).text_color(p.icon)).on_click(on_click)
}

/// Tooltip bubble: a compact label; a trailing "(⌘B)" in the text becomes the shortcut, shown fainter.
fn tip_view(tip: SharedString, anchor: Option<Bounds<Pixels>>, side: bool, w: &mut Window, cx: &mut App) -> AnyView {
    let (title, keys) = match tip.rsplit_once(" (") {
        Some((t, k)) if k.ends_with(')') && k.chars().any(|c| "⌘⌥⇧⌃".contains(c)) => (t.to_string(), k.trim_end_matches(')').to_string()),
        _ => (tip.to_string(), String::new()),
    };
    let (mouse, viewport) = (w.mouse_position(), w.viewport_size());
    let keys = shortcut_label(&keys);
    cx.new(|_| Tip { title, keys, mouse, viewport, anchor, side }).into()
}

/// Shortcuts are written the macOS way ("⌥⌘B"); on Windows and Linux they read "Ctrl+Alt+B".
pub(super) fn shortcut_label(keys: &str) -> String {
    if cfg!(target_os = "macos") || keys.is_empty() { return keys.to_string(); }
    let mut rest = String::new();
    let mut mods: Vec<&str> = vec![];
    for c in keys.chars() {
        match c { '⌃' | '⌘' => if !mods.contains(&"Ctrl") { mods.push("Ctrl") }, '⌥' => mods.push("Alt"), '⇧' => mods.push("Shift"), _ => rest.push(c) }
    }
    // Ctrl first, as Windows writes it.
    mods.sort_by_key(|m| match *m { "Ctrl" => 0, "Alt" => 1, _ => 2 });
    mods.push(rest.trim());
    mods.join("+")
}


thread_local! {
    /// Where each underline tab row's line was and is going: (from x, from width, to x, to width, since).
    static UNDERLINES: std::cell::RefCell<HashMap<&'static str, (f32, f32, f32, f32, std::time::Instant)>> = std::cell::RefCell::new(HashMap::new());
}

/// Tabs like the content tab bar's: plain labels with a 2 px line under the chosen one, which slides to the
/// next one chosen (ease-out, 220 ms).
pub(super) fn underline_tabs(id: &'static str, labels: &[&str], active: usize, size: f32, p: &Palette, window: &mut Window, cx: &App,
    on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> AnyElement {
    const GAP: f32 = 22.;
    let family = cx.theme().font_family.clone();
    let widths: Vec<f32> = labels.iter().map(|l| f32::from(text_width(window, &family, l, size, FontWeight::MEDIUM))).collect();
    let x = widths.iter().take(active).map(|w| w + GAP).sum::<f32>();
    let w = widths.get(active).copied().unwrap_or(0.);
    let (fx, fw, since) = UNDERLINES.with(|m| {
        let mut m = m.borrow_mut();
        let e = m.entry(id).or_insert((x, w, x, w, std::time::Instant::now()));
        if (e.2 - x).abs() > 0.5 || (e.3 - w).abs() > 0.5 {
            // Start from where the line is on screen now.
            let t = (e.4.elapsed().as_secs_f32() / 0.22).min(1.); let k = 1. - (1. - t).powi(3);
            *e = (e.0 + (e.2 - e.0) * k, e.1 + (e.3 - e.1) * k, x, w, std::time::Instant::now());
        }
        (e.0, e.1, e.4)
    });
    let t = (since.elapsed().as_secs_f32() / 0.22).min(1.);
    let k = 1. - (1. - t).powi(3);
    let (lx, lw) = (fx + (x - fx) * k, fw + (w - fw) * k);
    let on_select = std::rc::Rc::new(on_select);
    h_flex().relative().gap(px(GAP)).pb(px(8.))
        .children(labels.iter().enumerate().map(|(i, l)| {
            let on_select = on_select.clone();
            div().id((id, i)).text_size(px(size)).font_weight(FontWeight::MEDIUM).cursor_pointer()
                .text_color(if i == active { p.text } else { p.muted }).when(i != active, |d| d.hover(|d| d.text_color(p.text)))
                .child(l.to_string()).on_click(move |_, w, cx| on_select(i, w, cx))
        }))
        .child(div().absolute().bottom_0().left(px(lx)).w(px(lw)).h(px(2.)).rounded_full().bg(p.text))
        .child(canvas(|_, _, _| {}, move |_, _, window, _| if t < 1. { window.request_animation_frame(); }).size_0())
        .into_any_element()
}

/// Parcel's logo at `size`: the icon's rounded body only (`assets/Parcel-logo.png`, cut from the 1024 px icon
/// at its edges), so no transparent margin is drawn whose edge could show as a faint line on the window.
pub(super) fn logo(size: f32) -> AnyElement {
    static IMG: std::sync::LazyLock<std::sync::Arc<gpui::Image>> = std::sync::LazyLock::new(|| std::sync::Arc::new(gpui::Image::from_bytes(gpui::ImageFormat::Png, include_bytes!("../../assets/Parcel-logo.png").to_vec())));
    img(IMG.clone()).size(px(size)).flex_shrink_0().into_any_element()
}

impl Workspace {
    /// How far a button's hover has eased in (0..1, 160 ms), asking for frames while it moves.
    pub(super) fn hover_t(&self, id: &'static str, window: &mut Window) -> f32 {
        let Some((on, at)) = self.hover_anim.borrow().get(id).copied() else { return 0. };
        let t = (at.elapsed().as_secs_f32() / 0.16).min(1.);
        if t < 1. { window.request_animation_frame(); }
        let e = 1. - (1. - t).powi(3);
        if on { e } else { 1. - e }
    }

    /// Notes a button's hover changing, so `hover_t` eases from where it is.
    pub(super) fn set_hover(&mut self, id: &'static str, on: bool, cx: &mut Context<Self>) {
        let mut map = self.hover_anim.borrow_mut();
        let prev = map.get(id).copied();
        if prev.map(|p| p.0) == Some(on) { return; }
        // Start from where it is on screen when it turns around mid-way.
        let done = prev.map(|(_, at)| (at.elapsed().as_secs_f32() / 0.16).min(1.)).unwrap_or(1.);
        let back = std::time::Duration::from_secs_f32(0.16 * (1. - done));
        map.insert(id, (on, std::time::Instant::now() - back));
        drop(map);
        cx.notify();
    }
}

/// The icons offered for a workspace (the sidebar's picker and Settings').
pub(super) const WORKSPACE_EMOJI: [&str; 32] = ["🌎", "🚀", "💼", "🏠", "🧪", "🛠️", "📦", "🔥", "⭐️", "🌱", "🎯", "🧩", "🖥️", "☁️", "🗂️", "🔒",
    "🛒", "📱", "🎨", "📊", "⚡️", "🧭", "🏢", "🐳", "🦀", "🐘", "🌐", "📁", "🧾", "🎮", "📮", "🌙"];

/// Text for work under way ("Committing…"): a soft brighter band sweeps across it, over and over.
pub(super) fn shimmer(id: impl Into<SharedString>, text: impl Into<SharedString>, color: Hsla) -> AnyElement {
    let text: SharedString = text.into();
    let chars: Vec<(usize, usize)> = text.char_indices().map(|(b, c)| (b, b + c.len_utf8())).collect();
    let id: SharedString = id.into();
    StyledText::new(text).with_animation(ElementId::Name(format!("shimmer-{id}").into()), Animation::new(std::time::Duration::from_millis(1700)).repeat(), move |el, t| {
        let count = chars.len().max(1) as f32;
        let centre = -0.25 + 1.5 * t;
        el.with_highlights(chars.iter().enumerate().map(|(i, &(a, b))| {
            let k = (1. - ((i as f32 / count - centre).abs() / 0.2)).clamp(0., 1.);
            (a..b, HighlightStyle { color: Some(color.opacity(0.45 + 0.55 * k)), ..Default::default() })
        }).collect::<Vec<_>>())
    }).into_any_element()
}

/// A short label or number that changes now and then ("Changes 21", "8% left"): when it changes, the whole
/// of it rises into place, the way the ship button's label does. `id` must be unique on screen.
pub(super) fn ticker(id: &str, text: &str) -> AnyElement { swap_in(&format!("{id}-{text}"), div().child(text.to_string())) }

thread_local! {
    /// What each odometer showed and is turning to: (from, to, since).
    static ODOMETERS: std::cell::RefCell<HashMap<String, (String, String, std::time::Instant)>> = std::cell::RefCell::new(HashMap::new());
}

/// A price as a cash register shows it: each digit turns in its own window from the old figure to the new one
/// (from zeros the first time), the rest of the text stays put. `size` is the text size it's drawn at.
pub(super) fn odometer(id: &str, text: &str, size: f32) -> AnyElement {
    const SECS: f32 = 0.6;
    let (from, since) = ODOMETERS.with(|m| {
        let mut m = m.borrow_mut();
        let entry = m.entry(id.to_string()).or_insert_with(|| (text.chars().map(|c| if c.is_ascii_digit() { '0' } else { c }).collect(), text.to_string(), std::time::Instant::now()));
        if entry.1 != text {
            // Start from what was on screen: the target if the last turn had finished.
            let done = entry.2.elapsed().as_secs_f32() >= SECS;
            let shown = if done { entry.1.clone() } else { entry.0.clone() };
            *entry = (shown, text.to_string(), std::time::Instant::now());
        }
        (entry.0.clone(), entry.2)
    });
    let t = (since.elapsed().as_secs_f32() / SECS).min(1.);
    let e = 1. - (1. - t).powi(3);
    let line = (size * 1.25).round();
    // Digits line up from the right, so "$9.99" → "$10.00" turns the right columns.
    let to: Vec<char> = text.chars().collect();
    let fr: Vec<char> = from.chars().collect();
    let shift = fr.len() as isize - to.len() as isize;
    let cells = to.iter().enumerate().map(|(i, &c)| {
        let old = usize::try_from(i as isize + shift).ok().and_then(|j| fr.get(j)).copied();
        match (c.to_digit(10), old.and_then(|o| o.to_digit(10))) {
            (Some(n), o) => {
                let start = o.unwrap_or(0) as f32;
                // Always forward, like a register's wheels: 7 → 2 goes 7, 8, 9, 0, 1, 2.
                let end = if (n as f32) >= start { n as f32 } else { n as f32 + 10. };
                let at = start + (end - start) * e;
                let wheel = v_flex().absolute().left_0().top(px(-at * line)).children((0..20).map(|d| div().h(px(line)).child((d % 10).to_string()).into_any_element()));
                div().relative().h(px(line)).overflow_hidden().child(div().invisible().child(c.to_string())).child(wheel).into_any_element()
            }
            _ => div().h(px(line)).child(c.to_string()).into_any_element(),
        }
    }).collect::<Vec<_>>();
    h_flex().text_size(px(size)).line_height(px(line)).children(cells)
        .child(canvas(|_, _, _| {}, move |_, _, window, _| if t < 1. { window.request_animation_frame(); }).size_0())
        .into_any_element()
}

/// `el` easing in when `key` changes: it rises 4 px and fades in, so a new label reads as new.
pub(super) fn swap_in(key: &str, el: impl IntoElement) -> AnyElement {
    div().min_w_0().child(el).with_animation(ElementId::Name(format!("swap-{key}").into()),
        Animation::new(std::time::Duration::from_millis(200)).with_easing(|t| 1. - (1. - t).powi(3)),
        |d, t| d.opacity(t).relative().top(px(4. * (1. - t)))).into_any_element()
}

pub(super) trait Tipped: Sized { fn tip(self, text: impl Into<SharedString>) -> Self; fn tip_anyway(self, text: impl Into<SharedString>) -> Self; fn tip_side(self, text: impl Into<SharedString>) -> Self; }

/// Set at the start of each frame: a popup belonging to a button is open, so `tip` adds no tooltips.
static POPUP_OPEN: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// `.tip("Text")`: a tooltip aligned to this control (centered under it, or above it near the window's bottom),
/// so it never covers the control. Replaces `.tooltip(...)` with a delay.
impl Tipped for Stateful<Div> {
    fn tip(self, text: impl Into<SharedString>) -> Self {
        if POPUP_OPEN.load(std::sync::atomic::Ordering::Relaxed) { return self; }
        self.tip_anyway(text)
    }
    /// A tooltip even while a popup is open: for controls inside the popup itself.
    fn tip_anyway(self, text: impl Into<SharedString>) -> Self { tip_with(self, text.into(), false) }
    /// For list rows: the bubble sits beside the row, vertically centered, so it never covers the rows
    /// under it (and falls back to below when there's no room on the right).
    fn tip_side(self, text: impl Into<SharedString>) -> Self {
        if POPUP_OPEN.load(std::sync::atomic::Ordering::Relaxed) { return self; }
        tip_with(self, text.into(), true)
    }
}

fn tip_with(el: Stateful<Div>, text: SharedString, side: bool) -> Stateful<Div> {
    let anchor = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
    let seen = anchor.clone();
    el.child(canvas(move |b, _, _| seen.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .tooltip(move |w, cx| tip_view(text.clone(), anchor.get(), side, w, cx))
        .tooltip_show_delay(std::time::Duration::from_millis(300))
}

/// A tooltip whose text is worked out when it is shown (the pointer has rested), not on every frame: for text that
/// takes a look at the disk. `text` answers None when there is nothing to say yet, and nothing shows.
fn tip_lazy(el: Stateful<Div>, text: impl Fn(&App) -> Option<String> + 'static) -> Stateful<Div> {
    if POPUP_OPEN.load(std::sync::atomic::Ordering::Relaxed) { return el; }
    let anchor = std::rc::Rc::new(std::cell::Cell::new(None::<Bounds<Pixels>>));
    let seen = anchor.clone();
    el.child(canvas(move |b, _, _| seen.set(Some(b)), |_, _, _, _| {}).absolute().top_0().left_0().size_full())
        .tooltip(move |w, cx| match text(cx) {
            Some(t) => tip_view(t.into(), anchor.get(), false, w, cx),
            None => cx.new(|_| Empty).into(),
        })
        .tooltip_show_delay(std::time::Duration::from_millis(300))
}

/// A small tooltip bubble. GPUI lays the tooltip out at the pointer's bottom-right corner; this view has no
/// size there and draws its bubble where it belongs: under its control (or the pointer), kept inside the window.
struct Tip { title: String, keys: String, mouse: Point<Pixels>, viewport: Size<Pixels>, anchor: Option<Bounds<Pixels>>, side: bool }

impl Tip {
    fn bubble(&self, p: &Palette, size: f32) -> Div {
        h_flex().flex_shrink_0().gap_1p5().items_center().whitespace_nowrap().px(px(7.)).py(px(3.)).rounded(px(5.))
            .bg(p.peek).border_1().border_color(p.card_border)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.35 } else { 0.07 }), offset: point(px(0.), px(1.)), blur_radius: px(4.), spread_radius: px(0.), inset: false }])
            .child(div().text_size(px(size)).text_color(p.text).child(self.title.clone()))
            .when(!self.keys.is_empty(), |d| d.child(div().text_size(px(size - 0.5)).text_color(p.faint).child(self.keys.clone())))
    }
}

impl Render for Tip {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        // The view's origin is the pointer + 1 px; everything below is relative to it.
        let (ox, oy) = (f32::from(self.mouse.x) + 1., f32::from(self.mouse.y) + 1.);
        let (vw, vh) = (f32::from(self.viewport.width), f32::from(self.viewport.height));
        let (center, top, bottom) = match self.anchor {
            Some(b) => (f32::from(b.center().x), f32::from(b.bottom()) + 5., f32::from(b.top()) - 5.),
            None => (ox, oy + 17., oy - 8.),
        };
        let below = top + 30. < vh;
        let size = (metrics::body() - 1.5).max(10.);
        // Measured up front so the bubble sits centered under its control, moving off center only to stay inside the window.
        let family = cx.theme().font_family.clone();
        let mut width = f32::from(text_width(window, &family, &self.title, size, FontWeight::NORMAL)) + 16.;
        if !self.keys.is_empty() { width += f32::from(text_width(window, &family, &self.keys, size - 0.5, FontWeight::NORMAL)) + 6.; }
        // Beside its row when asked and there's room on the right; otherwise centered under (or over) it.
        let beside = self.side.then_some(self.anchor).flatten().filter(|b| f32::from(b.right()) + 6. + width + 8. < vw);
        if let Some(b) = beside {
            let (left, mid) = (f32::from(b.right()) + 6., f32::from(b.center().y));
            let h = size + 8.;
            let top = (mid - h / 2.).clamp(8., (vh - 8. - h).max(8.));
            return div().size_0().child(div().absolute().left(px(left - ox)).top(px(top - oy)).child(self.bubble(&p, size)));
        }
        let left = (center - width / 2.).clamp(8., (vw - 8. - width).max(8.));
        let bubble = self.bubble(&p, size);
        div().size_0().child(
            div().absolute().left(px(left - ox))
                .map(|d| if below { d.top(px(top - oy)) } else { d.bottom(px(oy - bottom)) })
                .child(bubble))
    }
}

/// Tooltip text for the shared button helpers, by element id.
fn tip_for(id: &str) -> Option<&'static str> {
    Some(match id {
        "settings" => "Settings (⌘,)", "open-folder" => "Open folder (⌘O)", "toggle-terminal" => "Toggle terminal (⌃`)",
        "close-term" => "Close terminal (⌃`)", "toggle-left" => "Toggle sidebar (⌘B)",
        "toggle-right" => "Toggle right panel (⌥⌘B)", "search" => "Search (⌘K)", "reload" => "Reload projects",
        "up" => "Parent folder", "home" => "Connection's remote path", "refresh-remote" => "Refresh",
        "new-folder" => "New folder", "go-to" => "Go to folder… (⇧⌘G)", "ssh" => "Open terminal here (SSH)", "view-options" => "Display options",
        _ => return None,
    })
}

pub(super) fn tip_button(id: &'static str, icon: IconName, tip: &'static str, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .tip(tip)
        .child(Icon::new(icon).size(px(13.)).text_color(p.icon)).on_click(on_click)
}

fn small_icon_button(id: &'static str, icon: IconName, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).when_some(tip_for(id), |d, t| d.tip(t)).size(px(22.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(13.)).text_color(p.icon)).on_click(on_click)
}

/// Hover action on a row (20 px box, 12 px icon), for rows whose ids are built at runtime.
pub(super) fn hover_action(id: impl Into<ElementId>, icon: IconName, tip: &'static str, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Stateful<Div> {
    div().id(id).tip(tip).on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).size(px(20.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(5.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(12.)).text_color(p.icon)).on_click(on_click)
}

/// Compact action for dense popovers (transfer cards).
fn mini_button(id: impl Into<SharedString>, label: &str, p: &Palette) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).h(px(20.)).px_1p5().flex().items_center().rounded(px(5.)).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover_strong))
        .text_size(px(metrics::small() - 1.)).text_color(p.text).child(label.to_string())
}

pub(super) fn small_button(id: impl Into<SharedString>, label: &str, p: &Palette) -> Stateful<Div> {
    div().id(ElementId::Name(id.into())).h(px(22.)).px_2().flex().items_center().rounded(px(6.)).border_1().border_color(p.border).bg(p.card).cursor_pointer().hover(|d| d.bg(p.hover))
        .text_size(px(metrics::small())).text_color(p.text).child(label.to_string())
}

/// The secondary action beside a `small_button`: same size, no border or fill, muted text that darkens and
/// gets the hover fill. One bordered button per row; the rest are these.
pub(super) fn ghost_button(id: impl Into<SharedString>, label: &str, p: &Palette) -> Stateful<Div> {
    let strong = p.text;
    div().id(ElementId::Name(id.into())).h(px(22.)).px_2().flex().items_center().rounded(px(6.)).cursor_pointer().hover(move |d| d.bg(p.control_hover).text_color(strong))
        .text_size(px(metrics::small())).text_color(p.muted).child(label.to_string())
}

pub(super) fn checkbox(id: SharedString, on: bool, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).size(px(13.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(3.5)).border_1()
        .when(on, |d| d.bg(p.text).border_color(p.text).child(Icon::new(IconName::Check).size(px(9.)).text_color(p.card)))
        .when(!on, |d| d.border_color(p.border_strong).opacity(0.).group_hover("file-row", |s| s.opacity(1.)))
        .cursor_pointer().on_click(on_click)
}

fn crumb(id: impl Into<SharedString>, label: &str, path: String, tab: u64, p: &Palette, cx: &mut Context<Workspace>) -> impl IntoElement {
    div().id(ElementId::Name(id.into())).flex_shrink_0().px_1().py_0p5().rounded(px(4.)).cursor_pointer().hover(|d| d.bg(p.hover))
        .text_size(px(metrics::body() - 0.5)).text_color(p.muted).child(label.to_string())
        .on_click(cx.listener(move |ws, _, _, cx| ws.navigate(tab, path.clone(), cx)))
}

/// The project's own image when it has one, else the logo of what it is built with, else a letter badge.
pub(super) fn project_avatar(a: &Avatar, own: Option<&PathBuf>, logo: Option<&PathBuf>, p: &Palette) -> AnyElement {
    // The project's own icon (found in its files) wins over its stack's logo.
    if let Some(icon) = own {
        return img(icon.clone()).flex_shrink_0().size_full().when(icon.extension().is_some_and(|e| e == "svg"), |d| d.rounded(px(5.))).object_fit(ObjectFit::Contain).into_any_element();
    }
    match (a, logo) {
        (Avatar::Badge { .. }, Some(logo)) => div().flex_shrink_0().size_full().rounded(px(5.)).bg(p.hover).flex().items_center().justify_center()
            .child(img(logo.clone()).size(relative(0.8))).into_any_element(),
        _ => avatar(a, p),
    }
}

/// Logo for a deploy target: the platform's for hosting tools, the folder's framework for build tools.
fn deploy_logo(t: &crate::deploy::Target, size: f32, p: &Palette) -> AnyElement {
    use crate::deploy::Kind::*;
    let name = match t.kind {
        // Package scripts and loose scripts take the folder's framework (Next.js, Astro…).
        Node | Scripts => crate::stack::detect_cached(&t.dir).map(|s| s.icon()).or(if t.kind == Node { Some("node") } else { None }),
        kind => kind.logo(),
    };
    match name.and_then(super::icon_theme::symbol) {
        Some(path) => img(path).size(px(size)).flex_shrink_0().into_any_element(),
        None => Icon::new(deploy_icon(t.kind)).size(px(size)).text_color(p.icon).into_any_element(),
    }
}

fn avatar(a: &Avatar, p: &Palette) -> AnyElement {
    match a {
        Avatar::Image(path) => img(path.clone()).flex_shrink_0().size_full().rounded(px(5.)).into_any_element(),
        Avatar::Badge { text, hue } => div().flex_shrink_0().size_full().rounded(px(5.)).flex().items_center().justify_center()
            .bg(hsla(hue / 360., 0.45, if p.dark { 0.28 } else { 0.91 }, 1.)).text_color(hsla(hue / 360., 0.50, if p.dark { 0.80 } else { 0.32 }, 1.))
            .text_size(px(metrics::caption())).font_weight(FontWeight::SEMIBOLD).child(text.clone()).into_any_element(),
    }
}

/// One changed file. `depth` > 0 places it in the folder tree (indented, without its folder name).
const ROW_H: f32 = 28.;
const INDENT: f32 = 14.;

/// Tree guide lines for a row in the Changes folder view: an elbow from the parent folder's chevron,
/// and the parent folders' lines that continue past this row.
#[derive(Default)]
pub(super) struct Guides { pub(super) depth: usize, pub(super) last: bool, pub(super) continues: Vec<bool> }

impl Guides {
    /// The hairline color of tree guides, shared with the sidebar's worktree → apps guide.
    pub(super) fn color(p: &Palette) -> Hsla { p.border_strong.opacity(0.55) }

    pub(super) fn render(&self, p: &Palette) -> Vec<AnyElement> {
        if self.depth == 0 { return vec![]; }
        let color = Self::color(p);
        // The chevron (or status letter) of a row at depth k is centered on this x.
        let center = |k: usize| 8. + k as f32 * INDENT + 5.5;
        let mut out = vec![];
        for (level, &cont) in self.continues.iter().enumerate().skip(1) {
            if cont { out.push(div().absolute().top(px(-2.)).bottom(px(-2.)).left(px(center(level - 1))).w(px(1.)).bg(color).into_any_element()); }
        }
        let x = center(self.depth - 1);
        let mid = ROW_H / 2.;
        out.push(div().absolute().top(px(-2.)).when(self.last, |d| d.h(px(mid + 2.))).when(!self.last, |d| d.bottom(px(-2.))).left(px(x)).w(px(1.)).bg(color).into_any_element());
        out.push(div().absolute().top(px(mid)).left(px(x)).w(px(center(self.depth) - x - 7.)).h(px(1.)).bg(color).into_any_element());
        out
    }
}

/// "+18 −4" in green and red; a zero side is left out.
pub(super) fn line_counts((added, removed): (u32, u32), ui: f32, p: &Palette) -> impl IntoElement {
    h_flex().flex_shrink_0().gap_1().text_size(px((ui - 1.).max(10.)))
        .when(added > 0, |d| d.child(div().text_color(p.success).child(format!("+{added}"))))
        .when(removed > 0, |d| d.child(div().text_color(p.danger).child(format!("-{removed}"))))
}

/// `opening`: the file is being opened in the Changes view; its icon spins until the view has it, so loading
/// shows where it was asked for and nothing else moves.
#[allow(clippy::too_many_arguments)]
pub(super) fn change_row(ch: &Change, root: &Path, picked: &HashSet<PathBuf>, uploadable: bool, scope: &str, ui: f32, guides: &Guides, hidden: usize, stats: Option<(u32, u32)>, opening: bool, p: &Palette, cx: &mut Context<Workspace>) -> impl IntoElement {
    let depth = guides.depth;
    let path = root.join(&ch.path);
    let is_picked = picked.contains(&path);
    let color = match ch.status { 'A' | 'U' => p.success, 'D' | '!' => p.danger, _ => p.warning };
    let deleted = ch.status == 'D';
    let name = Path::new(&ch.path).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let tree = !guides.continues.is_empty() || depth > 0;
    let dir = if tree { String::new() } else { Path::new(&ch.path).parent().map(|d| d.display().to_string()).unwrap_or_default() };
    let (open_path, pick_path, pick_path2) = (path.clone(), path.clone(), path.clone());
    let is_staged_row = scope == "staged";
    let is_unstaged_row = scope == "unstaged";
    let committed_row = scope == "committed";
    let (r_stage, p_stage) = (root.to_path_buf(), path.clone());
    let (r_unstage, p_unstage) = (root.to_path_buf(), path.clone());
    let (r_discard, p_discard, name_discard) = (root.to_path_buf(), path.clone(), name.clone());
    let action = |id: String, tip: &'static str, icon: IconName| div().id(SharedString::from(id)).tip(tip)
        .size(px(20.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(5.)).hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
        .child(Icon::new(icon).size(px(12.)).text_color(p.icon));

    // Buttons shown on hover sit over the end of the row instead of taking room from the name.
    let overlay = h_flex().absolute().top_0().bottom_0().right_0().pl(px(22.)).pr_2().gap_0p5().items_center().rounded_r(px(7.))
        .opacity(0.).group_hover("file-row", |s| s.opacity(1.))
        .when(is_unstaged_row, |d| d
            .child(action(format!("disc-{scope}-{}", ch.path), "Discard changes", IconName::RotateCcw)
                .cursor_pointer().on_click(cx.listener(move |ws, _, w, cx| { cx.stop_propagation(); ws.git_discard_files(r_discard.clone(), vec![p_discard.clone()], format!("\"{}\"", name_discard), w, cx); })))
            .child(action(format!("stg-{scope}-{}", ch.path), "Stage file", IconName::Plus)
                .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.git_stage_files(r_stage.clone(), vec![p_stage.clone()], cx); }))))
        .when(is_staged_row, |d| d
            .child(action(format!("unstg-{scope}-{}", ch.path), "Unstage file", IconName::Minus)
                .cursor_pointer().on_click(cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.git_unstage_files(r_unstage.clone(), vec![p_unstage.clone()], cx); }))))
        // Picking files is for uploading: only where this project has a server.
        .when(!is_picked && uploadable, |d| d.child(div().ml_1().child(checkbox(SharedString::from(format!("pk-{scope}-{}", ch.path)), false, p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.toggle_pick(pick_path.clone(), cx); })))));

    let drag = terminal::FileDrag { paths: vec![path.clone()], label: name.clone().into(), tree: false };
    let row = h_flex().id(SharedString::from(format!("ch-{scope}-{}", ch.path))).group("file-row").relative().w_full().flex_shrink_0().h(px(ROW_H - 2.)).pl(px(8. + depth as f32 * INDENT)).pr_2().gap_1p5().rounded(px(7.)).cursor_pointer()
        .on_drag(drag, |d, _, _, cx| cx.new(|_| d.clone()))
        .when(is_picked, |d| d.bg(p.selected)).hover(|d| d.bg(p.row_hover))
        .children(guides.render(p))
        .child(div().w(px(12.)).flex_shrink_0().text_size(px((ui - 2.).max(10.))).font_weight(FontWeight::SEMIBOLD).text_color(color).child(ch.status.to_string()))
        .child(div().size(px(14.)).flex_shrink_0().flex().items_center().justify_center()
            .child(if opening { icons::spinner(12., p.icon).into_any_element() } else { icons::file_icon_el(&name, false, false, 14., p.icon).into_any_element() }))
        .child(div().min_w_0().flex_shrink(1.).text_size(px(ui)).text_color(p.text).when(deleted, |d| d.line_through()).truncate().child(name))
        .child(div().flex_1().min_w_0().text_size(px((ui - 2.).max(10.))).text_color(p.faint).truncate().group_hover("file-row", |s| s.mr(px(64.))).child(dir))
        .when(hidden > 0, |d| d.child(div().id(SharedString::from(format!("hid-{scope}-{}", ch.path))).flex_shrink_0().px_1().rounded(px(4.)).bg(p.warning.opacity(0.14))
            .tip(format!("{hidden} hidden character{} (zero-width, bidi or odd spaces)", if hidden == 1 { "" } else { "s" }))
            .text_size(px(10.)).text_color(p.warning).child(format!("⌁{hidden}"))))
        .when_some(stats, |d, s| d.child(div().flex_shrink_0().group_hover("file-row", |s| s.opacity(0.)).child(line_counts(s, ui, p))))
        .when(is_picked && uploadable, |d| d.child(checkbox(SharedString::from(format!("pk-{scope}-{}", ch.path)), true, p, cx.listener(move |ws, _, _, cx| { cx.stop_propagation(); ws.toggle_pick(pick_path2.clone(), cx); }))))
        .child(overlay)
        // Click opens a file that has a preview (image, PDF, Markdown, HTML…) as one; any other shows its change in the
        // Changes view. ⌥-click is the other way round: the change of a previewable file, the file itself otherwise.
        // A file under a History commit shows that commit's change: it may have no uncommitted change now.
        .on_click({ let commit_short = (!is_staged_row && !is_unstaged_row && !committed_row).then(|| scope.to_string());
            cx.listener(move |ws, ev: &ClickEvent, w, cx| {
                let commit = commit_short.as_ref().and_then(|short| ws.commits.iter().chain(ws.incoming.iter()).find(|c| &c.short == short).cloned());
                // A file with a preview opens as one, editable from there; ⌥-click shows its change instead.
                let previewable = !deleted && open_path.is_file()
                    && (super::preview::is_binary_name(&open_path) || open_path.file_name().is_some_and(|n| has_rich_view(&n.to_string_lossy()).is_some()));
                if previewable && !ev.modifiers().alt { return ws.open_local_preview(open_path.clone(), w, cx); }
                if ev.modifiers().alt && !deleted && !previewable { return ws.open_local_file(open_path.clone(), w, cx); }
                match commit {
                    Some(c) => ws.open_commit_changes(c.hash, c.short, c.subject, Some(open_path.clone()), cx),
                    None => ws.open_changes_in(Some(open_path.clone()), committed_row.then_some(3), cx),
                }
            }) })
        // Right-click: open, upload to or download from the project's connections, discard.
        .context_menu({
            let (this, path, root) = (cx.entity().downgrade(), path.clone(), root.to_path_buf());
            move |menu, _, cx| {
                let item = |label: String, icon: IconName| PopupMenuItem::new(label).icon(Icon::new(icon));
                // Acts on every picked file when the clicked one is picked.
                let (conns, files) = this.upgrade().map(|ws| { let ws = ws.read(cx);
                    let files: Vec<PathBuf> = if ws.picked.contains(&path) { ws.picked.iter().cloned().collect() } else { vec![path.clone()] };
                    (ws.current().map(|p| p.connections.clone()).unwrap_or_default(), files) }).unwrap_or_default();
                let n = files.len();
                let (t1, t2, p1, p2) = (this.clone(), this.clone(), path.clone(), path.clone());
                let mut menu = menu
                    .item(item("Open".into(), IconName::FilePen).disabled(deleted).on_click(move |_, w, cx| { let p = p1.clone(); let _ = t1.update(cx, |ws, cx| ws.open_local_file(p, w, cx)); }))
                    .item(item("Show changes".into(), IconName::FileDiff).on_click(move |_, _, cx| { let p = p2.clone(); let _ = t2.update(cx, |ws, cx| ws.open_changes_in(Some(p), committed_row.then_some(3), cx)); }));
                // Where it is: the file in the Files tab, its folder there, or in Finder.
                let (t4, t5, p4, p5, p6) = (this.clone(), this.clone(), path.clone(), path.clone(), path.clone());
                menu = menu.separator()
                    .item(item("Go to File".into(), IconName::File).disabled(deleted).on_click(move |_, _, cx| { let p = p4.clone(); let _ = t4.update(cx, |ws, cx| ws.reveal_in_files(p, cx)); }))
                    .item(item("Go to Folder".into(), IconName::FolderOpen).on_click(move |_, _, cx| { let p = p5.parent().map(Path::to_path_buf).unwrap_or_else(|| p5.clone()); let _ = t5.update(cx, |ws, cx| ws.reveal_in_files(p, cx)); }))
                    .item(item(if cfg!(target_os = "macos") { "Reveal in Finder".into() } else { "Show in Folder".into() }, IconName::FolderSearch).on_click(move |_, _, _| { let p = if p6.exists() { p6.clone() } else { p6.parent().map(Path::to_path_buf).unwrap_or_else(|| p6.clone()) }; Workspace::reveal(&p); }));
                if !conns.is_empty() { menu = menu.separator(); }
                for c in conns {
                    let (tu, td, cu, cd, fu, fd) = (this.clone(), this.clone(), c.clone(), c.clone(), files.clone(), files.clone());
                    let what = if n == 1 { String::new() } else { format!(" ({n} files)") };
                    menu = menu
                        .item(item(format!("Upload to {}{what}", c.name), IconName::Upload).disabled(deleted).on_click(move |_, w, cx| { let (c, f) = (cu.clone(), fu.clone()); let _ = tu.update(cx, |ws, cx| ws.upload_to_conn(c, f, w, cx)); }))
                        .item(item(format!("Download from {}{what}", c.name), IconName::Download).on_click(move |_, w, cx| { let (c, f) = (cd.clone(), fd.clone()); let _ = td.update(cx, |ws, cx| ws.download_from_conn(c, f, w, cx)); }));
                }
                let (t3, r3, p3) = (this.clone(), root.clone(), path.clone());
                let name = p3.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                if committed_row { return menu; }
                menu.separator().item(item("Discard changes…".into(), IconName::RotateCcw).on_click(move |_, w, cx| { let (r, p) = (r3.clone(), p3.clone()); let _ = t3.update(cx, |ws, cx| ws.git_discard_files(r, vec![p], format!("\"{name}\""), w, cx)); }))
            }
        });
    div().w_full().flex_shrink_0().h(px(ROW_H)).py(px(1.)).child(row)
}

impl Workspace {
    /// A tab's right-click menu: actions for what it shows (a file's path, uploading it, a terminal's name),
    /// then closing tabs in the project's row. Every action reads the tabs again when picked.
    fn tab_menu(&self, id: u64, menu: PopupMenu, this: WeakEntity<Workspace>, cx: &App) -> PopupMenu {
        let item = |label: String, icon: IconName| PopupMenuItem::new(label).icon(Icon::new(icon));
        let run = |f: std::rc::Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>| {
            let this = this.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let f = f.clone(); let _ = this.update(cx, |ws, cx| f(ws, w, cx)); }
        };
        let mut menu = menu;
        let Some(tab) = self.tab(id) else { return menu };

        // A file on this computer: its path, Finder, its changes, and the project's servers.
        let local = match &tab.kind {
            TabKind::File(FileTab { origin: FileOrigin::Local(path), .. }) => Some(path.clone()),
            TabKind::Preview(v) if v.remote.is_none() => Some(v.path.clone()),
            _ => None,
        };
        if let Some(path) = local {
            let root = self.projects.iter().filter(|p| path.starts_with(&p.root)).max_by_key(|p| p.root.as_os_str().len()).map(|p| p.root.clone());
            let relative = root.as_ref().and_then(|r| path.strip_prefix(r).ok()).map(|r| r.to_string_lossy().replace('\\', "/"));
            let (full, rel, at, diff) = (path.display().to_string(), relative.clone(), path.clone(), path.clone());
            menu = menu
                .item(item("Copy Path".into(), IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(full.clone()))))
                .when_some(rel, |m, rel| m.item(item("Copy Relative Path".into(), IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(rel.clone())))))
                .item(item(if cfg!(target_os = "macos") { "Reveal in Finder".into() } else { "Show in Folder".into() }, IconName::FolderOpen).on_click(move |_, _, _| Workspace::reveal(&at)));
            // Its project is the one shown (tabs of other projects are not in this row).
            let project = self.current().filter(|p| path.starts_with(&p.root));
            if project.is_some_and(|p| p.root.join(".git").exists()) {
                menu = menu.item(item("Show Changes".into(), IconName::FileDiff).on_click(run(std::rc::Rc::new(move |ws, _, cx| ws.open_changes_in(Some(diff.clone()), None, cx)))));
            }
            let conns = project.map(|p| p.connections.clone()).unwrap_or_default();
            if !conns.is_empty() { menu = menu.separator(); }
            for conn in conns {
                let (c, f) = (conn.clone(), path.clone());
                menu = menu.item(item(format!("Upload to {}", conn.name), IconName::Upload).on_click(run(std::rc::Rc::new(move |ws, w, cx| ws.upload_to_conn(c.clone(), vec![f.clone()], w, cx)))));
            }
            menu = menu.separator();
        }
        // A file on a server: its path there.
        if let TabKind::File(FileTab { origin: FileOrigin::Remote { path, .. }, .. }) = &tab.kind {
            let path = path.clone();
            menu = menu.item(item("Copy Server Path".into(), IconName::Copy).on_click(move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(path.clone())))).separator();
        }
        // A terminal: its name, and another one in the same folder.
        if let TabKind::Terminal { view, agent, .. } = &tab.kind {
            let ssh = agent.as_deref() == Some("ssh");
            let cwd = view.read(cx).cwd.clone();
            menu = menu.item(item("Rename…".into(), IconName::Pencil).on_click(run(std::rc::Rc::new(move |ws, w, cx| ws.rename_tab(id, w, cx)))));
            if !ssh && cwd.is_dir() {
                menu = menu.item(item("New Terminal in Same Folder".into(), IconName::SquareTerminal).on_click(run(std::rc::Rc::new(move |ws, w, cx| ws.open_terminal_in(cwd.clone(), w, cx)))));
            }
            // A second opinion on this agent's work, or this reviewer's review handed back.
            if let Some(r) = self.review_of_tab(id).filter(|r| r.reviewer == id && matches!(self.review_show(r, cx), super::review::ReviewShow::Ready)) {
                let whom = self.tab_agent(r.source, cx).map(|a| super::notifications::agent_name(&a)).unwrap_or_else(|| "the agent".into());
                menu = menu.separator().item(item(format!("Send Review to {whom}"), IconName::CornerDownLeft).on_click(run(std::rc::Rc::new(move |ws, _, cx| ws.hand_back(id, cx)))));
            }
            if agent.is_some() && !ssh {
                let on = self.state.settings.tab_agent_icons;
                menu = menu.item(PopupMenuItem::new("Show Agent Icons").checked(on).on_click(run(std::rc::Rc::new(|ws, _, cx| ws.toggle_tab_agent_icons(cx)))));
            }
        }
        menu
    }

    /// Projects an agent tab can move to, with its conversation (see `move_tab_to_project`): every project of
    /// this workspace but its own. Empty for other tabs, and for CLIs whose conversations Parcel can't move.
    pub(super) fn move_targets(&self, id: u64, cx: &App) -> Vec<(String, PathBuf)> {
        let Some(tab) = self.tab(id) else { return vec![] };
        let TabKind::Terminal { view, agent, .. } = &tab.kind else { return vec![] };
        let agent = agent.clone().or_else(|| view.read(cx).active_agent.clone());
        if !agent.as_deref().is_some_and(crate::resume::can_move) { return vec![]; }
        let own = self.tab_project(tab, cx);
        self.sidebar_order().into_iter().filter(|p| Some(&p.key) != own.as_ref() && p.root.is_dir()).map(|p| (p.name.clone(), p.root.clone())).collect()
    }

    /// The tab menu's closing part: close this, others, all, reopen.
    fn tab_menu_close(&self, id: u64, menu: PopupMenu, this: WeakEntity<Workspace>, cx: &App) -> PopupMenu {
        let run = |f: std::rc::Rc<dyn Fn(&mut Workspace, &mut Window, &mut Context<Workspace>)>| {
            let this = this.clone();
            move |_: &ClickEvent, w: &mut Window, cx: &mut App| { let f = f.clone(); let _ = this.update(cx, |ws, cx| f(ws, w, cx)); }
        };

        let tabs = self.visible_tabs(cx);
        let (count, at) = (tabs.len(), tabs.iter().position(|t| *t == id).unwrap_or(0));
        let close = |label: &str, pick: fn(&Workspace, &[u64], usize, &App) -> Vec<u64>| {
            PopupMenuItem::new(label.to_string()).on_click(run(std::rc::Rc::new(move |ws, w, cx| {
                let tabs = ws.visible_tabs(cx);
                let Some(at) = tabs.iter().position(|t| *t == id) else { return };
                let ids = pick(ws, &tabs, at, cx);
                if !ids.is_empty() { ws.request_close_tabs(ids, w, cx); }
            })))
        };
        let saved = tabs.iter().any(|t| self.tab_is_settled(*t, cx));
        menu.item(close("Close", |_, t, i, _| vec![t[i]]))
            .item(close("Close Others", |_, t, i, _| t.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, id)| *id).collect()).disabled(count < 2))
            .item(close("Close to the Right", |_, t, i, _| t[i + 1..].to_vec()).disabled(at + 1 >= count))
            .item(close("Close Saved", |ws, t, _, cx| t.iter().copied().filter(|id| ws.tab_is_settled(*id, cx)).collect()).disabled(!saved))
            .item(close("Close All", |_, t, _, _| t.to_vec()))
            .separator()
            .item(PopupMenuItem::new("Reopen Closed Tab").disabled(!self.can_reopen_tab()).on_click(run(std::rc::Rc::new(|ws, _, cx| ws.reopen_closed_tab(cx)))))
    }

    /// A tab that closes without losing anything: not a file with unsaved changes, not a terminal running a command.
    fn tab_is_settled(&self, id: u64, cx: &App) -> bool {
        match self.tab(id).map(|t| &t.kind) {
            Some(TabKind::File(f)) => !f.save.dirty() && !f.save.saving(),
            Some(TabKind::Terminal { view, .. }) => !view.read(cx).busy && !self.running_cmds.values().any(|w| w.upgrade().as_ref() == Some(view)),
            Some(_) => true,
            None => false,
        }
    }

    /// Asks for a tab's new name (terminals), kept across restarts.
    fn rename_tab(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let Some(TabKind::Terminal { title, view, agent }) = self.tab(id).map(|t| &t.kind) else { return };
        // What the tab shows now: the agent's own session title, unless the user named it.
        let shown = (agent.is_some() && !self.renamed_tabs.contains(&id)).then(|| view.read(cx).title.as_deref().map(|t| t.trim_start_matches(|c: char| !c.is_alphanumeric()).trim().to_string())).flatten().filter(|t| !t.is_empty());
        let current = shown.unwrap_or_else(|| title.clone());
        // An agent's session: the name other sessions list it under and its id, to read and copy, not to change.
        let facts = match (view.read(cx).agent_session.clone(), agent.clone().or_else(|| view.read(cx).active_agent.clone())) {
            (Some(session), Some(agent)) => crate::resume::session_name(&agent, &session).map(|n| ("Session", n)).into_iter().chain([("Id", session)]).collect(),
            _ => vec![],
        };
        dialogs::prompt_with(self, "Rename tab", "The name shown on the tab. Leave it empty to show the agent's own title again.".into(), facts, current, "Rename", move |ws, name, cx| {
            let name = name.trim().to_string();
            if name.is_empty() {
                ws.renamed_tabs.remove(&id);
            } else {
                if let Some(Tab { kind: TabKind::Terminal { title, .. }, .. }) = ws.tabs.iter_mut().find(|t| t.id == id) { *title = name; }
                ws.renamed_tabs.insert(id);
            }
            ws.save_session(cx);
            cx.notify();
        }, window, cx);
    }
}

fn empty_state(ui: f32, p: &Palette) -> impl IntoElement {
    v_flex().flex_1().items_center().justify_center().gap_3()
        .child(div().size(px(44.)).rounded(px(12.)).bg(p.hover).flex().items_center().justify_center().child(Icon::new(IconName::Server).size(px(20.)).text_color(p.icon)))
        .child(div().text_size(px(ui + 2.)).font_weight(FontWeight::MEDIUM).text_color(p.text).child("Open a connection"))
        .child(div().text_size(px(ui)).text_color(p.muted).max_w(px(380.)).text_center().child("Choose a connection under a project, or one from Connections. Click a file on the right to edit it."))
}


/// Which side panel a [`Panel`] view draws.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PanelKind { Left, Right }

/// A side panel drawn as its own cached view: typing in the editor or a popover's entrance
/// animation redraws the window without rebuilding the sidebars. It is rebuilt only when the
/// workspace itself changes (`cx.notify()` on the workspace).
pub(crate) struct Panel { ws: WeakEntity<Workspace>, kind: PanelKind }

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let kind = self.kind;
        self.ws.update(cx, |ws, cx| {
            let p = Palette::new(cx.theme());
            match kind { PanelKind::Left => ws.render_sidebar(&p, window, cx).into_any_element(), PanelKind::Right => ws.render_right(&p, window, cx).into_any_element() }
        }).unwrap_or_else(|_| div().into_any_element())
    }
}

/// Empty view whose only job is to be notified for animation frames, which redraws the
/// workspace (its parent) without marking the workspace as changed.
pub(crate) struct Ticker;
impl Render for Ticker { fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement { div() } }

impl Workspace {
    fn panel(&mut self, kind: PanelKind, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let slot = if kind == PanelKind::Left { &mut self.left_panel } else { &mut self.right_panel };
        let entity = slot.get_or_insert_with(|| {
            let ws = cx.entity().downgrade();
            let panel = cx.new(|_| Panel { ws, kind });
            cx.observe(&cx.entity(), { let panel = panel.downgrade(); move |_, _, cx| { let _ = panel.update(cx, |_, cx| cx.notify()); } }).detach();
            panel
        }).clone();
        AnyView::from(entity).cached(StyleRefinement::default().size_full()).into_any_element()
    }
}

/// The app folder a connection deploys: its own sftp.json folder in a monorepo, else its `context`
/// (local folder) — matched to the deepest app folder containing it. None when no app contains it.
fn app_dir(root: &Path, apps: &[PathBuf], c: &Connection) -> Option<PathBuf> {
    // A local folder that isn't there maps to no app; the server row says so instead.
    if missing_context(root, c).is_some() { return None; }
    let dir = match &c.source {
        crate::config::Source::Project { root: r, .. } if r != root && r.starts_with(root) => r.clone(),
        _ => {
            let ctx = c.context.trim();
            if ctx.is_empty() { root.to_path_buf() }
            else if Path::new(ctx).is_absolute() { PathBuf::from(ctx) }
            else { root.join(ctx.trim_start_matches(['/', '\\'])) }
        }
    };
    apps.iter().filter(|a| dir.starts_with(a)).max_by_key(|a| a.as_os_str().len()).cloned()
}

/// "Local folder not found: …" when a connection's `context` names a folder that isn't there (or resolves
/// outside the project), for a warning line on its rows and page. None when it has no context or it exists.
pub(super) fn missing_context(root: &Path, c: &Connection) -> Option<String> {
    let ctx = c.context.trim();
    if ctx.is_empty() { return None; }
    match crate::transfer::local_root(root, c) {
        Ok(path) if path.exists() => None,
        Ok(_) => Some(format!("Local folder not found: {ctx}")),
        Err(_) => Some(format!("Local folder outside the project: {ctx}")),
    }
}

/// Whether a command publishes rather than runs locally: production, or labelled as a deploy.
fn is_deploy_like(c: &crate::deploy::Command) -> bool {
    let l = c.label.to_lowercase();
    c.production || l.contains("deploy")
}

/// How much a label reads like "start it locally": lower is better, None when it doesn't.
fn run_rank(c: &crate::deploy::Command) -> Option<u8> {
    let l = c.label.to_lowercase();
    match l.as_str() {
        "dev" => Some(0), "start" => Some(1), "serve" => Some(2), "run" => Some(3), "up" => Some(5), "open in xcode" => Some(6),
        _ if l.starts_with("dev:") || l.starts_with("run ") || l.starts_with("start:") || l.starts_with("serve:") => Some(4),
        _ => None,
    }
}

/// The app's Run (Play) command: never a deploy. The toolchain's dev / start / serve / run first (the package's
/// dev script before `vercel dev` or `wrangler dev`), then a platform's own primary local command (Compose Up),
/// then a platform's dev.
pub(super) fn primary_command(group: &[&crate::deploy::Target]) -> Option<(crate::deploy::Target, crate::deploy::Command)> {
    let pick = |platform: bool| group.iter().filter(|t| t.kind.is_platform() == platform)
        .flat_map(|t| t.commands.iter().filter(|c| !is_deploy_like(c)).filter_map(move |c| run_rank(c).map(|r| (r, *t, c))))
        .min_by_key(|(r, _, _)| *r).map(|(_, t, c)| (t.clone(), c.clone()));
    pick(false)
        .or_else(|| group.iter().filter(|t| t.kind.is_platform()).find_map(|t| t.commands.iter().find(|c| c.primary && !is_deploy_like(c)).map(|c| ((*t).clone(), c.clone()))))
        .or_else(|| pick(true))
}

/// The app's Deploy (Rocket) command: a platform's production deploy, else a `deploy…` script; None otherwise
/// (destructive commands flagged production, like db:reset, are never picked).
pub(super) fn deploy_command(group: &[&crate::deploy::Target]) -> Option<(crate::deploy::Target, crate::deploy::Command)> {
    let starts_deploy = |c: &crate::deploy::Command| c.label.to_lowercase().starts_with("deploy");
    group.iter().filter(|t| t.kind.is_platform()).find_map(|t| t.commands.iter().find(|c| c.production && starts_deploy(c)).map(|c| ((*t).clone(), c.clone())))
        .or_else(|| group.iter().filter(|t| t.kind.is_platform()).find_map(|t| t.commands.iter().find(|c| starts_deploy(c)).map(|c| ((*t).clone(), c.clone()))))
        .or_else(|| group.iter().find_map(|t| t.commands.iter().find(|c| starts_deploy(c)).map(|c| ((*t).clone(), c.clone()))))
}

/// Deploying an app with no deploy command by uploading it with one of its servers: the connection, the
/// project root, the build to run first when the server's folder is the app's build output, and a tooltip.
pub(super) struct UploadDeploy { pub conn: Connection, pub root: PathBuf, pub build: Option<(PathBuf, crate::deploy::Command, String)>, pub tip: String }

pub(super) fn upload_deploy(root: &Path, dir: &Path, group: &[&crate::deploy::Target], conns: &[&Connection]) -> Option<UploadDeploy> {
    let conn = (*conns.first()?).clone();
    let local = crate::transfer::local_root(root, &conn).ok();
    let build_cmd = group.iter().find_map(|t| t.commands.iter().find(|c| { let l = c.label.to_lowercase(); !c.production && (l == "build" || l.starts_with("build:")) }).map(|c| (t, c)));
    let output = local.as_ref().filter(|l| l.as_path() != dir && l.starts_with(dir))
        .and_then(|l| l.file_name()).and_then(|n| n.to_str()).is_some_and(|n| matches!(n, "dist" | "build" | "out" | "public"));
    let build = build_cmd.filter(|_| output).map(|(t, c)| (t.dir.clone(), c.clone(), t.name.clone()));
    let tip = if build.is_some() { format!("Build and upload to {}", conn.name) } else { format!("Upload to {}", conn.name) };
    Some(UploadDeploy { conn, root: root.to_path_buf(), build, tip })
}

pub(super) fn chip(label: String, dot: Option<Hsla>, ui: f32, p: &Palette) -> Div {
    h_flex().flex_shrink_0().h(px(18.)).px_1p5().gap_1().rounded_full().bg(p.hover).text_size(px((ui - 2.5).max(9.5))).text_color(p.muted)
        .when_some(dot, |d, c| d.child(div().size(px(6.)).rounded_full().bg(c))).child(label)
}

/// Where a command belongs on project pages: 0 run, 1 build & check, 2 deploy and publish, 3 maintenance.
pub(crate) fn command_group(c: &crate::deploy::Command) -> usize {
    let l = c.label.to_lowercase();
    if c.production || l == "deploy" || l.starts_with("deploy:") || l.starts_with("deploy ") || l.contains("publish") || (l.contains("release") && !l.contains("build")) || l == "migrate" || l.starts_with("migrate:") || l.starts_with("d1 migrate") { 2 }
    else if l == "install" || l.contains("clean") || l.contains("cache") || l.starts_with("update") || l.contains("dump autoload") || l.contains("generate project") || l.contains("who am i") || l.contains("deployments") || l.contains("d1 list") { 3 }
    else if ["dev", "start", "stop", "serve", "preview", "run", "watch", "up", "down", "status", "tinker", "emulators"].iter().any(|k| l == *k || l.starts_with(&format!("{k}:")) || l.starts_with(&format!("{k} "))) || l.starts_with("open ") || l.contains("queue") || l.contains("ssh console") || l.contains("tail") || l.contains("logs") { 0 }
    else { 1 }
}

/// "just now", "25 min ago", "3 h ago", "2 d ago" for a time in seconds since 1970.
pub(super) fn ago(at: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(at);
    let s = now.saturating_sub(at);
    if s < 60 { "just now".into() } else if s < 3600 { format!("{} min ago", s / 60) } else if s < 86_400 { format!("{} h ago", s / 3600) } else { format!("{} d ago", s / 86_400) }
}

fn section_head(title: &str, hint: &str, ui: f32, p: &Palette) -> Div {
    h_flex().gap_2().items_baseline()
        .child(div().text_size(px(ui - 0.5)).font_weight(FontWeight::MEDIUM).text_color(p.text).child(title.to_string()))
        .child(div().text_size(px(ui - 2.)).text_color(p.faint).child(hint.to_string()))
}

/// Sees scroll events over its parent before the scrollable list inside does, so a horizontal swipe
/// can be taken out of the list's hands (the list would otherwise scroll a little during it).
fn swipe_capture(ws: WeakEntity<Workspace>, handle: fn(&mut Workspace, &ScrollWheelEvent, &mut Context<Workspace>) -> bool) -> impl IntoElement {
    canvas(|bounds, _, _| bounds, move |_, bounds, window, _| {
        let ws = ws.clone();
        window.on_mouse_event(move |ev: &ScrollWheelEvent, phase, _, cx| {
            if phase != DispatchPhase::Capture || !bounds.contains(&ev.position) { return; }
            let block = ws.update(cx, |ws, cx| handle(ws, ev, cx)).unwrap_or(false);
            if block { cx.stop_propagation(); }
        });
    }).absolute().top_0().left_0().size_full()
}

/// See `Workspace::ship_state`.
struct ShipState {
    summary: String,
    label: String,
    icon: IconName,
    busy: bool,
    /// Only says where things stand ("No changes"): no spinner and nothing to click.
    still: bool,
    /// Git's push / pull beside a commit: (summary, label, icon, action, done message).
    git_sync: Option<(String, &'static str, IconName, crate::git::RemoteAction, &'static str)>,
    /// Nothing to commit, only to push / pull: the wide button does that.
    sync_only: Option<(crate::git::RemoteAction, &'static str)>,
    special: Option<ShipSpecial>,
}

/// The key remembering that a merged branch was deployed (or that deploying was skipped): main folder + branch.
pub(crate) fn merge_key(project: &Project, branch: &str) -> String {
    let main = project.worktrees.iter().find(|w| w.main).map(|w| w.path.clone()).unwrap_or_else(|| project.root.clone());
    format!("{}|{branch}", main.display())
}

/// See `Workspace::ship_special`.
#[derive(Clone, PartialEq)]
enum ShipSpecial {
    /// Conflicts in the working tree: an agent resolves them.
    Resolve,
    /// Commits beyond the base and no pull request yet.
    CreatePr,
    /// The pull request's (or branch's) checks fail: an agent fixes CI. The number failing.
    FixCi(usize),
    /// A reviewer asked for changes on this pull request: an agent works through the comments.
    FixComments(u64),
    /// The base moved on or conflicts with the branch: bring it in (the base's name).
    Update(String),
    /// A draft pull request with nothing else to do: mark it ready for review.
    Ready(u64),
    /// GitHub blocks the merge for a reason that isn't a review: an agent finds out why.
    Investigate(u64),
    /// Ready to merge, with the repository's way (squash, merge commit, rebase).
    Merge(u64),
    /// Merged, and the project ships somewhere besides Git: deploy it there before cleaning up, Parcel's step
    /// after a merge (ship target key "deploy:<id>" / "conn:<id>", its name).
    Deploy(String, String),
    /// Merged, in the main folder: switch to the base and delete the branch (branch, base).
    Delete(String, String),
    /// Merged, in a worktree: delete the worktree (branch, worktree folder).
    DeleteWorktree(String, PathBuf),
}

/// A History row's mark: where the commit stands against the remote.
#[derive(Clone, Copy, PartialEq)]
pub(super) enum Mark { None, Unpushed, Incoming }
