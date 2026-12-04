//! Prompts: host key trust, passwords, transfer confirmation and the transfer log.
use super::metrics;
use super::{Workspace, theme::Palette};
use crate::transfer::{Direction, Plan, human_size};
use gpui::prelude::FluentBuilder as _;
use gpui::*;
use gpui_component::{
    ActiveTheme as _, Icon, h_flex, v_flex,
    input::{Input, InputState},
};
use gpui_kit_assets::IconName;
use gpui_component::Sizable as _;

pub fn host_key(ws: &mut Workspace, id: u64, host: String, fingerprint: String, window: &mut Window, cx: &mut Context<Workspace>) {
    let _ = ws;
    let this = cx.entity().downgrade();
    open_panel(window, cx, move |dialog, _, cx| {
        let p = Palette::new(cx.theme());
        let (h, f, this) = (host.clone(), fingerprint.clone(), this.clone());
        dialog.title(metrics::heading("Verify server identity")).size(px(460.))
            .child(v_flex().gap_3().text_size(px(metrics::body()))
                .child(div().text_color(p.muted).child(format!("Parcel has not connected to {host} before. Compare the fingerprint with the one your hosting provider shows before trusting it.")))
                .child(v_flex().p_3().gap_1().rounded(px(8.)).bg(p.hover)
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).child("SHA256 fingerprint"))
                    .child(div().font_family("Menlo").text_size(px(metrics::small())).text_color(p.text).child(fingerprint.clone()))))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("trust").cursor_pointer().primary().icon(IconName::ShieldCheck).label("Trust and connect").on_click(move |_, w, cx| {
                    close_panel(w, cx);
                    let _ = this.update(cx, |ws, cx| ws.trust_host(id, h.clone(), f.clone(), cx));
                })))
    });
}

pub fn secret(ws: &mut Workspace, id: u64, passphrase: bool, window: &mut Window, cx: &mut Context<Workspace>) {
    let name = ws.remote(id).map(|t| format!("{} ({}@{})", t.conn.name, t.conn.username, t.conn.host)).unwrap_or_default();
    let input = cx.new(|cx| InputState::new(window, cx).masked(true).placeholder(if passphrase { "Key passphrase" } else { "Password" }));
    let remember = std::rc::Rc::new(std::cell::Cell::new(false));
    let source = ws.remote(id).map(|t| t.conn.source.clone());
    { let (remember, source) = (remember.clone(), source.clone()); cx.subscribe_in(&input, window, move |ws: &mut Workspace, input, ev: &gpui_component::input::InputEvent, window, cx| {
        if matches!(ev, gpui_component::input::InputEvent::PressEnter { .. }) {
            let v = input.read(cx).value().to_string();
            if v.is_empty() { return; }
            close_panel(window, cx);
            if remember.get() && !passphrase { if let Some(src) = &source { if let Err(e) = crate::config::remember_password(src, &v) { crate::ui::toast(e.to_string(), cx); } } }
            ws.set_secret(id, passphrase, v, cx);
            ws.reload_connections(cx);
        }
    }).detach(); }
    let this = cx.entity().downgrade();
    let first = std::cell::Cell::new(true);
    open_panel(window, cx, move |dialog, window, cx| {
        if first.replace(false) { input.focus_handle(cx).focus(window, cx); }
        let p = Palette::new(cx.theme());
        let (input2, this, remember2, source2) = (input.clone(), this.clone(), remember.clone(), source.clone());
        let submit = move |w: &mut Window, cx: &mut App| {
            let v = input2.read(cx).value().to_string();
            if v.is_empty() { return; }
            close_panel(w, cx);
            if remember2.get() && !passphrase { if let Some(src) = &source2 { if let Err(e) = crate::config::remember_password(src, &v) { crate::ui::toast(e.to_string(), cx); } } }
            let _ = this.update(cx, |ws, cx| { ws.set_secret(id, passphrase, v, cx); ws.reload_connections(cx); });
        };
        let submit = std::rc::Rc::new(submit);
        dialog.title(metrics::heading(if passphrase { "Key passphrase" } else { "Password" })).size(px(420.))
            .child(v_flex().gap_2().text_size(px(metrics::body()))
                .child(div().text_color(p.muted).child(name.clone()))
                .child(Input::new(&input).small())
                .when(!passphrase, |d| { let r = remember.clone(); let on = r.get(); d.child(h_flex().id("remember-pw").gap_2().cursor_pointer()
                    .child(div().size(px(14.)).rounded(px(4.)).border_1().border_color(p.border_strong).when(on, |d| d.bg(p.accent).border_color(p.accent).child(gpui_component::Icon::new(IconName::Check).size(px(11.)).text_color(gpui::white()))))
                    .child(div().text_size(px(metrics::body() - 0.5)).text_color(p.text).child("Remember password"))
                    .on_click(move |_, w, _| { r.set(!r.get()); w.refresh(); })) })
                .child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child(if passphrase { "Used for this session only." } else { "Unless you choose to remember it, it is used for this session only." })))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("ok").cursor_pointer().primary().label("Connect").on_click(move |_, w, cx| submit(w, cx))))
    });
}

pub fn confirm_plan(ws: &mut Workspace, id: u64, plan: Plan, window: &mut Window, cx: &mut Context<Workspace>) {
    let conn = ws.remote(id).map(|t| t.conn.name.clone()).unwrap_or_default();
    let this = cx.entity().downgrade();
    open_panel(window, cx, move |dialog, _, cx| {
        let p = Palette::new(cx.theme());
        let upload = plan.direction == Direction::Upload;
        let total: u64 = plan.items.iter().map(|i| i.size).sum();
        let overwrites = plan.items.iter().filter(|i| i.exists).count();
        let mut list = v_flex().id("plan-items").max_h(px(320.)).overflow_y_scroll().rounded(px(8.)).border_1().border_color(p.border);
        for (i, item) in plan.items.iter().enumerate() {
            list = list.child(h_flex().flex_shrink_0().px_3().py_1p5().gap_2().when(i > 0, |d| d.border_t_1().border_color(p.border))
                .child(Icon::new(super::icons::file_icon(&item.rel, false, false)).size(px(14.)).text_color(p.muted))
                .child(v_flex().flex_1().min_w_0()
                    .child(div().text_size(px(metrics::body())).text_color(p.text).truncate().child(item.rel.clone()))
                    .child(div().text_size(px(metrics::caption())).text_color(p.faint).truncate().child(if upload { format!("→ {}", item.remote) } else { format!("→ {}", item.local.display()) })))
                .when(item.sensitive, |d| d.child(badge("Sensitive", p.danger)))
                .when(item.exists, |d| d.child(badge("Overwrite", p.warning)))
                .child(div().text_size(px(metrics::caption())).text_color(p.faint).child(human_size(item.size))));
        }
        let skipped = plan.skipped.clone();
        let (plan2, this) = (plan.clone(), this.clone());
        let count = plan.items.len();
        let folders = plan.directories.len();
        dialog.title(metrics::heading(if upload { format!("Upload to {conn}") } else { format!("Download from {conn}") })).size(px(560.))
            .child(v_flex().gap_3().text_size(px(metrics::body()))
                .child(div().text_color(p.muted).child(format!("{count} file{}{} · {}{}", if count == 1 { "" } else { "s" }, if folders > 0 { format!(" · {folders} folders") } else { String::new() }, human_size(total), if overwrites > 0 { format!(" · {overwrites} will be replaced") } else { String::new() })))
                .when(count > 0, |d| d.child(list))
                .when(!skipped.is_empty(), |d| d.child(v_flex().gap_0p5()
                    .child(div().text_size(px(metrics::small())).text_color(p.muted).child(format!("Skipped {}", skipped.len())))
                    .children(skipped.iter().take(8).map(|(f, why)| div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).truncate().child(format!("{f} — {why}"))))))
                .when(!upload, |d| d.child(div().text_size(px(metrics::small() - 0.5)).text_color(p.faint).child("Downloads write to a temporary file first, so a failed transfer leaves the local file unchanged."))))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("go").cursor_pointer().primary().disabled_when(count == 0 && folders == 0).icon(if upload { IconName::Upload } else { IconName::Download }).label(if upload { "Upload" } else { "Download" })
                    .on_click(move |_, w, cx| { close_panel(w, cx); let _ = this.update(cx, |ws, cx| ws.execute(id, plan2.clone(), cx)); })))
    });
}

fn badge(text: &str, color: Hsla) -> impl IntoElement {
    div().px_1p5().py_0p5().rounded(px(4.)).text_size(px(10.5)).font_weight(FontWeight::MEDIUM).text_color(color).bg(color.opacity(0.12)).child(text.to_string())
}


pub fn new_workspace(ws: &mut Workspace, window: &mut Window, cx: &mut Context<Workspace>) {
    let _ = ws;
    let input = cx.new(|cx| InputState::new(window, cx).placeholder("Client sites"));
    // Enter creates the workspace and switches to it (the input handles Enter itself, so listen to its event).
    cx.subscribe_in(&input, window, |ws: &mut Workspace, input, ev: &gpui_component::input::InputEvent, window, cx| {
        if matches!(ev, gpui_component::input::InputEvent::PressEnter { .. }) { let name = input.read(cx).value().to_string(); close_panel(window, cx); ws.add_workspace(name, cx); }
    }).detach();
    let this = cx.entity().downgrade();
    let first = std::cell::Cell::new(true);
    open_panel(window, cx, move |dialog, window, cx| {
        if first.replace(false) { input.focus_handle(cx).focus(window, cx); }
        let p = Palette::new(cx.theme());
        let (i2, t2) = (input.clone(), this.clone());
        dialog.title(metrics::heading("New workspace")).size(px(420.))
            .child(v_flex().gap_2().text_size(px(metrics::body()))
                .child(div().text_color(p.muted).child("A Parcel workspace groups the folders you open while it is selected."))
                .child(Input::new(&input).small()))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("create").cursor_pointer().primary().label("Create").on_click(move |_, w, cx| {
                    let name = i2.read(cx).value().to_string(); close_panel(w, cx); let _ = t2.update(cx, |ws, cx| ws.add_workspace(name, cx));
                })))
    });
}

/// One-line text prompt (new folder, rename).
pub fn prompt(ws: &mut Workspace, title: &'static str, message: String, initial: String, button: &'static str, on_ok: impl Fn(&mut Workspace, String, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    prompt_with(ws, title, message, vec![], initial, button, on_ok, window, cx);
}

/// `prompt` with facts under the field that can't be changed, as (label, value) rows: what it is about (a tab's
/// session id), each with a button that copies the value. At most two rows.
#[allow(clippy::too_many_arguments)]
pub fn prompt_with(ws: &mut Workspace, title: &'static str, message: String, facts: Vec<(&'static str, String)>, initial: String, button: &'static str, on_ok: impl Fn(&mut Workspace, String, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    let _ = ws;
    let input = cx.new(|cx| InputState::new(window, cx).default_value(initial));
    let this = cx.entity().downgrade();
    let on_ok = std::rc::Rc::new(on_ok);
    { let on_ok = on_ok.clone(); cx.subscribe_in(&input, window, move |ws: &mut Workspace, input, ev: &gpui_component::input::InputEvent, window, cx| {
        if matches!(ev, gpui_component::input::InputEvent::PressEnter { .. }) { let v = input.read(cx).value().trim().to_string(); if valid_prompt_value(title, &v) { close_panel(window, cx); on_ok(ws, v, cx); } }
    }).detach(); }
    let first = std::cell::Cell::new(true);
    open_panel(window, cx, move |dialog, window, cx| {
        if first.replace(false) { input.focus_handle(cx).focus(window, cx); }
        let p = Palette::new(cx.theme());
        let submit = { let (input, this, on_ok) = (input.clone(), this.clone(), on_ok.clone()); std::rc::Rc::new(move |w: &mut Window, cx: &mut App| {
            let v = input.read(cx).value().trim().to_string();
            if !valid_prompt_value(title, &v) { return; }
            close_panel(w, cx);
            let _ = this.update(cx, |ws, cx| on_ok(ws, v, cx));
        }) };
        dialog.title(metrics::heading(title)).size(px(420.))
            .child(v_flex().gap_2().text_size(px(metrics::body()))
                .when(!message.is_empty(), |d| d.child(div().text_color(p.muted).child(message.clone())))
                .child(Input::new(&input).small())
                // Read-only: shown, never edited.
                .when(!facts.is_empty(), |d| d.child(v_flex().gap_1().mt_1().children(facts.iter().take(2).enumerate().map(|(i, (label, value))| {
                    let copy = value.clone();
                    h_flex().gap_2().items_center().text_size(px(metrics::small()))
                        .child(div().w(px(56.)).flex_shrink_0().text_color(p.faint).child(*label))
                        .child(div().flex_1().min_w_0().truncate().font_family(cx.theme().mono_font_family.clone()).text_color(p.muted).child(value.clone()))
                        .child(super::view::tip_button(["fact-copy-0", "fact-copy-1"][i], IconName::Copy, "Copy", &p, move |_, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))))
                })))))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("ok").cursor_pointer().primary().label(button).on_click(move |_, w, cx| submit(w, cx))))
    });
}

fn valid_prompt_value(title: &str, value: &str) -> bool {
    if title == "Move to group" || title == "Workspace icon" { return !value.contains('\0'); }
    // Branch names have slashes ("feature/login"); labels are free text. Git checks branch names itself.
    if matches!(title, "New worktree from" | "Rename branch") { return !value.is_empty() && !value.contains(['\0', ' ', '\\']); }
    if title == "Rename feature label" { return !value.is_empty() && !value.contains('\0'); }
    !value.is_empty() && value != "." && value != ".." && !value.contains(['/', '\\', '\0'])
}

/// Destructive confirmation.
/// A confirmation right where you asked for it: a small box under the pointer (the control or menu item you
/// clicked), in the menus' style, with one destructive button. Clicking anywhere else cancels; there is no
/// separate Cancel. For the quick, in-place actions of History and Changes.
pub fn confirm_here(ws: &mut Workspace, title: String, message: String, button: &'static str, on_ok: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    confirm_here_with(ws, title, message, button, None, on_ok, window, cx);
}

/// `confirm_here` with a checkbox above the button ("Delete branch too"); `option` holds its state for `on_ok`.
#[allow(clippy::too_many_arguments)]
pub fn confirm_here_with(ws: &mut Workspace, title: String, message: String, button: &'static str, option: Option<(&'static str, std::rc::Rc<std::cell::Cell<bool>>)>, on_ok: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    ws.inline_confirm = Some(super::InlineConfirm { at: window.mouse_position(), title, message, button, option, on_ok: std::rc::Rc::new(on_ok), opened: std::time::Instant::now() });
    cx.notify();
}

/// The same question in a side panel, for when a confirmation needs room (not used at the moment).
#[allow(dead_code)]
pub fn confirm(ws: &mut Workspace, title: String, message: String, button: &'static str, on_ok: impl Fn(&mut Workspace, &mut Window, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    let _ = ws;
    let this = cx.entity().downgrade();
    let on_ok = std::rc::Rc::new(on_ok);
    open_panel(window, cx, move |dialog, _, cx| {
        let p = Palette::new(cx.theme());
        let (this, on_ok) = (this.clone(), on_ok.clone());
        dialog.title(metrics::heading(title.clone())).size(px(420.))
            .child(div().text_size(px(metrics::body())).text_color(p.muted).child(message.clone()))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("ok").cursor_pointer().danger().label(button).on_click(move |_, w, cx| { close_panel(w, cx); let _ = this.update(cx, |ws, cx| on_ok(ws, w, cx)); })))
    });
}


/// Opens a dialog centered in the window, horizontally and vertically, by measuring it after the first frame.
/// Content of the side panel, built like a dialog: title, body children and a footer.
pub struct SidePanel { title: Option<AnyElement>, footer: Option<AnyElement>, width: Pixels, children: Vec<AnyElement> }

impl SidePanel {
    pub fn title(mut self, t: impl IntoElement) -> Self { self.title = Some(t.into_any_element()); self }
    pub fn footer(mut self, f: impl IntoElement) -> Self { self.footer = Some(f.into_any_element()); self }
    pub fn size(mut self, w: Pixels) -> Self { self.width = w; self }
}
impl ParentElement for SidePanel { fn extend(&mut self, e: impl IntoIterator<Item = AnyElement>) { self.children.extend(e); } }

type Builder = std::rc::Rc<dyn Fn(SidePanel, &mut Window, &mut App) -> SidePanel>;

/// The open panel, per app (one main window). `closing` plays the slide-out before it goes.
#[derive(Default)]
struct PanelLayer { build: Option<Builder>, opened: Option<std::time::Instant>, closing: Option<std::time::Instant>, focus: Option<FocusHandle>, left: bool }
impl Global for PanelLayer {}

const OPEN_MS: f32 = 170.;
const CLOSE_MS: f32 = 120.;

/// Opens a side panel, used for every form and confirmation. It comes in from the side the action was
/// started on: the sidebar's actions open it on the left, the content's and right panel's on the right.
/// The window stays visible beside it; Escape, the close button or a click outside closes it.
pub fn open_panel(window: &mut Window, cx: &mut App, build: impl Fn(SidePanel, &mut Window, &mut App) -> SidePanel + 'static) {
    let focus = cx.focus_handle();
    focus.focus(window, cx);
    let left = window.mouse_position().x < window.viewport_size().width * 0.4;
    cx.set_global(PanelLayer { build: Some(std::rc::Rc::new(build)), opened: Some(std::time::Instant::now()), closing: None, focus: Some(focus), left });
    window.refresh();
}

pub fn close_panel(window: &mut Window, cx: &mut App) {
    if !cx.has_global::<PanelLayer>() { return; }
    let layer = cx.global_mut::<PanelLayer>();
    if layer.build.is_some() && layer.closing.is_none() { layer.closing = Some(std::time::Instant::now()); }
    window.refresh();
}

fn ease_out(t: f32) -> f32 { 1. - (1. - t).powi(4) }


/// The panel and its backdrop, drawn last over the window.
pub fn render_panel(window: &mut Window, cx: &mut App) -> Option<AnyElement> {
    let layer = cx.try_global::<PanelLayer>()?;
    let build = layer.build.clone()?;
    let focus = layer.focus.clone();
    let (opened, closing, left) = (layer.opened?, layer.closing, layer.left);
    let t = match closing {
        Some(c) => 1. - (c.elapsed().as_secs_f32() * 1000. / CLOSE_MS).min(1.),
        None => (opened.elapsed().as_secs_f32() * 1000. / OPEN_MS).min(1.),
    };
    if closing.is_some() && t <= 0. {
        cx.set_global(PanelLayer::default());
        window.refresh();
        return None;
    }
    if t < 1. || closing.is_some() { window.request_animation_frame(); }
    // A short slide from its own edge with a fade; no zoom, no overshoot.
    let e = ease_out(t);
    let m = if closing.is_some() { e } else { 1. - (1. - t).powi(5) };
    let p = Palette::new(cx.theme());
    let panel = build(SidePanel { title: None, footer: None, width: px(420.), children: vec![] }, window, cx);
    let width = panel.width.min(window.viewport_size().width - px(32.));
    let shadow = vec![
        BoxShadow { color: hsla(0., 0., 0., 0.10 * e), offset: point(px(0.), px(8.)), blur_radius: px(28.), spread_radius: px(0.), inset: false },
        BoxShadow { color: hsla(0., 0., 0., 0.06 * e), offset: point(px(0.), px(1.)), blur_radius: px(3.), spread_radius: px(0.), inset: false },
    ];
    let close = div().id("panel-close").size(px(26.)).flex().flex_shrink_0().items_center().justify_center().rounded(px(7.)).cursor_pointer().hover(|d| d.bg(p.hover))
        .child(Icon::new(IconName::X).size(px(14.)).text_color(p.icon))
        .on_click(|_, w, cx| close_panel(w, cx));
    let (slide, inset) = (px(18.) * (1. - m), px(8.));
    let surface = v_flex().id("side-panel").absolute().top(inset).bottom(inset).w(width)
        .map(|d| if left { d.left(px(8.) - slide) } else { d.right(px(8.) - slide) })
        .opacity(e).rounded(px(14.)).border_1().border_color(p.border).bg(p.card).shadow(shadow).overflow_hidden()
        .text_size(px(metrics::body())).text_color(p.text)
        .occlude()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        // The panel's top meets the window's own buttons (top left on macOS, top right elsewhere): the title goes below them.
        .child(h_flex().flex_shrink_0().h(px(50.)).when(left == cfg!(target_os = "macos"), |d| d.h(px(76.)).pt(px(26.))).pl_4().pr_2p5().gap_2()
            .child(div().flex_1().min_w_0().font_weight(FontWeight::SEMIBOLD).children(panel.title))
            .child(close))
        .child(div().id("side-panel-body").flex_1().min_h_0().overflow_y_scroll().child(v_flex().px_4().pb_4().gap_3().children(panel.children)))
        .when_some(panel.footer, |d, f| d.child(h_flex().flex_shrink_0().px_4().py_3().gap_2().border_t_1().border_color(p.border).child(f)));
    Some(div().absolute().inset_0()
        .when_some(focus, |d, f| d.track_focus(&f))
        .on_key_down(|ev: &KeyDownEvent, w, cx| if ev.keystroke.key == "escape" { cx.stop_propagation(); close_panel(w, cx); })
        .child(div().id("panel-backdrop").absolute().inset_0().bg(hsla(0., 0., 0., 0.05 * e)).occlude()
            .on_mouse_down(MouseButton::Left, |_, w, cx| close_panel(w, cx)))
        .child(surface)
        .into_any_element())
}

#[cfg(test)]
mod tests {
    use super::valid_prompt_value;
    #[test]
    fn remote_names_cannot_target_parent_paths_but_groups_can_be_cleared() {
        for name in ["", ".", "..", "../parent", "a/b", "a\\b", "bad\0name"] {
            assert!(!valid_prompt_value("Rename", name), "{name:?}");
        }
        assert!(valid_prompt_value("New folder", "site-assets"));
        assert!(valid_prompt_value("Move to group", ""));
        assert!(valid_prompt_value("Move to group", "Clients / Acme"));
    }
}


/// "Go to folder" prompt: accepts absolute paths or paths relative to the current folder.
pub fn prompt_path(ws: &mut Workspace, current: String, on_ok: impl Fn(&mut Workspace, String, &mut Context<Workspace>) + 'static, window: &mut Window, cx: &mut Context<Workspace>) {
    let _ = ws;
    let input = cx.new(|cx| InputState::new(window, cx).default_value(current.clone()).placeholder("/var/www/html"));
    let on_ok = std::rc::Rc::new(on_ok);
    { let on_ok = on_ok.clone(); cx.subscribe_in(&input, window, move |ws: &mut Workspace, input, ev: &gpui_component::input::InputEvent, window, cx| {
        if matches!(ev, gpui_component::input::InputEvent::PressEnter { .. }) { let v = input.read(cx).value().trim().to_string(); if !v.is_empty() { close_panel(window, cx); on_ok(ws, v, cx); } }
    }).detach(); }
    let this = cx.entity().downgrade();
    let first = std::cell::Cell::new(true);
    open_panel(window, cx, move |dialog, window, cx| {
        if first.replace(false) { input.focus_handle(cx).focus(window, cx); }
        let p = Palette::new(cx.theme());
        let (i2, this, on_ok) = (input.clone(), this.clone(), on_ok.clone());
        dialog.title(metrics::heading("Go to folder")).size(px(460.))
            .child(v_flex().gap_2().text_size(px(metrics::body()))
                .child(div().text_color(p.muted).child("Type a remote path. Relative paths start from the current folder."))
                .child(Input::new(&input).small()))
            .footer(h_flex().w_full().justify_end().gap_2()
                .child(metrics::button("go").cursor_pointer().primary().label("Go").on_click(move |_, w, cx| {
                    let v = i2.read(cx).value().trim().to_string();
                    if v.is_empty() { return; }
                    close_panel(w, cx);
                    let _ = this.update(cx, |ws, cx| on_ok(ws, v, cx));
                })))
    });
}
