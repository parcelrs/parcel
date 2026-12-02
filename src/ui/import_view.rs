//! The import picker: every app on this machine with projects to bring in, each opened to its folders, with a
//! checkbox on each so the user takes what they want. Shown in Setup's Projects step and in Settings ›
//! Workspaces. A scanned folder joins the list as a source of its own.
use super::*;
use super::theme::Palette;
use super::view::{Tipped as _, ghost_button, small_button};
use crate::ws_import::Source;
use gpui::prelude::FluentBuilder as _;
use gpui_component::{Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;

impl Workspace {
    /// Reads every source again in the background (the panel shows a spinner meanwhile). Nothing is picked
    /// by default: the user ticks what to take.
    pub(crate) fn read_import_sources(&mut self, cx: &mut Context<Self>) {
        if self.import_reading { return; }
        self.import_reading = true;
        cx.notify();
        let scanned: Vec<Source> = self.import_sources.iter().flatten().filter(|s| s.key.starts_with("folder:")).cloned().collect();
        cx.spawn(async move |this, cx| {
            let mut found = cx.background_spawn(async { crate::ws_import::sources() }).await;
            found.extend(scanned);
            let _ = this.update(cx, |ws, cx| {
                ws.import_reading = false;
                ws.import_sources = Some(found);
                cx.notify();
            });
        }).detach();
    }

    /// Reads the sources the first time the panel is shown.
    pub(crate) fn ensure_import_sources(&mut self, cx: &mut Context<Self>) {
        if self.import_sources.is_none() && !self.import_reading { self.read_import_sources(cx); }
    }

    /// "Scan a folder…": its git repositories become a source to pick from.
    pub(crate) fn scan_folder_for_import(&mut self, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: false, directories: true, multiple: false, prompt: Some("Scan".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(root) = paths.into_iter().next() else { return };
            let found = cx.background_spawn(async move { crate::ws_import::scan_folder(&root) }).await;
            let _ = this.update(cx, |ws, cx| {
                match found {
                    Some(src) => {
                        let list = ws.import_sources.get_or_insert_with(Vec::new);
                        list.retain(|s| s.key != src.key);
                        // Everything found is picked: the folder was chosen on purpose.
                        for w in &src.workspaces { for p in &w.projects { ws.import_picked.insert(format!("{}|{}", src.key, p.path.display())); } }
                        ws.import_expanded.insert(src.key.clone());
                        list.push(src);
                    }
                    None => crate::ui::toast("No git repositories in that folder (three levels deep)", cx),
                }
                cx.notify();
            });
        }).detach();
    }

    /// Brings the picked folders in: a Parcel workspace per source workspace, made or updated.
    pub(crate) fn import_picked(&mut self, cx: &mut Context<Self>) {
        let Some(sources) = self.import_sources.clone() else { return };
        let (mut made, mut updated, mut folders) = (0, 0, 0);
        for src in &sources {
            let mut chosen = vec![];
            for w in &src.workspaces {
                let projects: Vec<_> = w.projects.iter().filter(|p| self.import_picked.contains(&format!("{}|{}", src.key, p.path.display()))).cloned().collect();
                if projects.is_empty() { continue; }
                folders += projects.len();
                chosen.push(crate::ws_import::ImportedWorkspace { projects, ..w.clone() });
            }
            if chosen.is_empty() { continue; }
            let (m, u) = self.apply_imported(src, chosen, cx);
            made += m; updated += u;
            self.state.imported_sources.insert(src.key.clone());
        }
        if folders == 0 { crate::ui::toast("Tick the folders to import first", cx); return; }
        self.save_state();
        self.import_picked.clear();
        crate::ui::toast(match (made, updated) {
            (0, 0) => "Those folders are here already".to_string(),
            (m, 0) => format!("Imported {folders} folder{} into {m} workspace{}", if folders == 1 { "" } else { "s" }, if m == 1 { "" } else { "s" }),
            (0, u) => format!("Added {folders} folder{} to {u} workspace{}", if folders == 1 { "" } else { "s" }, if u == 1 { "" } else { "s" }),
            (m, u) => format!("Imported into {m} new and {u} existing workspaces"),
        }, cx);
        cx.notify();
    }

    fn import_toggle_source(&mut self, src: &Source, on: bool) {
        for w in &src.workspaces { for p in &w.projects {
            let k = format!("{}|{}", src.key, p.path.display());
            if on { self.import_picked.insert(k); } else { self.import_picked.remove(&k); }
        } }
    }

    /// The picker itself. `weak` is the workspace, so Settings (another entity) can draw it too.
    pub(crate) fn import_panel(&self, weak: WeakEntity<Workspace>, p: &Palette, _cx: &App) -> AnyElement {
        let ui = metrics::body();
        let small = metrics::small();
        let home = dirs::home_dir().map(|h| h.display().to_string()).unwrap_or_default();
        let short = |path: &std::path::Path| { let s = path.display().to_string(); if !home.is_empty() && s.starts_with(&home) { s.replacen(&home, "~", 1) } else { s } };
        let mut list = v_flex().rounded(px(10.)).border_1().border_color(p.border).bg(p.card).overflow_hidden();
        let sources = self.import_sources.clone().unwrap_or_default();
        let known: std::collections::HashSet<std::path::PathBuf> = self.state.workspaces.iter().flat_map(|w| w.folders.iter().cloned()).chain(self.manual.iter().cloned()).collect();
        if self.import_reading && sources.is_empty() {
            list = list.child(h_flex().h(px(40.)).px_3().gap_2().text_size(px(small)).text_color(p.muted).child(super::icons::spinner(12., p.icon)).child("Looking at the apps on this Mac…"));
        } else if sources.is_empty() {
            list = list.child(div().px_3().py_3().text_size(px(small)).text_color(p.muted).child("No apps with project lists were found. Scan a folder for git repositories instead."));
        }
        for (i, src) in sources.iter().enumerate() {
            let total = src.folders();
            let picked = src.workspaces.iter().flat_map(|w| w.projects.iter()).filter(|pr| self.import_picked.contains(&format!("{}|{}", src.key, pr.path.display()))).count();
            let expanded = self.import_expanded.contains(&src.key);
            let (key1, key2, src1) = (src.key.clone(), src.key.clone(), src.clone());
            let (w1, w2) = (weak.clone(), weak.clone());
            let all = picked == total;
            list = list.child(h_flex().id(SharedString::from(format!("imp-src-{}", src.key))).h(px(36.)).px_3().gap_2p5().cursor_pointer().when(i > 0, |d| d.border_t_1().border_color(p.border)).hover(|d| d.bg(p.hover))
                .child(tick(SharedString::from(format!("imp-tick-{}", src.key)), all, picked > 0 && !all, p, move |_, _, cx| { let s = src1.clone(); let _ = w1.update(cx, |ws, cx| { ws.import_toggle_source(&s, !all); cx.notify(); }); }))
                .child(Icon::new(source_icon(&src.key)).size(px(14.)).text_color(p.icon))
                .child(div().text_size(px(ui)).text_color(p.text).font_weight(FontWeight::MEDIUM).child(src.name.clone()))
                .child(div().flex_1().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(match src.workspaces.len() { 1 => format!("{total} folder{}", if total == 1 { "" } else { "s" }), n => format!("{n} workspaces · {total} folders") }))
                .when(picked > 0, |d| d.child(div().text_size(px(small)).text_color(p.muted).child(format!("{picked} picked"))))
                .child(Icon::new(if expanded { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(13.)).text_color(p.faint))
                .on_click(move |_, _, cx| { let k = key1.clone(); let _ = w2.update(cx, |ws, cx| { if !ws.import_expanded.remove(&k) { ws.import_expanded.insert(k); } cx.notify(); }); }));
            if !expanded { continue; }
            for w in &src.workspaces {
                if src.workspaces.len() > 1 {
                    list = list.child(h_flex().h(px(26.)).pl(px(40.)).pr_3().gap_1p5().bg(p.hover.opacity(0.5)).text_size(px(small)).text_color(p.muted)
                        .when_some(w.icon.clone(), |d, e| d.child(div().child(e))).child(div().font_weight(FontWeight::MEDIUM).child(w.title.clone()))
                        .child(div().text_color(p.faint).child(format!("{}", w.projects.len()))));
                }
                for pr in &w.projects {
                    let k = format!("{}|{}", src.key, pr.path.display());
                    let on = self.import_picked.contains(&k);
                    let here = known.contains(&pr.path);
                    let (k2, w3) = (k.clone(), weak.clone());
                    list = list.child(h_flex().id(SharedString::from(format!("imp-{k}"))).h(px(28.)).pl(px(40.)).pr_3().gap_2p5().cursor_pointer().hover(|d| d.bg(p.hover)).when(here, |d| d.opacity(0.55))
                        .tip(if here { "Already in Parcel".to_string() } else { pr.path.display().to_string() })
                        .child(tick(SharedString::from(format!("imp-t-{k}")), on, false, p, { let (k, w) = (k.clone(), weak.clone()); move |_, _, cx| { let k = k.clone(); let _ = w.update(cx, |ws, cx| { if !ws.import_picked.remove(&k) { ws.import_picked.insert(k); } cx.notify(); }); } }))
                        .child(Icon::new(IconName::Folder).size(px(13.)).text_color(p.icon))
                        .child(div().flex_shrink_0().text_size(px(small)).text_color(p.text).child(pr.name.clone()))
                        .child(div().flex_1().min_w_0().truncate().text_size(px(small)).text_color(p.faint).child(short(&pr.path)))
                        .on_click(move |_, _, cx| { let k = k2.clone(); let _ = w3.update(cx, |ws, cx| { if !ws.import_picked.remove(&k) { ws.import_picked.insert(k); } cx.notify(); }); }));
                }
            }
            let _ = key2;
        }
        let picked_total = self.import_picked.len();
        let (wa, wb, wc) = (weak.clone(), weak.clone(), weak.clone());
        v_flex().gap_2()
            .child(list)
            .child(h_flex().gap_2().items_center()
                .child(small_button("imp-go", &if picked_total == 0 { "Import".to_string() } else { format!("Import {picked_total} folder{}", if picked_total == 1 { "" } else { "s" }) }, p)
                    .when(picked_total == 0, |d| d.opacity(0.5))
                    .on_click(move |_, _, cx| { let _ = wa.update(cx, |ws, cx| ws.import_picked(cx)); }))
                .child(ghost_button("imp-scan", "Scan a folder…", p).on_click(move |_, _, cx| { let _ = wb.update(cx, |ws, cx| ws.scan_folder_for_import(cx)); }))
                .child(div().flex_1())
                .child(div().id("imp-refresh").tip("Look again").size(px(22.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.control_hover)).active(|d| d.bg(p.control_press))
                    .child(if self.import_reading { super::icons::spinner(12., p.icon).into_any_element() } else { Icon::new(IconName::RefreshCw).size(px(13.)).text_color(p.icon).into_any_element() })
                    .on_click(move |_, _, cx| { let _ = wc.update(cx, |ws, cx| ws.read_import_sources(cx)); })))
            .into_any_element()
    }
}

fn source_icon(key: &str) -> IconName {
    match key.split(':').next().unwrap_or("") {
        "se" | "vscode" | "vscode-insiders" | "cursor" | "windsurf" | "antigravity" | "vscodium" | "jetbrains" | "sublime" | "zed" => IconName::AppWindow,
        "sourcetree" => IconName::GitBranch,
        "claude" | "codex" | "orca" => IconName::Bot,
        "local" | "herd" | "valet" | "ddev" => IconName::Globe,
        "folder" => IconName::FolderSearch,
        _ => IconName::Package,
    }
}

/// A checkbox that is always drawn (the file list's hides until hovered); `mixed` for a source partly picked.
fn tick(id: SharedString, on: bool, mixed: bool, p: &Palette, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    div().id(id).size(px(14.)).flex_shrink_0().flex().items_center().justify_center().rounded(px(3.5)).border_1()
        .when(on || mixed, |d| d.bg(p.text).border_color(p.text).child(Icon::new(if on { IconName::Check } else { IconName::Minus }).size(px(9.)).text_color(p.card)))
        .when(!on && !mixed, |d| d.border_color(p.border_strong))
        .cursor_pointer().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).on_click(move |ev, w, cx| { cx.stop_propagation(); on_click(ev, w, cx) })
}
