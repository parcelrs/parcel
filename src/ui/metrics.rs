//! Shared compact control sizes for the connection-manager interface.
use gpui::prelude::FluentBuilder as _;
use gpui::{AnyElement, App, BoxShadow, ClickEvent, Div, ElementId, FontWeight, InteractiveElement as _, IntoElement, ParentElement, Pixels, RenderOnce, SharedString, StatefulInteractiveElement as _, Styled, Window, canvas, div, hsla, point, px};
use gpui_component::h_flex;
use std::sync::atomic::{AtomicU32, Ordering};

pub const POPUP_RADIUS: f32 = 10.;
static BASE_FONT: AtomicU32 = AtomicU32::new(13f32.to_bits());

pub fn set_base_font(size: f32) {
    BASE_FONT.store(if size.is_finite() { size.clamp(11., 18.) } else { 13. }.to_bits(), Ordering::Relaxed);
}
pub fn body() -> f32 { f32::from_bits(BASE_FONT.load(Ordering::Relaxed)) }
pub fn small() -> f32 { (body() - 1.).max(10.) }
pub fn caption() -> f32 { (body() - 2.).max(10.) }
pub fn title() -> f32 { body() + 2. }
pub fn button_height() -> f32 { (body() + 11.).max(24.) }
pub fn row_height() -> f32 { (body() + 15.).max(28.) }
/// A row in a popup menu: tighter than a list row, like the system's menus.
pub fn menu_row() -> f32 { (body() + 11.).max(24.) }

/// Compact button for panels and forms: always shows the hand cursor, unlike the library button.
pub fn button(id: impl Into<ElementId>) -> PanelButton {
    PanelButton { id: id.into(), label: None, icon: None, kind: Kind::Default, disabled: false, on_click: None }
}

#[derive(Clone, Copy, PartialEq)]
enum Kind { Default, Primary, Ghost, Danger, Subtle }

#[derive(IntoElement)]
pub struct PanelButton {
    id: ElementId,
    label: Option<SharedString>,
    icon: Option<gpui_component::Icon>,
    kind: Kind,
    disabled: bool,
    on_click: Option<Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>>,
}

impl PanelButton {
    pub fn label(mut self, l: impl Into<SharedString>) -> Self { self.label = Some(l.into()); self }
    pub fn icon(mut self, i: impl Into<gpui_component::Icon>) -> Self { self.icon = Some(i.into()); self }
    pub fn primary(mut self) -> Self { self.kind = Kind::Primary; self }
    pub fn ghost(mut self) -> Self { self.kind = Kind::Ghost; self }
    /// A secondary action: no background, smaller grey text that darkens on hover.
    pub fn subtle(mut self) -> Self { self.kind = Kind::Subtle; self }
    pub fn danger(mut self) -> Self { self.kind = Kind::Danger; self }
    /// Kept for call sites written for the library button; the hand cursor is always on.
    pub fn cursor_pointer(self) -> Self { self }
    pub fn disabled(mut self, d: bool) -> Self { self.disabled = d; self }
    pub fn disabled_when(self, d: bool) -> Self { self.disabled(d) }
    pub fn on_click(mut self, f: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> Self { self.on_click = Some(Box::new(f)); self }
}

impl RenderOnce for PanelButton {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        use gpui_component::ActiveTheme as _;
        let p = super::theme::Palette::new(cx.theme());
        let (bg, fg, hover, border) = match self.kind {
            Kind::Primary => (p.text, p.card, p.text.opacity(0.85), None),
            Kind::Danger => (p.danger, gpui::white(), p.danger.opacity(0.85), None),
            Kind::Ghost => (gpui::transparent_black(), p.text, p.hover, None),
            Kind::Subtle => (gpui::transparent_black(), p.muted, p.hover, None),
            Kind::Default => (p.card, p.text, p.hover, Some(p.border)),
        };
        let disabled = self.disabled;
        let subtle = matches!(self.kind, Kind::Subtle);
        div().id(self.id).flex().flex_shrink_0().items_center().justify_center().gap_1p5().h(px(button_height())).px(px(9.)).rounded(px(6.))
            .text_size(px(if subtle { small() - 1. } else { small() })).font_weight(if subtle { FontWeight::NORMAL } else { FontWeight::MEDIUM }).bg(bg).text_color(fg)
            .when(subtle, |d| d.px(px(8.)).min_w_0().flex_shrink(1.))
            .when_some(border, |d, b| d.border_1().border_color(b))
            .when(disabled, |d| d.opacity(0.45))
            .when(!disabled, |d| { let strong = p.text; d.cursor_pointer().hover(move |s| { let s = s.bg(hover); if subtle { s.text_color(strong) } else { s } }) })
            .when_some(self.icon, |d, i| d.child(i.size(px(if subtle { 12. } else { 13. }))))
            .when_some(self.label, |d, l| d.child(div().min_w_0().truncate().child(l)))
            .when_some(self.on_click.filter(|_| !disabled), |d, f| d.cursor_pointer().on_click(move |e, w, cx| f(e, w, cx)))
    }
}

pub fn heading(text: impl IntoElement) -> Div {
    div().min_w_0().text_size(px(title())).font_weight(FontWeight::SEMIBOLD).child(text)
}

pub fn width(window: &Window, preferred: f32) -> Pixels {
    px(preferred).min((window.viewport_size().width - px(32.)).max(px(0.)))
}

pub fn height(window: &Window, preferred: f32) -> Pixels {
    px(preferred).min((window.viewport_size().height - px(64.)).max(px(0.)))
}

/// State of a [`segmented`] control between frames: where each option is, and the highlight's move.
#[derive(Default)]
struct SegState { bounds: Vec<(f32, f32)>, last: Option<usize>, anim: Option<(std::time::Instant, f32, f32)> }

/// Mutually exclusive options side by side, with one highlight that slides to the chosen option and
/// stretches a little on the way (the right panel's tabs use the same motion). See AGENTS.md.
pub fn segmented(id: &'static str, labels: &[&str], active: usize, size: f32, p: &super::theme::Palette, window: &mut Window, cx: &mut App, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> AnyElement {
    segmented_with(id, labels, active, size, false, p, window, cx, on_select)
}

/// `segmented` filling its container's width, the options sharing it evenly.
pub fn segmented_wide(id: &'static str, labels: &[&str], active: usize, size: f32, p: &super::theme::Palette, window: &mut Window, cx: &mut App, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> AnyElement {
    segmented_with(id, labels, active, size, true, p, window, cx, on_select)
}

#[allow(clippy::too_many_arguments)]
fn segmented_with(id: &'static str, labels: &[&str], active: usize, size: f32, fill: bool, p: &super::theme::Palette, window: &mut Window, cx: &mut App, on_select: impl Fn(usize, &mut Window, &mut App) + 'static) -> AnyElement {
    use std::{cell::RefCell, rc::Rc};
    let n = labels.len();
    let st = window.use_keyed_state(id, cx, |_, _| Rc::new(RefCell::new(SegState::default()))).read(cx).clone();
    let (x, w) = {
        let mut s = st.borrow_mut();
        s.bounds.resize(n + 1, (0., 0.));
        let b = s.bounds.clone();
        let rel = |i: usize| (b[i].0 - b[n].0, b[i].1);
        let (tx, tw) = rel(active.min(n.saturating_sub(1)));
        if let Some(last) = s.last { if last != active && last < n && b[last].1 > 0. { let (fx, fw) = rel(last); s.anim = Some((std::time::Instant::now(), fx, fw)); } }
        s.last = Some(active);
        match s.anim {
            Some((at, fx, fw)) => {
                let t = (at.elapsed().as_secs_f32() / 0.34).min(1.);
                if t >= 1. { s.anim = None; (tx, tw) } else {
                    window.request_animation_frame();
                    let (c1, c3) = (1.15f32, 2.15f32);
                    let e = 1. + c3 * (t - 1.).powi(3) + c1 * (t - 1.).powi(2);
                    let stretch = (std::f32::consts::PI * t).sin() * (tx - fx).abs() * 0.22;
                    (fx + (tx - fx) * e - stretch / 2., fw + (tw - fw) * e + stretch)
                }
            }
            None => (tx, tw),
        }
    };
    let measure = |i: usize| { let st = st.clone(); canvas(move |bb, window, _| {
        let v = (f32::from(bb.origin.x), f32::from(bb.size.width));
        let mut s = st.borrow_mut();
        if let Some(cur) = s.bounds.get_mut(i) { if (cur.0 - v.0).abs() > 0.5 || (cur.1 - v.1).abs() > 0.5 { *cur = v; window.refresh(); } }
    }, |_, _, _, _| {}).absolute().top_0().left_0().size_full() };
    let on_select = std::rc::Rc::new(on_select);
    let mut row = h_flex().relative().flex_shrink_0().p(px(2.)).gap(px(2.)).rounded(px(8.)).bg(p.hover).when(fill, |d| d.w_full()).child(measure(n));
    if w > 0. {
        row = row.child(div().absolute().top(px(2.)).bottom(px(2.)).left(px(x)).w(px(w)).rounded(px(6.)).bg(p.card)
            .shadow(vec![BoxShadow { color: hsla(0., 0., 0., if p.dark { 0.3 } else { 0.08 }), offset: point(px(0.), px(1.)), blur_radius: px(2.), spread_radius: px(0.), inset: false }]));
    }
    for (i, label) in labels.iter().enumerate() {
        let on = on_select.clone();
        let is = i == active;
        row = row.child(div().id((id, i)).relative().px_2().h(px(size + 9.)).flex().items_center().when(fill, |d| d.flex_1().justify_center()).rounded(px(6.)).cursor_pointer().text_size(px(size))
            .child(measure(i))
            .text_color(if is { p.text } else { p.muted }).when(!is, |d| d.hover(|d| d.text_color(p.text)))
            .child(label.to_string())
            .on_click(move |_, w, cx| on(i, w, cx)));
    }
    row.into_any_element()
}
