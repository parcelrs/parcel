//! Import connections from other clients. The user picks every connection that is added.
use super::metrics;
use super::{Workspace, theme::Palette};
use crate::import::Candidate;
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{ActiveTheme as _, Icon, h_flex, v_flex};
use gpui_kit_assets::IconName;
use std::collections::HashSet;
use std::path::PathBuf;

pub struct ImportView {
    workspace: WeakEntity<Workspace>,
    items: Vec<(Candidate, bool)>,
    picked: HashSet<usize>,
    passwords: bool,
    to_project: bool,
    project: Option<(String, PathBuf)>,
    /// Projects the user can add to instead of Connections.
    projects: Vec<(String, PathBuf)>,
    project_menu: bool,
    loading: bool,
    result: Option<String>,
    /// Source being browsed; None shows the source cards.
    source: Option<&'static str>,
}

impl ImportView {
    fn toggle(&mut self, i: usize, cx: &mut Context<Self>) { if !self.picked.remove(&i) { self.picked.insert(i); } cx.notify(); }

    fn import(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> bool {
        let project = if self.to_project { self.project.as_ref().map(|(_, p)| p.clone()) } else { None };
        let (mut ok, mut failed) = (0, vec![]);
        let mut picked: Vec<usize> = self.picked.iter().copied().collect();
        picked.sort();
        for i in picked {
            let (c, _) = &self.items[i];
            let mut d = c.draft.clone();
            if project.is_none() && d.group.is_empty() { d.group = c.group.clone(); }
            if self.passwords { if let Some(p) = &c.password { d.password = p.clone(); } }
            match crate::config::save_with(&d, &c.extra, project.as_deref(), None) { Ok(()) => ok += 1, Err(e) => failed.push(format!("{}: {e}", c.draft.name)) }
        }
        let _ = self.workspace.update(cx, |ws, cx| ws.reload_connections(cx));
        if failed.is_empty() {
            crate::ui::toast(format!("Imported {ok} connection{}", if ok == 1 { "" } else { "s" }), cx);
            true
        } else { self.result = Some(failed.join("\n")); cx.notify(); false }
    }
}

const SOURCES: [(&str, &str, IconName); 6] = [
    ("Transmit", "Favorites", IconName::Server),
    ("FileZilla", "Site Manager", IconName::Server),
    ("ForkLift", "Favorites", IconName::Star),
    ("Cyberduck", "Bookmarks", IconName::Bookmark),
    ("WinSCP", "Sessions", IconName::Monitor),
    ("SSH config", "~/.ssh/config hosts", IconName::KeyRound),
];

/// The program's own icon, read from the installed app (like Finder shows it) and cached as PNG.
fn app_icon(source: &str) -> Option<PathBuf> {
    let app = match source {
        "Transmit" => "/Applications/Transmit.app", "FileZilla" => "/Applications/FileZilla.app", "ForkLift" => "/Applications/ForkLift.app",
        "Cyberduck" => "/Applications/Cyberduck.app", "SSH config" => "/System/Applications/Utilities/Terminal.app", _ => return None,
    };
    super::icons::app_icon_png(std::path::Path::new(app))
}

fn check(on: bool, partial: bool, p: &Palette) -> Div {
    div().size(px(16.)).flex_shrink_0().rounded(px(4.)).border_1().flex().items_center().justify_center()
        .when(on, |d| d.bg(p.text).border_color(p.text).child(Icon::new(IconName::Check).size(px(11.)).text_color(p.card)))
        .when(!on && partial, |d| d.bg(p.text).border_color(p.text).child(div().w(px(8.)).h(px(2.)).rounded_full().bg(p.card)))
        .when(!on && !partial, |d| d.border_color(p.border_strong))
}

impl Render for ImportView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = Palette::new(cx.theme());
        if self.loading { return v_flex().h(px(200.)).items_center().justify_center().gap_2().child(super::icons::spinner(20., p.muted)).child(div().text_size(px(metrics::body())).text_color(p.muted).child("Looking for connections on this computer…")).into_any_element(); }
        let picked_total = self.picked.len();
        let footer_note = div().text_size(px(metrics::small())).text_color(p.muted).child(if picked_total == 0 { "Nothing selected yet".to_string() } else { format!("{picked_total} connection{} selected", if picked_total == 1 { "" } else { "s" }) });

        let Some(source) = self.source else {
            // Step 1: pick the program to import from.
            let mut grid = v_flex().gap_2();
            for (name, what, icon) in SOURCES {
                let idx: Vec<usize> = self.items.iter().enumerate().filter(|(_, (c, _))| c.source == name).map(|(i, _)| i).collect();
                let found = idx.len();
                let chosen = idx.iter().filter(|i| self.picked.contains(i)).count();
                grid = grid.child(h_flex().id(name).h(px(46.)).px_3().gap_2p5().rounded(px(10.)).border_1().border_color(p.border)
                    .when(found > 0, |d| d.cursor_pointer().hover(|d| d.bg(p.hover)).on_click(cx.listener(move |v, _, _, cx| { v.source = Some(name); cx.notify(); })))
                    .when(found == 0, |d| d.opacity(0.5))
                    .child(match app_icon(name) {
                        Some(png) => img(png).size(px(28.)).flex_shrink_0().into_any_element(),
                        None => div().size(px(28.)).rounded(px(8.)).bg(p.hover).flex().items_center().justify_center().child(Icon::new(icon).size(px(16.)).text_color(p.icon)).into_any_element(),
                    })
                    .child(v_flex().flex_1().child(div().text_size(px(metrics::body())).font_weight(FontWeight::MEDIUM).text_color(p.text).child(name))
                        .child(div().text_size(px(metrics::small())).text_color(p.faint).child(if found == 0 { format!("{what} · not found") } else { format!("{what} · {found} found") })))
                    .when(chosen > 0, |d| d.child(div().px_2().py_0p5().rounded_full().bg(p.selected).text_size(px(metrics::small() - 0.5)).text_color(p.text).child(format!("{chosen} selected"))))
                    .when(found > 0, |d| d.child(Icon::new(IconName::ChevronRight).size(px(14.)).text_color(p.faint))));
            }
            return v_flex().gap_3().child(div().text_size(px(metrics::body())).text_color(p.muted).child("Choose a program. You pick exactly which connections to add.")).child(grid).child(footer_note).into_any_element();
        };

        // Step 2: the chosen program's connections, grouped by folder.
        let idx: Vec<usize> = self.items.iter().enumerate().filter(|(_, (c, _))| c.source == source).map(|(i, _)| i).collect();
        let selectable: Vec<usize> = idx.iter().copied().filter(|i| !self.items[*i].1).collect();
        let all_on = !selectable.is_empty() && selectable.iter().all(|i| self.picked.contains(i));
        let mut groups: Vec<(String, Vec<usize>)> = vec![];
        for i in &idx { let g = self.items[*i].0.group.clone(); match groups.iter_mut().find(|(n, _)| *n == g) { Some((_, v)) => v.push(*i), None => groups.push((g, vec![*i])) } }
        let mut list = v_flex().w_full().gap(px(1.));
        for (gi, (group, members)) in groups.into_iter().enumerate() {
            if !group.is_empty() {
                let sel: Vec<usize> = members.iter().copied().filter(|i| !self.items[*i].1).collect();
                let on = !sel.is_empty() && sel.iter().all(|i| self.picked.contains(i));
                let partial = sel.iter().any(|i| self.picked.contains(i));
                list = list.child(h_flex().id(("grp", gi)).h(px(30.)).px_2().mt_1().gap_2p5().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(check(on, partial, &p)).child(Icon::new(IconName::Folder).size(px(13.)).text_color(p.faint))
                    .child(div().text_size(px(metrics::small())).font_weight(FontWeight::MEDIUM).text_color(p.muted).child(group))
                    .on_click(cx.listener(move |v, _, _, cx| { if on { for i in &sel { v.picked.remove(i); } } else { v.picked.extend(sel.iter().copied()); } cx.notify(); })));
            }
            for i in members {
                let (c, dup) = &self.items[i];
                let on = self.picked.contains(&i);
                let dup = *dup;
                let summary = format!("{}{} · {}", if c.draft.username.is_empty() { String::new() } else { format!("{}@", c.draft.username) }, c.draft.host, c.draft.protocol.to_uppercase());
                list = list.child(h_flex().id(("imp", i)).flex_shrink_0().h(px(34.)).pl(px(if self.items[i].0.group.is_empty() { 8. } else { 30. })).pr_2().gap_2p5().rounded(px(7.))
                    .when(!dup, |d| d.cursor_pointer().hover(|d| d.bg(p.hover)).on_click(cx.listener(move |v, _, _, cx| v.toggle(i, cx))))
                    .when(dup, |d| d.opacity(0.55))
                    .child(check(on, false, &p))
                    .child(v_flex().flex_1().min_w_0()
                        .child(div().text_size(px(metrics::body())).text_color(p.text).truncate().child(c.draft.name.clone()))
                        .child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).truncate().child(summary)))
                    .when(c.password.is_some(), |d| d.child(Icon::new(IconName::KeyRound).size(px(12.)).text_color(p.faint)))
                    .when(dup, |d| d.child(div().px_1p5().rounded(px(4.)).text_size(px(10.5)).bg(p.hover_strong).text_color(p.muted).child("Already added"))));
            }
        }
        let any_pw = self.items.iter().any(|(c, _)| c.password.is_some() && c.source == source);
        let sel2 = selectable.clone();
        v_flex().gap_3().text_size(px(metrics::body()))
            .child(h_flex().gap_2()
                .child(div().id("imp-back").size(px(26.)).flex().items_center().justify_center().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(Icon::new(IconName::ChevronLeft).size(px(15.)).text_color(p.icon)).on_click(cx.listener(|v, _, _, cx| { v.source = None; cx.notify(); })))
                .child(div().flex_1().text_size(px(metrics::body())).font_weight(FontWeight::MEDIUM).text_color(p.text).child(source))
                .child(h_flex().id("imp-all").gap_2().px_2().py_1().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                    .child(check(all_on, selectable.iter().any(|i| self.picked.contains(i)), &p)).child(div().text_size(px(metrics::small())).text_color(p.muted).child("Select all"))
                    .on_click(cx.listener(move |v, _, _, cx| { if all_on { for i in &sel2 { v.picked.remove(i); } } else { v.picked.extend(sel2.iter().copied()); } cx.notify(); }))))
            .child(div().id("imp-list").max_h(px(330.)).overflow_y_scroll().rounded(px(10.)).border_1().border_color(p.border).p_1().child(list))
            .child(v_flex().gap_1p5()
                .child(h_flex().gap_2().text_size(px(metrics::body() - 0.5))
                    .child(Icon::new(if self.to_project { IconName::Folder } else { IconName::Globe }).size(px(13.)).text_color(p.icon))
                    .child(div().text_color(p.text).child(match (&self.project, self.to_project) { (Some((n, _)), true) => format!("Imported into {n} · .vscode/sftp.json"), _ => "Imported into Connections (available in every project)".to_string() }))
                    .child(div().flex_1())
                    .child(div().id("imp-dest").px_2().h(px(22.)).flex().items_center().rounded(px(6.)).cursor_pointer().text_size(px(metrics::small())).text_color(p.muted).hover(|d| d.bg(p.hover).text_color(p.text))
                        .child(if self.to_project { "Use Connections" } else { "Add to a project instead" })
                        .on_click(cx.listener(|v, _, _, cx| { if v.to_project { v.to_project = false; v.project = None; } else { v.project_menu = !v.project_menu; } cx.notify(); }))))
                .when(self.project_menu, |d| {
                    let mut list = v_flex().id("imp-projects").max_h(px(150.)).overflow_y_scroll().rounded(px(8.)).border_1().border_color(p.border).p_1();
                    for (i, (name, root)) in self.projects.iter().cloned().enumerate() {
                        list = list.child(h_flex().id(("imp-proj", i)).h(px(28.)).px_2().gap_2().rounded(px(6.)).cursor_pointer().hover(|d| d.bg(p.hover))
                            .child(Icon::new(IconName::Folder).size(px(13.)).text_color(p.icon)).child(div().text_size(px(metrics::body() - 0.5)).text_color(p.text).child(name.clone()))
                            .on_click(cx.listener(move |v, _, _, cx| { v.project = Some((name.clone(), root.clone())); v.to_project = true; v.project_menu = false; cx.notify(); })));
                    }
                    d.child(list)
                }))
            .when(any_pw, |d| d.child(h_flex().id("imp-pw").gap_2p5().cursor_pointer()
                .child(check(self.passwords, false, &p))
                .child(v_flex().child(div().text_size(px(metrics::body())).text_color(p.text).child("Include saved passwords"))
                    .child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child("Stored in the connection settings file.")))
                .on_click(cx.listener(|v, _, _, cx| { v.passwords = !v.passwords; cx.notify(); }))))
            .when_some(self.result.clone(), |d, r| d.child(div().text_size(px(metrics::small())).text_color(p.danger).child(r)))
            .child(footer_note)
            .into_any_element()
    }
}

pub fn open(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let weak = cx.entity().downgrade();
    let mut existing: HashSet<String> = ws.globals().iter().map(|c| format!("{}@{}:{}", c.username, c.host.to_lowercase(), c.port)).collect();
    for p in ws.projects() { for c in &p.connections { existing.insert(format!("{}@{}:{}", c.username, c.host.to_lowercase(), c.port)); } }
    let projects: Vec<(String, PathBuf)> = ws.projects().iter().map(|p| (p.name.clone(), p.root.clone())).collect();
    let view = cx.new(|_| ImportView { workspace: weak, items: vec![], picked: HashSet::new(), passwords: false, to_project: false, project: None, projects, project_menu: false, loading: true, result: None, source: None });
    let v2 = view.clone();
    cx.spawn(async move |_, cx| {
        let found = cx.background_spawn(async { for (name, ..) in SOURCES { let _ = app_icon(name); } crate::import::scan() }).await;
        let _ = v2.update(cx, |v, cx| {
            v.items = found.into_iter().map(|c| { let port = if c.draft.port.is_empty() { if c.draft.protocol == "sftp" { "22" } else { "21" }.to_string() } else { c.draft.port.clone() }; let dup = existing.contains(&format!("{}@{}:{}", c.draft.username, c.draft.host.to_lowercase(), port)); (c, dup) }).collect();
            v.loading = false;
            // Go straight to the program when only one has connections.
            let with_items: Vec<&'static str> = SOURCES.iter().map(|s| s.0).filter(|n| v.items.iter().any(|(c, _)| c.source == *n)).collect();
            if with_items.len() == 1 { v.source = Some(with_items[0]); }
            cx.notify();
        });
    }).detach();
    super::dialogs::open_panel(window, cx, move |dialog, _, _| {
        let v = view.clone();
        dialog.title(metrics::heading("Import connections")).size(px(560.)).child(view.clone())
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("import").cursor_pointer().primary().icon(IconName::Download).label("Import selected").on_click(move |_, w, cx| { if v.update(cx, |v, cx| !v.picked.is_empty() && v.import(w, cx)) { super::dialogs::close_panel(w, cx); } })))
    });
}
