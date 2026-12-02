//! The hover card for files in the Files and Changes lists: the file's picture, its first lines of text, or just its
//! kind and size, drawn beside the row after a short pause. Rows record where they are drawn, so the card follows
//! them; the card closes on press, on scroll, and when the pointer leaves the row.
use super::*;
use super::preview::{Content, Loaded, Target};
use super::theme::Palette;
use super::view::{TITLE_H, popup};
use crate::transfer::human_size;
use gpui::{InteractiveElement as _, MouseButton, MouseDownEvent, ObjectFit, ParentElement as _, canvas, img};
use gpui_component::{h_flex, v_flex};

/// How long the pointer rests on a row before its card opens.
const HOVER_DELAY: std::time::Duration = std::time::Duration::from_millis(350);
const CARD_W: f32 = 300.;
const CARD_MAX_H: f32 = 320.;
/// Height of a picture on the card.
const PICTURE_H: f32 = 200.;

/// The file under the pointer. `seq` tells a pending load whether it's still the one the pointer is on.
pub(crate) struct FileHover {
    pub key: String,
    pub target: Target,
    pub tab: RightTab,
    pub seq: u64,
    pub shown: bool,
    pub loaded: Option<Loaded>,
}

impl Workspace {
    /// The pointer came to a file row. After `HOVER_DELAY` its card opens; the file is read meanwhile, off the UI thread.
    pub(crate) fn hover_file(&mut self, key: String, target: Target, cx: &mut Context<Self>) {
        if self.file_hover.as_ref().is_some_and(|h| h.key == key) { return; }
        self.file_hover_seq += 1;
        let seq = self.file_hover_seq;
        self.file_hover = Some(FileHover { key, target: target.clone(), tab: self.right_tab, seq, shown: false, loaded: None });
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(HOVER_DELAY).await;
            let still = this.update(cx, |ws, cx| match ws.file_hover.as_mut().filter(|h| h.seq == seq) {
                Some(h) => { h.shown = true; cx.notify(); true }
                None => false,
            });
            if !matches!(still, Ok(true)) { return; }
            let loaded = cx.background_spawn(async move { preview::load(&target, preview::HOVER_LINES, preview::HOVER_THUMB) }).await;
            let _ = this.update(cx, |ws, cx| {
                if let Some(h) = ws.file_hover.as_mut().filter(|h| h.seq == seq) { h.loaded = Some(loaded); cx.notify(); }
            });
        }).detach();
    }

    /// The pointer left a file row, or the row went away: its card closes.
    pub(crate) fn leave_file(&mut self, key: &str, cx: &mut Context<Self>) {
        if self.file_hover.as_ref().is_some_and(|h| h.key == key) { self.file_hover = None; cx.notify(); }
    }

    /// A press or a scroll: no card until the pointer comes to a row again.
    pub(crate) fn clear_file_hover(&mut self, cx: &mut Context<Self>) {
        if self.file_hover.take().is_some() { cx.notify(); }
    }

    /// Wires a file row to its card. The row records where it is drawn, opens the card on hover, and closes it on press.
    pub(crate) fn hover_wire<E>(&self, el: E, key: String, target: Target, cx: &mut Context<Self>) -> E
    where E: gpui::StatefulInteractiveElement + gpui::ParentElement {
        let (k1, k2) = (key.clone(), key.clone());
        let rows = self.file_rows.clone();
        el.child(canvas(move |b, _, _| { rows.borrow_mut().insert(key, b); }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .on_hover(cx.listener(move |ws, hovered: &bool, _, cx| if *hovered { ws.hover_file(k1.clone(), target.clone(), cx) } else { ws.leave_file(&k2, cx) }))
            .on_mouse_down(MouseButton::Left, cx.listener(|ws, _: &MouseDownEvent, _, cx| ws.clear_file_hover(cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|ws, _: &MouseDownEvent, _, cx| ws.clear_file_hover(cx)))
    }

    /// The card beside the hovered row, once it's shown. Hidden while the panel is closed or its tab has changed.
    pub(super) fn render_file_hover(&self, p: &Palette, cx: &App) -> Option<AnyElement> {
        let h = self.file_hover.as_ref()?;
        if !h.shown || h.tab != self.right_tab || self.state.layout.right_hidden || self.settings_page.is_some() { return None; }
        let row = *self.file_rows.borrow().get(&h.key)?;
        let ui = self.right_ui();
        let (vw, vh) = (f32::from(self.viewport_w.get()), f32::from(self.viewport_h.get()));
        let card_w = CARD_W.min(vw - 16.).max(160.);
        let x = (vw - f32::from(self.right_w()) - 26. - card_w).max(8.);
        let y = f32::from(row.top()).min(vh - CARD_MAX_H - 8.).max(TITLE_H + 8.);

        let name = h.target.name();
        let kind = preview::kind_of_name(&name);
        let meta = match h.loaded.as_ref().and_then(|l| l.size) {
            Some(size) => format!("{kind} · {}", human_size(size)),
            None => kind,
        };
        let body: AnyElement = match &h.loaded {
            None => h_flex().h(px(64.)).items_center().justify_center().gap_2()
                .child(icons::spinner(12., p.muted))
                .child(div().text_size(px(ui - 1.)).text_color(p.muted).child("Loading…"))
                .into_any_element(),
            Some(loaded) => match &loaded.content {
                Content::Picture(path) | Content::Thumbnail(path) => div().h(px(PICTURE_H)).w_full().flex().items_center().justify_center()
                    .child(img(path.clone()).size_full().object_fit(ObjectFit::Contain)).into_any_element(),
                Content::Text(lines) => self.text_lines(lines, ui, p, cx),
                Content::Note(note) => div().text_size(px(ui - 1.5)).line_height(px((ui - 1.5) * 1.45)).text_color(p.muted).child(note.clone()).into_any_element(),
                Content::Empty => div().text_size(px(ui - 1.5)).text_color(p.faint).child("Empty file").into_any_element(),
            },
        };

        Some(popup(p).id("file-hover").top(px(y)).left(px(x)).w(px(card_w)).max_h(px(CARD_MAX_H)).overflow_hidden().px_3().py_2p5().gap_2()
            .child(h_flex().min_w_0().gap_2()
                .child(icons::file_icon_el(&name, false, false, 14., p.icon))
                .child(div().flex_1().min_w_0().truncate().text_size(px(ui - 0.5)).text_color(p.text).child(name)))
            .child(div().text_size(px((ui - 2.).max(10.))).text_color(p.faint).truncate().child(meta))
            .child(body)
            .into_any_element())
    }

    /// The first lines of a text file, monospace, one fixed-height row each so the card doesn't reflow as it loads.
    fn text_lines(&self, lines: &[String], ui: f32, p: &Palette, cx: &App) -> AnyElement {
        let mono = self.mono_font(cx);
        let mut col = v_flex().w_full();
        for line in lines {
            col = col.child(div().h(px(15.)).w_full().truncate().font_family(mono.clone()).text_size(px(ui - 2.5)).text_color(p.muted).child(line.clone()));
        }
        col.into_any_element()
    }
}
